//! Select the backend and prepare one launch before dispatching to its I/O adapter.

mod cargo_config;
mod child_wait;
mod command;
mod environment;
mod exit_wait;
mod host_receipt;
#[cfg(target_os = "macos")]
mod macos_probe;
#[cfg(any(target_os = "macos", test))]
mod macos_profile;
mod output;
mod pipes;
#[cfg(test)]
mod plan_scope_tests;
mod scope;
#[cfg(any(target_os = "macos", target_os = "linux"))]
mod shell_guardian;
mod shell_scratch;
mod terminal;
#[cfg(windows)]
mod windows_git;
#[cfg(windows)]
mod windows_probe;
#[cfg(windows)]
mod windows_workspace;

#[cfg(windows)]
use super::windows_job;
use super::*;
use crate::shell_environment::{prepare_script_arguments, ShellProgram};
use crate::workspace_sandbox::diagnostics::{Phase, Trace};
use achbit_kernel_tools::kernel_internal::KernelExecutionScope;
use child_wait::terminate_child;
pub(super) use child_wait::wait_for_bounded_child;
#[cfg(unix)]
pub use command::workspace_agent_command;
#[cfg(target_os = "macos")]
pub use command::workspace_atomic_writer_command;
use command::{
    canonical_process_workspace_root, prepare_shell_command, prepared_process_cwd, selected_shell,
    PreparedShellCommand, ShellInput,
};
use environment::{agent_shell_environment, AgentShellEnvironment};
#[cfg(target_os = "macos")]
pub use exit_wait::wait_for_child_or_owner;
#[cfg(target_os = "macos")]
pub(crate) use macos_probe::probe_workspace_shell;
#[cfg(target_os = "macos")]
use macos_profile::macos_user_temporary_directory;
#[cfg(any(target_os = "macos", test))]
use macos_profile::macos_workspace_profile;
#[cfg(test)]
use macos_profile::macos_xcrun_cache_pattern;
#[cfg(test)]
pub(super) use output::bound_combined_output;
#[cfg(unix)]
use output::set_raw_fd_nonblocking;
pub(super) use output::CapturedOutput;
use output::{complete_shell_output, join_output_reader, spawn_output_reader, ShellOutputArchive};
pub use pipes::execute_cli_command;
pub use scope::new_process_scope_id;
#[cfg(target_os = "macos")]
pub use scope::terminate_process_scope;
#[cfg(target_os = "macos")]
use scope::ProcessScopeGuard;
#[cfg(unix)]
use scope::{signal_process_group, terminate_remaining_process_group, UNIX_SIGKILL, UNIX_SIGTERM};
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub use shell_guardian::initialize_workspace_shell_owner;
#[cfg(target_os = "macos")]
pub use shell_guardian::retain_workspace_shell_owner;
use shell_scratch::AgentShellTempDir;
use std::io::{Read, Write};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering as AtomicOrdering};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};
#[cfg(windows)]
pub(crate) use windows_probe::probe_workspace_shell;

const PROCESS_POLL_INTERVAL: Duration = Duration::from_millis(10);
#[cfg(unix)]
const PROCESS_TERMINATION_GRACE: Duration = Duration::from_millis(100);
const BASH_OUTPUT_LIMIT_BYTES: usize = 50 * 1024;
const BASH_OUTPUT_LIMIT_LINES: usize = 2000;
const AGENT_SHELL_PATH_SOURCE: &str = "preparedRunEnvironment";
const AGENT_SHELL_RESOURCE_WRITE_SCOPE: &str = "authorizedResources";
const AGENT_SHELL_HOST_WRITE_SCOPE: &str = "hostUser";

fn shell_scope(input: &KernelCanonicalInvocation) -> Option<KernelExecutionScope> {
    ShellInput::from_invocation(input).map(|input| input.scope)
}

pub(super) struct ConfiguredShellExecutor {
    pub program: Option<ShellProgram>,
    pub environment_revision: u64,
    pub execution_path: Option<String>,
    pub temporary_root: Option<PathBuf>,
    pub sandbox_backends: std::sync::Arc<crate::workspace_sandbox::SandboxBackendRegistry>,
}

