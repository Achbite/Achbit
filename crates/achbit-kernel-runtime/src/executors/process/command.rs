use super::*;

#[cfg(target_os = "macos")]
use crate::workspace_sandbox::MACOS_SANDBOX_EXEC;
use std::ffi::OsString;

pub(super) struct ShellInput<'a> {
    pub(super) command_text: &'a str,
    pub(super) workspace_mode: &'static str,
    pub(super) scope: KernelExecutionScope,
    pub(super) timeout_seconds: Option<u64>,
    pub(super) terminal_stdin: Option<&'a str>,
}

impl<'a> ShellInput<'a> {
    pub(super) fn from_invocation(input: &'a KernelCanonicalInvocation) -> Option<Self> {
        match input {
            KernelCanonicalInvocation::ProcessShell {
                command,
                workspace_mode,
                execution_scope,
                timeout,
                terminal,
                ..
            }
            | KernelCanonicalInvocation::ProcessPowerShell {
                command,
                workspace_mode,
                execution_scope,
                timeout,
                terminal,
                ..
            } => Some(Self {
                command_text: command,
                workspace_mode: workspace_mode.as_str(),
                scope: *execution_scope,
                timeout_seconds: timeout.map(u64::from),
                terminal_stdin: terminal.as_ref().map(|value| value.stdin.as_str()),
            }),
            _ => None,
        }
    }
}

pub(super) fn selected_shell<'a>(
    selected: Option<&'a ShellProgram>,
    tool_name: &str,
) -> KernelResult<&'a ShellProgram> {
    let shell = match selected {
        Some(program) if program.tool == tool_name => program,
        Some(_) => {
            return Err(KernelError::InvalidCommand(
                "Shell does not match the prepared execution environment".into(),
            ))
        }
        None => {
            return Err(KernelError::InvalidCommand(
                "Prepared shell is missing".into(),
            ))
        }
    };
    if !shell.executable.is_file() {
        return Err(KernelError::Structured {
            code: if tool_name == "powershell" { "powershell_unavailable" } else { "bash_unavailable" },
            stage: "execution",
            message: format!("The selected {} executable is unavailable: {}. Update Execution environment settings or install the selected shell, then refresh the environment.", shell.dialect, shell.executable.display()),
            details: serde_json::json!({ "toolId": tool_name }),
        });
    }

    Ok(shell)
}

pub(super) fn prepared_process_cwd(
    context: &KernelToolExecutionContext,
    root: &Path,
) -> KernelResult<PathBuf> {
    if context.private_resolved_targets.len() != 1 {
        return Err(KernelError::InvalidCommand(
            "bash requires exactly one PreparedEffect workspace root".to_string(),
        ));
    }
    let prepared = PathBuf::from(&context.private_resolved_targets[0]);
    let canonical_cwd = prepared.canonicalize().map_err(|error| {
        KernelError::InvalidCommand(format!("bash workspace root is unavailable: {error}"))
    })?;
    if canonical_cwd != root {
        return Err(KernelError::PermissionDenied(
            "bash PreparedEffect target does not match the bound workspace root".to_string(),
        ));
    }
    if !canonical_cwd.is_dir() {
        return Err(KernelError::InvalidCommand(
            "bash workspace root is not a directory".to_string(),
        ));
    }
    Ok(canonical_cwd)
}

pub(super) fn canonical_process_workspace_root(
    context: &KernelToolExecutionContext,
) -> KernelResult<PathBuf> {
    workspace_root(context)?.canonicalize().map_err(|error| {
        KernelError::WorkspaceRootUnreadable(format!(
            "canonicalize process workspace root: {error}"
        ))
    })
}

pub(super) struct PreparedShellCommand {
    pub(super) program: PathBuf,
    pub(super) arguments: Vec<OsString>,
}

