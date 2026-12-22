//! The Host owns the only write end of the control pipe. Cancellation and
//! abrupt Host exit both close it. The worker keeps the sandbox's real job
//! handles, so it can finish the ordinary cleanup path in either case.
use super::*;
use achbit_kernel_abi::KernelError;
use achbit_kernel_runtime::executors::{
    builtin_executors, EmptySecretProvider, KernelExecutorRegistry, KernelProgressSink,
    KernelToolInvocation, KernelToolProgress,
};
use achbit_kernel_runtime::shell_environment::ShellProgram;
use achbit_kernel_tools::KernelToolRegistry;
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::io::{BufRead, BufReader, Read, Write};
use std::os::windows::process::CommandExt;
use std::process::{Command, Stdio};

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    ticket: String,
    invocation: KernelToolInvocation,
    context: KernelToolExecutionContext,
    shell: Option<ShellProgram>,
    execution_path: Option<String>,
    temporary_root: Option<PathBuf>,
    revision: u64,
}

pub(crate) struct Launch<'a> {
    prepared: &'a PreparedEffect,
    request: &'a LocalToolExecutionRequest,
    job_id: &'a str,
    backend: &'static str,
}

fn native_backend(context: &KernelToolExecutionContext) -> Option<&'static str> {
    match context.file_access.sandbox_backend.as_deref() {
        None | Some("platform-default" | "windows-lpac") => Some("windows-lpac"),
        Some("windows-mxc") => Some("windows-mxc"),
        _ => None,
    }
}

impl<'a> Launch<'a> {
    pub(in crate::local_agent_kernel) fn native(
        prepared: &'a PreparedEffect,
        request: &'a LocalToolExecutionRequest,
        job_id: &'a str,
        context: &KernelToolExecutionContext,
    ) -> Option<Self> {
        if prepared.generation.executor_config.wsl.is_some()
            || prepared.process_execution_scope.as_deref() != Some("workspace")
            || !matches!(
                prepared.input,
                PreparedToolInput::Builtin(
                    KernelCanonicalInvocation::ProcessShell {
                        execution_scope: KernelExecutionScope::Workspace,
                        ..
                    } | KernelCanonicalInvocation::ProcessPowerShell {
                        execution_scope: KernelExecutionScope::Workspace,
                        ..
                    }
                )
            )
        {
            return None;
        }
        Some(Self {
            prepared,
            request,
            job_id,
            backend: native_backend(context)?,
        })
    }

    pub(in crate::local_agent_kernel) fn execute(
        self,
        store: &LocalToolRecordStore,
        context: KernelToolExecutionContext,
    ) -> Result<KernelToolExecutionResult, String> {
        let config = &self.prepared.generation.executor_config;
        let PreparedToolInput::Builtin(input) = &self.prepared.input else {
            return Err("Native workspace input required".into());
        };
        let ticket = random_id("workspace").map_err(|e| e.message)?;
        let request = self.request;
        let cancellation = context.cancellation.clone();
        let progress = context.progress.clone();
        let frame = serde_json::to_vec(&Request {
            ticket: ticket.clone(),
            invocation: KernelToolInvocation {
                id: request.attempt_id.clone(),
                input: input.clone(),
            },
            context,
            shell: config.shell_program.clone(),
            execution_path: config.execution_path.clone(),
            temporary_root: config.temporary_root.clone(),
            revision: config.environment_revision,
        })
        .map_err(|e| e.to_string())?;
        if frame.len() > MAX_FRAME {
            return Err("Workspace command exceeds the owner frame limit".into());
        }
        // Spawn the fixed packaged image before reserving anything. No shell
        // text, grant, capability or database path is accepted on its argv.
        let mut child = Command::new(std::env::current_exe().map_err(|e| e.to_string())?)
            .arg("--windows-workspace-owner")
            .creation_flags(0x08000000)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| e.to_string())?;
        let mut control = child.stdin.take().expect("configured stdin");
        let output = child.stdout.take().expect("configured stdout");
        let execute = (|| {
            let db = store
                .connection
                .lock()
                .map_err(|_| "Owner store poisoned")?;
            db.execute("INSERT INTO windows_workspace_owners(ticket,host_id,session_id,run_id,call_id,attempt_id,job_id,backend,request_digest,phase)
                VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,'issued')",params![ticket,store.incarnation,request.session_id,
                request.run_id,request.call_id,request.attempt_id,self.job_id,self.backend,&Sha256::digest(&frame)[..]]).map_err(|e|e.to_string())?;
            drop(db);
            control
                .write_all(&frame)
                .and_then(|_| control.write_all(b"\n"))
                .map_err(|e| e.to_string())?;
            let _cancel = cancellation.on_cancel(move || drop(control));
            for line in BufReader::new(output).lines() {
                let event: KernelToolProgress =
                    serde_json::from_str(&line.map_err(|e| e.to_string())?)
                        .map_err(|_| "Invalid owner progress")?;
                progress.emit(event);
            }
            Ok::<(), String>(())
        })();
        let exit = child.wait().map_err(|e| e.to_string())?;
        execute?;
        if !exit.success() {
            return Err(format!(
                "Workspace owner exited without a final receipt ({exit})"
            ));
        }
        let db = store
            .connection
            .lock()
            .map_err(|_| "Owner store poisoned")?;
        let reply:String=db.query_row("SELECT result_json FROM windows_workspace_owners WHERE ticket=?1 AND host_id=?2 AND phase='finished'",
            params![ticket,store.incarnation],|r|r.get(0)).map_err(|e|e.to_string())?;
        serde_json::from_str(&reply).map_err(|e| e.to_string())
    }
}