impl KernelToolExecutor for ConfiguredShellExecutor {
    fn invoke(
        &self,
        invocation: KernelToolInvocation,
        context: KernelToolExecutionContext,
    ) -> KernelResult<KernelToolExecutionResult> {
        if shell_scope(&invocation.input) == Some(KernelExecutionScope::Workspace) {
            return self.sandbox_backends.execute(
                crate::workspace_sandbox::SandboxProcessRequest {
                    invocation,
                    context,
                    shell: self.program.as_ref(),
                    execution_path: self.execution_path.as_deref(),
                    temporary_root: self.temporary_root.as_deref(),
                },
                self.environment_revision,
            );
        }
        invoke_shell(
            invocation,
            context,
            self.program.as_ref(),
            self.execution_path.as_deref(),
            self.temporary_root.as_deref(),
        )
    }
}

pub(crate) fn invoke_workspace_shell(
    request: crate::workspace_sandbox::SandboxProcessRequest<'_>,
) -> KernelResult<KernelToolExecutionResult> {
    if shell_scope(&request.invocation.input) != Some(KernelExecutionScope::Workspace) {
        return Err(KernelError::InvalidCommand(
            "Sandbox backend requires an admitted workspace Shell".into(),
        ));
    }
    let backend = workspace_backend(&request.context);
    let mut result = invoke_shell(
        request.invocation,
        request.context,
        request.shell,
        request.execution_path,
        request.temporary_root,
    )?;
    result.output["sandboxBackend"] = serde_json::json!(backend);
    Ok(result)
}

fn workspace_backend(_context: &KernelToolExecutionContext) -> &'static str {
    #[cfg(all(windows, feature = "windows-mxc"))]
    if _context.file_access.sandbox_backend.as_deref()
        == Some(crate::workspace_sandbox::windows_mxc::ID)
    {
        return crate::workspace_sandbox::windows_mxc::ID;
    }
    crate::workspace_sandbox::native_backend_id()
}