#[allow(clippy::too_many_arguments)]
pub(super) fn prepare_shell_command(
    args: &[String],
    shell: &ShellProgram,
    workspace_root: &Path,
    workspace_mode: &str,
    execution_scope: &str,
    writable_targets: Option<&[WorkspaceWriteTarget]>,
    temp: &Path,
    scope: &str,
    files: &crate::file_access::FileAccessScope,
) -> KernelResult<PreparedShellCommand> {
    if execution_scope == "host" {
        return Ok(PreparedShellCommand {
            program: shell.executable.clone(),
            arguments: args.iter().map(OsString::from).collect(),
        });
    }
    #[cfg(target_os = "macos")]
    {
        let mut arguments = vec![
            OsString::from("-p"),
            macos_workspace_profile(
                workspace_root,
                temp,
                scope,
                workspace_mode,
                writable_targets,
                files,
                Some(&macos_user_temporary_directory()?),
            )?
            .into(),
            shell.executable.as_os_str().into(),
        ];
        arguments.extend(args.iter().map(OsString::from));
        Ok(PreparedShellCommand {
            program: MACOS_SANDBOX_EXEC.into(),
            arguments,
        })
    }
    #[cfg(target_os = "linux")]
    {
        let _ = scope;
        let (program, arguments) = crate::workspace_sandbox::linux::command(
            shell,
            args,
            workspace_root,
            workspace_mode,
            writable_targets,
            temp,
            files,
        )?;
        Ok(PreparedShellCommand { program, arguments })
    }
    #[cfg(windows)]
    {
        let _ = (
            files,
            args,
            writable_targets,
            temp,
            scope,
            workspace_root,
            workspace_mode,
        );
        // This prepared command is consumed only by windows_workspace::execute;
        // it must never be spawned directly for the workspace scope.
        Ok(PreparedShellCommand {
            program: shell.executable.clone(),
            arguments: args.iter().map(OsString::from).collect(),
        })
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
    {
        let _ = (
            temp,
            scope,
            workspace_root,
            workspace_mode,
            writable_targets,
        );
        Err(crate::workspace_sandbox::unavailable(
            &shell.tool,
            "Workspace Shell is not implemented on this platform.",
        ))
    }
}

/// Interactive CLI transports retain stdin/stdout while using the same workspace
/// file and network policy as workspace Shell. A host process is never a fallback.
#[cfg(unix)]
pub fn workspace_agent_command(
    program: &Path,
    args: &[String],
    workspace: &Path,
    scratch: &Path,
    process_scope_id: &str,
    files: &crate::file_access::FileAccessScope,
) -> KernelResult<std::process::Command> {
    let shell = ShellProgram {
        tool: "external-agent".into(),
        executable: program.into(),
        dialect: String::new(),
    };
    let spec = prepare_shell_command(
        args,
        &shell,
        workspace,
        "read",
        "workspace",
        None,
        scratch,
        process_scope_id,
        files,
    )?;
    let mut command = std::process::Command::new(spec.program);
    command
        .args(spec.arguments)
        .current_dir(workspace)
        .env_clear();
    Ok(command)
}

/// Launch a trusted vendor controller which atomically replaces one explicitly
/// selected file. Its random temporary files are immediate children of that
/// file's directory; adjacent files and nested directories stay outside the grant.
#[cfg(target_os = "macos")]
pub fn workspace_atomic_writer_command(
    program: &Path,
    args: &[String],
    workspace: &Path,
    scratch: &Path,
    scope: &str,
    files: &crate::file_access::FileAccessScope,
    target: &Path,
    prefix: &str,
) -> KernelResult<std::process::Command> {
    use std::fmt::Write as _;
    if prefix.is_empty()
        || !prefix
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-'))
        || !files.write.iter().any(|w| !w.directory && w.path == target)
    {
        return Err(KernelError::InvalidCommand(
            "invalid atomic file write grant".into(),
        ));
    }
    let parent = target
        .parent()
        .ok_or_else(|| KernelError::InvalidCommand("missing atomic file parent".into()))?;
    let path = parent.join(prefix);
    let text = path
        .to_str()
        .ok_or_else(|| KernelError::InvalidCommand("invalid atomic file path".into()))?;
    // Escape the literal POSIX path for the regex and then for the SBPL string.
    let mut regex = String::from("^");
    for c in text.chars() {
        if c.is_control() {
            return Err(KernelError::InvalidCommand(
                "invalid atomic file path".into(),
            ));
        }
        if r"\.^$|?*+()[]{}".contains(c) {
            regex.push('\\');
        }
        regex.push(c);
    }
    regex.push_str("[A-Za-z0-9]+$");
    // SBPL regex literals preserve backslashes, unlike ordinary strings.
    let quoted = regex.replace('"', "\\\"");
    let mut policy = macos_workspace_profile(
        workspace,
        scratch,
        scope,
        "read",
        None,
        files,
        Some(&macos_user_temporary_directory()?),
    )?;
    write!(
        &mut policy,
        "\n(allow file-read* file-write* (regex #\"{quoted}\"))"
    )
    .expect("string writes cannot fail");
    let mut command = std::process::Command::new(MACOS_SANDBOX_EXEC);
    command
        .arg("-p")
        .arg(policy)
        .arg(program)
        .args(args)
        .current_dir(workspace)
        .env_clear();
    Ok(command)
}