const MAX_FRAME: usize = 32 * 1024 * 1024;

pub(crate) fn run() -> i32 {
    if worker().is_ok() {
        0
    } else {
        125
    }
}

fn worker() -> Result<(), Box<dyn std::error::Error>> {
    let mut line = Vec::new();
    std::io::stdin()
        .lock()
        .take((MAX_FRAME + 1) as u64)
        .read_until(b'\n', &mut line)?;
    if line.pop() != Some(b'\n') {
        return Err("Missing owner request".into());
    }
    let request: Request = serde_json::from_slice(&line)?;
    if !matches!(
        request.invocation.input,
        KernelCanonicalInvocation::ProcessShell {
            execution_scope: KernelExecutionScope::Workspace,
            ..
        } | KernelCanonicalInvocation::ProcessPowerShell {
            execution_scope: KernelExecutionScope::Workspace,
            ..
        }
    ) {
        return Err("Expected workspace shell".into());
    }
    let directories = achbit_host_connection::UserDirectories::resolve()?;
    let paths = crate::HostPaths::in_directories(&directories);
    let db = Connection::open_with_flags(
        paths.tool_record_store_path,
        rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE,
    )?;
    db.busy_timeout(Duration::from_secs(5))?;
    db.execute_batch("PRAGMA synchronous=FULL;")?;
    let backend = native_backend(&request.context).ok_or("Expected native backend")?;
    claim(&db, &request.ticket, &Sha256::digest(&line))?;
    drop(line);
    // Once claimed, even a failure to start the lifetime listener must have
    // exactly one durable result. Only publication itself can still fail.
    let ticket = request.ticket.clone();
    let id = request.invocation.id.clone();
    let result = execute_claimed(request, &directories, backend)
        .unwrap_or_else(|e| crate::local_agent_tool_catalog::builtin_failure(&id, e));
    publish(&db, &ticket, &result)?;
    Ok(())
}

fn execute_claimed(
    request: Request,
    directories: &achbit_host_connection::UserDirectories,
    backend: &str,
) -> achbit_kernel_abi::KernelResult<KernelToolExecutionResult> {
    use achbit_kernel_runtime::workspace_sandbox::windows::owner_setup_error;
    let Request {
        invocation,
        mut context,
        shell,
        execution_path,
        temporary_root,
        revision,
        ..
    } = request;
    let network = context.file_access.network_access;
    let setup = |error| owner_setup_error(backend, network, error);
    let cancellation = context.cancellation.clone();
    std::thread::Builder::new()
        .name("workspace-owner-lifetime".into())
        .spawn(move || {
            let _ = std::io::stdin().read(&mut [0u8; 1]);
            cancellation.cancel();
        })
        .map_err(|e| {
            setup(KernelError::Other(format!(
                "Start workspace lifetime listener: {e}"
            )))
        })?;
    // Start watching the control pipe before the first potentially contended
    // ledger lock. This process owns a single invocation.
    crate::configure_workspace_sandbox(directories, Some(context.cancellation.clone()))
        .map_err(|e| setup(KernelError::Other(e)))?;
    context.progress = KernelProgressSink::new(|event| {
        let mut out = std::io::stdout().lock();
        // A disconnected reader cannot prevent cleanup or its durable write.
        if serde_json::to_writer(&mut out, &event).is_ok() {
            let _ = out.write_all(b"\n").and_then(|_| out.flush());
        }
    });
    let registry = KernelToolRegistry::new();
    let executors = KernelExecutorRegistry::from_executors(builtin_executors(
        &registry,
        KernelExecutorConfig {
            shell_program: shell,
            execution_path,
            temporary_root,
            environment_revision: revision,
            sandbox_backend: context.file_access.sandbox_backend.clone(),
            ..KernelExecutorConfig::default()
        },
        Arc::new(EmptySecretProvider),
    ));
    executors.invoke(invocation, context).map_err(|error| {
        // The registry can observe cancellation before entering the executor.
        // Never replace evidence produced by the executor itself.
        match &error {
            KernelError::Structured {
                code: "tool_execution_cancelled",
                details,
                ..
            } if details.get("sandbox").is_none() => setup(error),
            _ => error,
        }
    })
}