fn invoke_shell(
    invocation: KernelToolInvocation,
    context: KernelToolExecutionContext,
    selected: Option<&ShellProgram>,
    execution_path: Option<&str>,
    temporary_root: Option<&Path>,
) -> KernelResult<KernelToolExecutionResult> {
    let scope = shell_scope(&invocation.input);
    let invocation_id = invocation.id.clone();
    let native_workspace =
        cfg!(any(windows, target_os = "macos")) && scope == Some(KernelExecutionScope::Workspace);
    let mut trace = Trace::prepared(
        workspace_backend(&context),
        context.file_access.network_access,
    );
    let process_scope_id = new_process_scope_id();
    let mut temporary = AgentShellTempDir::create_traced(
        temporary_root,
        &process_scope_id,
        (cfg!(windows) && native_workspace).then_some(&mut trace),
    )
    .map_err(|error| {
        if native_workspace {
            trace.error(error)
        } else {
            error
        }
    })?;
    let result = invoke_shell_in_temp(
        invocation,
        context,
        selected,
        execution_path,
        &temporary,
        temporary.path(),
        LaunchPurpose::Command,
        &mut trace,
    );
    if scope == Some(KernelExecutionScope::Host) {
        return Ok(host_receipt::finish(
            invocation_id,
            result,
            temporary.remove(),
            &trace,
        ));
    }
    let cleanup = temporary.cleanup();
    if native_workspace {
        trace.finish(result, cleanup)
    } else {
        finish_shell_execution(result, cleanup)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum LaunchPurpose {
    Command,
    #[allow(dead_code)] // The Darwin isolation fixture does not need user/proxy settings.
    HealthCheck,
}

/// One execution and its borrowed launch receipt, shared by the pipe and PTY adapters.
struct ShellRun<'a> {
    invocation_id: String,
    timeout_seconds: Option<u64>,
    tool_name: &'a str,
    context: &'a KernelToolExecutionContext,
    #[cfg(target_os = "macos")]
    process_scope_id: Option<&'a str>,
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    launch_receipt: Option<&'a shell_guardian::Receipt>,
}

fn invoke_shell_in_temp(
    invocation: KernelToolInvocation,
    context: KernelToolExecutionContext,
    selected: Option<&ShellProgram>,
    execution_path: Option<&str>,
    owner_root: &AgentShellTempDir,
    temporary: &Path,
    purpose: LaunchPurpose,
    trace: &mut Trace<'_>,
) -> KernelResult<KernelToolExecutionResult> {
    let process_scope_id = owner_root.scope.as_str();
    let execution_path = execution_path
        .ok_or_else(|| KernelError::InvalidCommand("Prepared execution PATH is missing".into()))?;
    let tool_name = invocation.input.tool_id().as_str();
    let ShellInput {
        command_text,
        workspace_mode,
        scope,
        timeout_seconds,
        terminal_stdin,
    } = ShellInput::from_invocation(&invocation.input)
        .ok_or_else(|| KernelError::InvalidCommand("Shell invocation required".into()))?;
    let execution_scope = scope.as_str();
    let path_source = AGENT_SHELL_PATH_SOURCE;
    #[cfg(windows)]
    let mut context = context;
    #[cfg(windows)]
    let bundled_path =
        windows_git::prepare(execution_scope, &mut context.file_access, execution_path)?;
    #[cfg(windows)]
    let (execution_path, path_source) = match bundled_path.as_deref() {
        Some(path) => (path, "preparedRunEnvironmentWithBundledGit"),
        None => (execution_path, path_source),
    };
    let workspace_id = workspace_id(&context)?.to_string();
    let workspace_root = canonical_process_workspace_root(&context)?;
    let cwd = prepared_process_cwd(&context, &workspace_root)?;
    let shell = selected_shell(selected, tool_name)?;

    // The selected Windows sandbox owns the workspace console, even when stdin is supplied.
    let pty = terminal_stdin
        .filter(|_| !(cfg!(windows) && scope == KernelExecutionScope::Workspace))
        .map(|input| terminal::open().map(|pair| (pair, input)))
        .transpose()?;
    let uses_pty = pty.is_some();
    let terminal = terminal_stdin.is_some();
    let script = command_text;
    #[cfg(all(windows, feature = "windows-mxc"))]
    let mxc_script;
    #[cfg(all(windows, feature = "windows-mxc"))]
    let script = if execution_scope == "workspace"
        && shell.tool == "powershell"
        && workspace_backend(&context) == crate::workspace_sandbox::windows_mxc::ID
    {
        mxc_script = [
            crate::workspace_sandbox::windows_mxc::POWERSHELL_CWD,
            crate::workspace_sandbox::windows_mxc::POWERSHELL_NATIVE,
            script,
        ]
        .concat();
        &mxc_script
    } else {
        script
    };
    let arguments = prepare_script_arguments(shell, script, temporary, terminal)?;
    trace.at(Phase::Policy, "writeScope");
    let prepared_command = prepare_shell_command(
        &arguments,
        shell,
        &workspace_root,
        workspace_mode,
        execution_scope,
        context.workspace_write_targets.as_deref(),
        temporary,
        process_scope_id,
        &context.file_access,
    )?;
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    let (prepared_command, launch_receipt) =
        shell_guardian::wrap(prepared_command, execution_scope, temporary, owner_root)?;
    trace.at(Phase::Launch, "prepare");

    let run = ShellRun {
        invocation_id: invocation.id,
        timeout_seconds,
        tool_name,
        context: &context,
        #[cfg(target_os = "macos")]
        process_scope_id: (scope == KernelExecutionScope::Workspace).then_some(process_scope_id),
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        launch_receipt: launch_receipt.as_ref(),
    };
    let mut environment = agent_shell_environment(
        &shell.executable,
        execution_scope,
        terminal,
        execution_path,
        &workspace_root,
        temporary,
        &context.file_access,
    )?;
    if !uses_pty && purpose == LaunchPurpose::HealthCheck {
        environment.retain_probe_environment();
    }

    let mut result = if let Some((pair, input)) = pty {
        terminal::execute(run, pair, input, prepared_command, environment, &cwd, trace)?
    } else {
        let mut process = Command::new(&prepared_command.program);
        process.args(&prepared_command.arguments);
        environment.apply_to_command(&mut process);
        process.current_dir(&cwd);
        #[cfg(windows)]
        if scope == KernelExecutionScope::Workspace {
            windows_workspace::execute(
                run.invocation_id,
                process,
                timeout_seconds,
                tool_name,
                &context,
                &workspace_root,
                workspace_mode,
                temporary,
                terminal_stdin,
                trace,
            )?
        } else {
            pipes::execute(run, process, trace)?
        }
        #[cfg(not(windows))]
        pipes::execute(run, process, trace)?
    };
    let mut environment_metadata = serde_json::json!({
        "shell": shell.executable.to_string_lossy(),
        "interactive": terminal,
        "executionScope": execution_scope,
        "terminal": terminal,
        "pathSource": path_source,
        "writeScope": shell_write_scope(execution_scope),
        "homeWritable": true,
        "networkAccess": execution_scope == "host" || context.file_access.network_access
    });
    // Preserve the existing PTY receipt, which lacks the native platform fields.
    if !uses_pty {
        environment_metadata["executionTarget"] = serde_json::json!({ "kind": "native" });
        environment_metadata["os"] = std::env::consts::OS.into();
        environment_metadata["arch"] = std::env::consts::ARCH.into();
    }
    let output = result.output.as_object_mut().expect("process output");
    output.insert("workspaceId".into(), workspace_id.into());
    output.insert("command".into(), command_text.into());
    output.insert("cwd".into(), ".".into());
    output.insert(
        "paths".into(),
        shell_paths(&workspace_root, execution_scope, &context, temporary),
    );
    output.insert("workspaceMode".into(), workspace_mode.into());
    output.insert("executionScope".into(), execution_scope.into());
    output.insert("terminal".into(), terminal.into());
    output.insert("environment".into(), environment_metadata);
    Ok(result)
}

fn shell_paths(
    workspace_root: &Path,
    execution_scope: &str,
    context: &KernelToolExecutionContext,
    temporary: &Path,
) -> serde_json::Value {
    use crate::file_access::process_visible_path as visible;
    let home = if execution_scope == "workspace" {
        Some(
            context
                .file_access
                .home
                .as_deref()
                .unwrap_or(temporary)
                .to_path_buf(),
        )
    } else {
        std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).map(PathBuf::from)
    };
    serde_json::json!({
        "workspace": visible(workspace_root),
        "home": home.as_deref().map(visible),
        "scratch": visible(temporary),
        "cache": (execution_scope == "workspace").then_some(context.file_access.cache.as_deref()).flatten().map(visible),
    })
}

fn shell_write_scope(execution_scope: &str) -> &'static str {
    if execution_scope == "host" {
        AGENT_SHELL_HOST_WRITE_SCOPE
    } else {
        AGENT_SHELL_RESOURCE_WRITE_SCOPE
    }
}

fn finish_shell_execution(
    result: KernelResult<KernelToolExecutionResult>,
    cleanup: KernelResult<()>,
) -> KernelResult<KernelToolExecutionResult> {
    match (result, cleanup) {
        (Ok(result), Err(cleanup)) => {
            let message = match &result.error {
                Some(primary) => format!(
                    "[{}]: {}; cleanup failed: {cleanup}",
                    primary.code, primary.message
                ),
                None => format!("Shell completed, but cleanup failed: {cleanup}"),
            };
            Err(KernelError::Structured {
                code: "shell_cleanup_failed",
                stage: "execution",
                message,
                details: serde_json::json!({ "executionResult": result }),
            })
        }
        (result, cleanup) => combine_shell_results(result, cleanup).map(|(result, ())| result),
    }
}

fn shell_cleanup_failure<S: std::fmt::Debug>(
    wait: KernelResult<(S, bool, bool)>,
    cleanup: KernelError,
) -> KernelResult<KernelToolExecutionResult> {
    match wait {
        Err(primary) => combine_shell_results(Err(primary), Err::<(), _>(cleanup)).map(|(value, ())| value),
        Ok((status, timed_out, cancelled)) => Err(KernelError::Structured {
            code: "shell_cleanup_failed",
            stage: "execution",
            message: format!("Shell exit status {status:?} (timedOut={timed_out}, cancelled={cancelled}); resource cleanup failed: {cleanup}"),
            details: serde_json::json!({ "exitStatus": format!("{status:?}"), "timedOut": timed_out }),
        }),
    }
}
