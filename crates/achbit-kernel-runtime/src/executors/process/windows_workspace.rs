//! Both Windows launchers share stream capture, cancellation and job receipts.
use super::*;
#[cfg(feature = "windows-mxc")]
use crate::workspace_sandbox::windows_mxc;
use crate::workspace_sandbox::{
    unavailable,
    windows::{self, Child as LpacChild, Sandbox},
};

enum Launch<'a> {
    Lpac(&'a mut Sandbox),
    #[cfg(feature = "windows-mxc")]
    Mxc(windows_mxc::Prepared),
}

enum Running {
    Lpac(LpacChild),
    #[cfg(feature = "windows-mxc")]
    Mxc(mxc_sdk::v1::MxcProcess),
    #[cfg(feature = "windows-mxc")]
    MxcTerminal(crate::workspace_sandbox::windows::MxcTerminal),
}

impl Running {
    fn poll(&mut self, _warnings: &mut Vec<String>) -> Result<Option<i32>, String> {
        match self {
            Self::Lpac(child) => child.poll(),
            #[cfg(feature = "windows-mxc")]
            Self::MxcTerminal(terminal) => terminal.poll(_warnings),
            #[cfg(feature = "windows-mxc")]
            Self::Mxc(child) => {
                use mxc_sdk::v1::WaitResult;
                match child.try_wait_detailed().map_err(windows_mxc::sdk_error)? {
                    Some(WaitResult::Exited(code)) => Ok(Some(code)),
                    Some(WaitResult::TimedOut) => {
                        Err("Unexpected MXC timeout before the Shell deadline".into())
                    }
                    None => Ok(None),
                }
            }
        }
    }

    fn stop(&mut self, _interrupt: bool) -> Result<(), String> {
        match self {
            #[cfg(feature = "windows-mxc")]
            Self::MxcTerminal(terminal) => {
                terminal.child.stop()?;
                terminal.child.close_console();
                Ok(())
            }
            Self::Lpac(child) => {
                child.stop()?;
                child.close_console();
                Ok(())
            }
            #[cfg(feature = "windows-mxc")]
            Self::Mxc(child) => {
                if _interrupt {
                    child
                        .kill()
                        .map_err(|error| format!("Stop MXC process tree: {error}"))?;
                }
                // try_wait only observes the root. wait owns Job termination and PSEC teardown.
                child.wait_detailed().map_err(windows_mxc::sdk_error)?;
                Ok(())
            }
        }
    }
}

pub(super) fn execute(
    invocation_id: String,
    command: Command,
    timeout_seconds: Option<u64>,
    tool_name: &str,
    context: &KernelToolExecutionContext,
    root: &Path,
    mode: &str,
    temporary: &Path,
    terminal_input: Option<&str>,
    trace: &mut Trace<'_>,
) -> KernelResult<KernelToolExecutionResult> {
    #[cfg(feature = "windows-mxc")]
    if workspace_backend(context) == windows_mxc::ID {
        if let Some(grant) = &context.file_access.git_tag_grant {
            use crate::workspace_sandbox::windows::TagTransaction;
            if mode != "read" || terminal_input.is_some() || context.file_access.network_access {
                return Err(KernelError::InvalidCommand(
                    "Tag verification must be offline and non-interactive".into(),
                ));
            }
            let tx = TagTransaction::bind(root, grant).map_err(KernelError::InvalidCommand)?;
            let tag = grant
                .creation
                .as_ref()
                .ok_or_else(|| KernelError::InvalidCommand("Missing tag binding".into()))?;
            let image = std::env::current_exe().map_err(|e| KernelError::Other(e.to_string()))?;
            let bin = windows_git::bundled_bin(&image)?
                .ok_or_else(|| unavailable(tool_name, "Missing packaged Git verifier"))?;
            let verification =
                windows_mxc::verify_tag(root, temporary, &bin, &tag.oid, tool_name, trace)?;
            let mut result = run(
                invocation_id,
                command,
                timeout_seconds,
                tool_name,
                context,
                None,
                Launch::Mxc(verification),
                trace,
            )?;
            if result.error.is_some()
                || result.output["exitCode"] != 0
                || result.output["timedOut"] != false
            {
                return Ok(result);
            }
            if result.output["stdout"].as_str().map(str::trim) != Some("commit") {
                let reason =
                    KernelError::InvalidCommand("The approved object is not a commit".into());
                record_failure(&mut result, "tool_execution_failed", reason.to_string());
                return Ok(result);
            }
            if let Err(error) = tx.publish(|| context.cancellation.is_cancelled()) {
                if error.cleanup_failed {
                    trace.at(Phase::Cleanup, "tagLock");
                }
                let code = if error.cancelled {
                    "tool_execution_cancelled"
                } else {
                    "tool_execution_failed"
                };
                record_failure(&mut result, code, error.message);
                return Ok(result);
            }
            result.output["gitTagTransaction"] =
                serde_json::json!({"created":format!("refs/tags/{}",tag.name),"oid":tag.oid});
            // Keep the verifier's original streams consistent with their
            // archived hashes and byte counts. The ref has its own receipt.
            return Ok(result);
        }
        let request = windows_mxc::prepare(
            &command,
            context,
            root,
            mode,
            temporary,
            tool_name,
            terminal_input.is_some(),
            trace,
        )?;
        return run(
            invocation_id,
            command,
            timeout_seconds,
            tool_name,
            context,
            terminal_input,
            Launch::Mxc(request),
            trace,
        );
    }
    let mut sandbox = Sandbox::prepare(
        root,
        mode,
        context.workspace_write_targets.as_deref(),
        temporary,
        Path::new(command.get_program()),
        &context.file_access,
        tool_name,
        trace,
    )?;
    trace.at(Phase::Launch, "prepare");
    let result = run(
        invocation_id,
        command,
        timeout_seconds,
        tool_name,
        context,
        terminal_input,
        Launch::Lpac(&mut sandbox),
        trace,
    );
    let cleanup = sandbox.cleanup().map_err(|reason| {
        trace.at(Phase::Cleanup, "tagLease");
        KernelError::Other(reason)
    });
    finish_shell_execution(result, cleanup)
}

fn run(
    invocation_id: String,
    command: Command,
    timeout_seconds: Option<u64>,
    tool_name: &str,
    context: &KernelToolExecutionContext,
    terminal_input: Option<&str>,
    launch: Launch<'_>,
    trace: &mut Trace<'_>,
) -> KernelResult<KernelToolExecutionResult> {
    // Includes the offline Git verifier. A successful probe is not permission
    // to dispatch if the Host disconnected while building the policy.
    windows::check_launch(&context.cancellation)?;
    let archive = ShellOutputArchive::create(context)?;
    let stdout_file = archive.open("stdout")?;
    let stderr_file = archive.open("stderr")?;
    let started = Instant::now();
    let terminal = terminal_input.is_some();
    let launch_error = |reason| windows::launch_error(reason, |e| unavailable(tool_name, e));
    let (mut child, mut stdin_pipe, stdout_pipe, stderr_pipe, mut warnings) = match launch {
        Launch::Lpac(sandbox) => {
            let mut child = sandbox
                .spawn(&command, terminal, trace)
                .map_err(launch_error)?;
            let input = child.stdin.take();
            let stdout = output_pipe(child.stdout.take().expect("LPAC stdout"));
            let stderr = child.stderr.take().map(output_pipe);
            (
                Running::Lpac(child),
                input,
                stdout,
                stderr,
                sandbox.warnings().to_vec(),
            )
        }
        #[cfg(feature = "windows-mxc")]
        Launch::Mxc(windows_mxc::Prepared::Terminal(frame)) => {
            use crate::workspace_sandbox::windows::MxcTerminal;
            trace.at(Phase::Launch, "mxcTerminal");
            let mut owner =
                MxcTerminal::spawn(frame, &context.cancellation, trace).map_err(launch_error)?;
            let input = owner.child.stdin.take();
            let output = output_pipe(owner.child.stdout.take().expect("ConPTY output"));
            (Running::MxcTerminal(owner), input, output, None, Vec::new())
        }
        #[cfg(feature = "windows-mxc")]
        Launch::Mxc(windows_mxc::Prepared::Pipes(request)) => {
            trace.at(Phase::Launch, "mxcSpawn");
            windows::check_launch(&context.cancellation)?;
            let mut child = mxc_sdk::v1::spawn(*request, Default::default())
                .map_err(|error| unavailable(tool_name, windows_mxc::sdk_error(error)))?;
            // Missing streams after spawn must never be reported as a refusal.
            trace.launched();
            drop(child.take_stdin());
            let stdout = child
                .take_stdout()
                .ok_or_else(|| KernelError::Other("MXC stdout missing".into()))?;
            let stderr = child
                .take_stderr()
                .ok_or_else(|| KernelError::Other("MXC stderr missing".into()))?;
            let warnings = child.warnings();
            (Running::Mxc(child), None, stdout, Some(stderr), warnings)
        }
    };
    trace.launched();
    context.progress.started();
    let stop = Arc::new(AtomicBool::new(false));
    let stdout = spawn_output_reader(
        stdout_pipe,
        stdout_file,
        BASH_OUTPUT_LIMIT_BYTES,
        stop.clone(),
        context.progress.clone(),
        "stdout",
        terminal,
    );
    let stderr = stderr_pipe.map(|pipe| {
        spawn_output_reader(
            pipe,
            stderr_file,
            BASH_OUTPUT_LIMIT_BYTES,
            stop.clone(),
            context.progress.clone(),
            "stderr",
            false,
        )
    });
    let input = terminal_input.map(|text| {
        let text = text.replace("\r\n", "\n").replace('\n', "\r");
        let mut input = stdin_pipe.take().expect("ConPTY input");
        thread::spawn(move || {
            input.write_all(text.as_bytes())?;
            input.flush()?;
            // Keep the input pipe alive until after process exit. Closing it
            // early would request ConPTY shutdown instead of merely sending EOF.
            Ok::<_, std::io::Error>(input)
        })
    });
    if !terminal {
        stdin_pipe.take();
    }
    let wait = wait(
        &mut child,
        &mut warnings,
        timeout_seconds.map(Duration::from_secs),
        &context.cancellation,
    );
    let interrupt = !matches!(wait, Ok((_, false, false)));
    let cleanup = child.stop(interrupt);
    stop.store(true, AtomicOrdering::Release);
    stdout.thread().unpark();
    if let Some(reader) = &stderr {
        reader.thread().unpark();
    }
    if let Err(error) = cleanup.map_err(KernelError::Other) {
        trace.at(Phase::Cleanup, "processTree");
        return shell_cleanup_failure(wait, error);
    }
    trace.reaped();
    let input_result = match input {
        Some(input) => input
            .join()
            .map_err(|_| KernelError::Other("Shell input writer panicked".into()))
            .and_then(|result| {
                result
                    .map(|_| ())
                    .map_err(|error| KernelError::Other(format!("Write Shell input: {error}")))
            }),
        None => Ok(()),
    };
    let stdout = join_output_reader(stdout, "stdout");
    let stderr = match stderr {
        Some(reader) => join_output_reader(reader, "stderr"),
        None => Ok(CapturedOutput {
            bytes: Vec::new(),
            truncated: false,
        }),
    };
    let (stdout, stderr) = match combine_shell_results(stdout, stderr) {
        Ok(streams) => streams,
        Err(error) => {
            trace.at(Phase::Cleanup, "output");
            return combine_shell_results(shell_cleanup_failure(wait, error), input_result)
                .map(|(result, ())| result);
        }
    };
    let mut result = finish_reaped_output(
        invocation_id,
        tool_name,
        timeout_seconds,
        started,
        wait,
        archive,
        stdout,
        stderr,
    )
    .inspect_err(|_| trace.at(Phase::Cleanup, "output"))?;
    if let Err(error) = input_result {
        record_failure(&mut result, "tool_execution_failed", error.to_string());
    }
    if !warnings.is_empty() {
        result.output["sandboxWarnings"] = warnings.into();
    }
    Ok(result)
}

fn output_pipe(pipe: fs::File) -> Box<dyn Read + Send> {
    Box::new(output::WindowsPipe(pipe))
}

// A later failure must not erase a program exit, cancellation or archive.
fn record_failure(result: &mut KernelToolExecutionResult, code: &str, message: String) {
    result.outcome = KernelToolExecutionOutcome::Failed;
    result.output["success"] = false.into();
    if let Some(primary) = &mut result.error {
        primary.message.push_str(&format!("; {message}"));
    } else {
        result.error = Some(KernelToolExecutionFailure {
            code: code.into(),
            message,
        });
    }
}

// A terminal helper may fail after dispatch without reporting a status.
// The Job is empty and both readers finished, so retain the real streams
// and the original error without fabricating a program exit.
fn finish_reaped_output(
    invocation_id: String,
    tool_name: &str,
    timeout_seconds: Option<u64>,
    started: Instant,
    wait: KernelResult<(i32, bool, bool)>,
    archive: ShellOutputArchive,
    stdout: CapturedOutput,
    stderr: CapturedOutput,
) -> KernelResult<KernelToolExecutionResult> {
    let (exit_code, timed_out, cancelled) = match &wait {
        Ok((code, timeout, cancel)) => (Some(*code), *timeout, *cancel),
        Err(_) => (None, false, false),
    };
    let output = complete_shell_output(
        invocation_id,
        tool_name,
        timeout_seconds,
        started,
        exit_code,
        timed_out,
        cancelled,
        archive,
        stdout,
        stderr,
    );
    let mut result = match output {
        Ok(result) => result,
        Err(cleanup) => return shell_cleanup_failure(wait, cleanup),
    };
    if let Err(error) = wait {
        result.error = Some(KernelToolExecutionFailure {
            code: "tool_execution_failed".into(),
            message: error.to_string(),
        });
    }
    Ok(result)
}

fn wait(
    child: &mut Running,
    warnings: &mut Vec<String>,
    timeout: Option<Duration>,
    cancellation: &KernelCancellationToken,
) -> KernelResult<(i32, bool, bool)> {
    let deadline = timeout.map(|timeout| Instant::now() + timeout);
    loop {
        if let Some(code) = child.poll(warnings).map_err(KernelError::Other)? {
            return Ok((code, false, false));
        }
        if cancellation.is_cancelled() {
            return Ok((1, false, true));
        }
        if deadline.is_some_and(|deadline| Instant::now() >= deadline) {
            return Ok((1, true, false));
        }
        thread::sleep(PROCESS_POLL_INTERVAL);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Fixture(PathBuf);
    impl Fixture {
        fn new() -> Self {
            let root = std::env::temp_dir().join(new_process_scope_id());
            for path in ["workspace/.git", "scratch", "home"] {
                fs::create_dir_all(root.join(path)).unwrap();
            }
            fs::write(root.join("workspace/README.txt"), "workspace-readable").unwrap();
            fs::write(root.join("workspace/.git/config"), "protected").unwrap();
            fs::write(root.join("private.txt"), "outside-private-data").unwrap();
            Self(root.canonicalize().unwrap())
        }
        fn context(&self) -> KernelToolExecutionContext {
            let root = self.0.join("workspace");
            let mut files = crate::file_access::FileAccessScope::workspace(&root).unwrap();
            files.home = Some(self.0.join("home"));
            KernelToolExecutionContext {
                output_directory: Some(self.0.join(new_process_scope_id())),
                workspace_root: Some(root.to_string_lossy().into_owned()),
                workspace_id: Some("test".into()),
                private_resolved_targets: Vec::new(),
                workspace_write_targets: None,
                file_access: files,
                cancellation: Default::default(),
                progress: Default::default(),
            }
        }
        fn run(
            &self,
            script: &str,
            mode: &str,
            timeout: Option<u64>,
            context: &KernelToolExecutionContext,
        ) -> KernelToolExecutionResult {
            self.try_run(script, mode, timeout, context).unwrap()
        }
        fn try_run(
            &self,
            script: &str,
            mode: &str,
            timeout: Option<u64>,
            context: &KernelToolExecutionContext,
        ) -> KernelResult<KernelToolExecutionResult> {
            let mut context = context.clone();
            context.output_directory = Some(self.0.join(new_process_scope_id()));
            let system = PathBuf::from(std::env::var_os("SystemRoot").unwrap());
            let mut command = Command::new(system.join("System32/cmd.exe"));
            command
                .args(["/d", "/c", script])
                .current_dir(self.0.join("workspace"))
                .env_clear()
                .env("SystemRoot", system)
                .env("LOCALAPPDATA", self.0.join("home"))
                .env("TEMP", self.0.join("scratch"))
                .env("TMP", self.0.join("scratch"));
            execute(
                "native-windows-test".into(),
                command,
                timeout,
                "powershell",
                &context,
                &self.0.join("workspace"),
                mode,
                &self.0.join("scratch"),
                None,
                &mut Trace::native(context.file_access.network_access),
            )
        }
    }
    impl Drop for Fixture {
        fn drop(&mut self) {
            fs::remove_dir_all(&self.0).unwrap();
        }
    }

    #[test]
    fn a_later_error_does_not_erase_an_observed_verifier_exit_or_cancellation() {
        let mut result = ok(
            "attempt".into(),
            serde_json::json!({
                "exitCode": 0, "stdout": "commit", "success": true,
                "fullOutput": {"stdout": {"bytes":6}}
            }),
        );
        record_failure(
            &mut result,
            "tool_execution_cancelled",
            "Cancelled before tag publication".into(),
        );
        record_failure(
            &mut result,
            "tool_execution_failed",
            "Broken input pipe".into(),
        );
        let error = result.error.unwrap();
        assert_eq!(error.code, "tool_execution_cancelled");
        assert!(error.message.contains("Cancelled before tag publication"));
        assert!(error.message.contains("Broken input pipe"));
        assert_eq!(result.outcome, KernelToolExecutionOutcome::Failed);
        assert_eq!(result.output["success"], false);
        assert_eq!(result.output["exitCode"], 0);
        assert_eq!(result.output["fullOutput"]["stdout"]["bytes"], 6);
    }

    #[test]
    fn a_reaped_helper_failure_keeps_the_cause_and_archives_without_an_exit() {
        let fixture = Fixture::new();
        let context = fixture.context();
        let archive = ShellOutputArchive::create(&context).unwrap();
        archive
            .open("stdout")
            .unwrap()
            .write_all(b"partial")
            .unwrap();
        let mut trace = Trace::prepared("windows-mxc", false);
        trace.launched();
        trace.reaped();
        let result = finish_reaped_output(
            "attempt".into(),
            "powershell",
            None,
            Instant::now(),
            Err(KernelError::Other(
                "MXC helper failed after dispatch".into(),
            )),
            archive,
            CapturedOutput {
                bytes: b"partial".to_vec(),
                truncated: false,
            },
            CapturedOutput {
                bytes: vec![],
                truncated: false,
            },
        );
        let result = trace.finish(result, Ok(())).unwrap();
        assert_eq!(result.outcome, KernelToolExecutionOutcome::Failed);
        assert!(result
            .error
            .unwrap()
            .message
            .contains("MXC helper failed after dispatch"));
        assert!(result.output["exitCode"].is_null());
        assert_eq!(result.output["timedOut"], false);
        assert_eq!(result.output["fullOutput"]["stdout"]["bytes"], 7);
        assert_eq!(result.output["details"]["sandbox"]["outputArchived"], true);
        assert_eq!(result.output["details"]["sandbox"]["processReaped"], true);
    }

    #[cfg(feature = "windows-mxc")]
    #[test]
    #[ignore = "requires native Windows ProcessContainer"]
    fn windows_mxc_cancelled_after_probe_never_dispatches() {
        for terminal in [false, true] {
            let fixture = Fixture::new();
            let root = fixture.0.join("workspace");
            let scratch = fixture.0.join("scratch");
            let mut context = fixture.context();
            context.file_access.sandbox_backend = Some(windows_mxc::ID.into());
            let system = PathBuf::from(std::env::var_os("SystemRoot").unwrap());
            let mut command = Command::new(system.join("System32/cmd.exe"));
            command
                .args(["/d", "/c", "echo launched>%TEMP%\\witness"])
                .current_dir(&root)
                .env_clear()
                .env("SystemRoot", system)
                .env("TEMP", &scratch);
            let mut trace = Trace::prepared(windows_mxc::ID, false);
            let prepared = windows_mxc::prepare(
                &command,
                &context,
                &root,
                "read",
                &scratch,
                "powershell",
                terminal,
                &mut trace,
            )
            .unwrap();
            assert!(trace.mxc_probe.is_some());
            context.cancellation.cancel();
            let result = run(
                "probe-cancel".into(),
                command,
                Some(5),
                "powershell",
                &context,
                terminal.then_some(""),
                Launch::Mxc(prepared),
                &mut trace,
            );
            assert!(
                matches!(
                    result,
                    Err(KernelError::Structured {
                        code: "tool_execution_cancelled",
                        ..
                    })
                ),
                "{result:?}"
            );
            assert!(!scratch.join("witness").exists());
            assert!(!context.output_directory.as_ref().unwrap().exists());
        }
    }

    #[cfg(feature = "windows-mxc")]
    #[test]
    #[ignore = "requires native Windows ProcessContainer and PowerShell"]
    fn windows_mxc_cancels_after_output_and_cleans_up() {
        let fixture = Fixture::new();
        let program = crate::shell_environment::discover("powershell").unwrap();
        let path = crate::shell_environment::resolved_agent_shell_path().unwrap();
        let mut context = fixture.context();
        context.private_resolved_targets = vec![context.workspace_root.clone().unwrap()];
        context.file_access.sandbox_backend = Some(windows_mxc::ID.into());
        context
            .file_access
            .read
            .push(program.executable.parent().unwrap().to_path_buf());
        let cancel = context.cancellation.clone();
        context.progress = KernelProgressSink::new(move |progress| {
            if matches!(progress, KernelToolProgress::Output { ref stream, .. } if stream == "stdout")
            {
                cancel.cancel();
            }
        });
        let executor = ConfiguredShellExecutor {
            program: Some(program),
            execution_path: Some(path.into_string().unwrap()),
            temporary_root: Some(fixture.0.join("scratch")),
            environment_revision: 0,
            sandbox_backends: Default::default(),
        };
        let invocation = crate::executors::tests::invocation(
            "mxc-cancel",
            "powershell",
            serde_json::json!({
                "command":"Get-Content -LiteralPath README.txt; Start-Sleep -Seconds 20",
                "workspaceMode":"read", "executionScope":"workspace", "timeout":10
            }),
        );
        let result = executor.invoke(invocation, context).unwrap();
        let facts = &result.output["details"]["sandbox"];
        assert_eq!(facts["actualBackend"], windows_mxc::ID, "{}", result.output);
        assert_eq!(facts["processReaped"], true);
        assert_eq!(facts["tempCleanup"], "removed");
        assert_eq!(
            result.output["stdout"].as_str().unwrap().trim(),
            "workspace-readable",
            "{}",
            result.output
        );
        assert_eq!(result.output["timedOut"], false);
        assert_eq!(result.error.unwrap().code, "tool_execution_cancelled");
        assert_eq!(fs::read_dir(fixture.0.join("scratch")).unwrap().count(), 0);
    }

    #[test]
    fn support_check_executes_the_selected_shell_and_refreshes_when_it_changes() {
        let fixture = Fixture::new();
        let invalid = fixture.0.join("invalid-shell.exe");
        fs::write(&invalid, "not a Windows executable").unwrap();
        let mut shell = ShellProgram {
            tool: "powershell".into(),
            executable: invalid,
            dialect: "windowsPowerShell".into(),
        };
        let path = crate::shell_environment::resolved_agent_shell_path()
            .unwrap()
            .into_string()
            .unwrap();
        let unavailable = crate::workspace_sandbox::probe_for_revision(0, &shell, &path);
        assert!(
            !unavailable.available,
            "an installed file is not proof of startup"
        );
        assert!(unavailable.reason.unwrap().contains("Start LPAC Shell"));
        shell.executable = PathBuf::from(std::env::var_os("SystemRoot").unwrap())
            .join("System32/WindowsPowerShell/v1.0/powershell.exe");
        let available = crate::workspace_sandbox::probe_for_revision(0, &shell, &path);
        assert!(available.available, "{:?}", available.reason);
    }

    #[test]
    fn windows_powershell_terminal_reads_supplied_stdin() {
        let fixture = Fixture::new();
        let program = crate::shell_environment::discover("powershell").unwrap();
        let path = crate::shell_environment::resolved_agent_shell_path()
            .unwrap()
            .into_string()
            .unwrap();
        let invocation = crate::executors::tests::invocation(
            "native-powershell-terminal-test",
            "powershell",
            serde_json::json!({
                "command":"$ErrorActionPreference='Stop'; $value=Read-Host; Write-Output ('PTY:' + $value)",
                "workspaceMode":"read", "executionScope":"workspace", "timeout":10,
                "terminal":{"stdin":"hello\n"}
            }),
        );
        let mut context = fixture.context();
        context.private_resolved_targets = vec![context.workspace_root.clone().unwrap()];
        context
            .file_access
            .read
            .push(program.executable.parent().unwrap().to_path_buf());
        let result = invoke_shell(
            invocation,
            context,
            Some(&program),
            Some(&path),
            Some(&fixture.0.join("scratch")),
        )
        .unwrap();
        assert_eq!(result.output["success"], true, "{}", result.output);
        assert!(
            result.output["stdout"]
                .as_str()
                .unwrap()
                .contains("PTY:hello"),
            "{}",
            result.output
        );
        assert!(!Path::new(result.output["paths"]["scratch"].as_str().unwrap()).exists());
    }

    #[test]
    fn windows_powershell_uses_and_cleans_the_kernel_scratch_directory() {
        let fixture = Fixture::new();
        let program = crate::shell_environment::discover("powershell").unwrap();
        let path = crate::shell_environment::resolved_agent_shell_path()
            .unwrap()
            .into_string()
            .unwrap();
        let command = r#"$ErrorActionPreference = 'Stop'
if ($env:TEMP -ne $env:TMPDIR -or $env:TMP -ne $env:TMPDIR) { throw 'TEMP scope changed during startup' }
$file = Join-Path $env:TEMP 'scratch-中文.txt'
[IO.File]::WriteAllText($file, 'scratch-中文')
Write-Output $env:TEMP
Get-Content -LiteralPath $file -Encoding UTF8
try {
    [IO.File]::WriteAllText((Join-Path $PWD 'blocked.txt'), 'unexpected')
    throw 'Project write was allowed'
} catch [UnauthorizedAccessException] { Write-Output 'project-write-denied' }
"#;
        let invocation = crate::executors::tests::invocation(
            "native-powershell-scratch-test",
            "powershell",
            serde_json::json!({"command": command, "workspaceMode": "read", "executionScope": "workspace", "timeout": 30}),
        );
        let mut context = fixture.context();
        context.private_resolved_targets = vec![context.workspace_root.clone().unwrap()];
        context
            .file_access
            .read
            .push(program.executable.parent().unwrap().to_path_buf());
        let result = invoke_shell(
            invocation,
            context,
            Some(&program),
            Some(&path),
            Some(&fixture.0.join("scratch")),
        )
        .unwrap();
        assert_eq!(result.output["success"], true, "{}", result.output);
        let stdout = result.output["stdout"].as_str().unwrap();
        let scratch = result.output["paths"]["scratch"].as_str().unwrap();
        assert!(stdout.contains(scratch), "{stdout}");
        assert!(stdout.contains("scratch-中文"), "{stdout}");
        assert!(stdout.contains("project-write-denied"), "{stdout}");
        assert!(
            !Path::new(scratch).exists(),
            "invocation scratch must be removed"
        );
        assert!(!fixture.0.join("workspace/blocked.txt").exists());
    }

    #[test]
    fn persistent_grants_serve_only_shells_admitted_to_that_path() {
        let fixture = Fixture::new();
        let shared = fixture.0.join("shared");
        fs::create_dir_all(&shared).unwrap();
        fs::write(shared.join("data.txt"), "shared-data").unwrap();
        let admitted = || {
            let mut context = fixture.context();
            context.file_access.read.push(shared.clone());
            context
        };
        let visible = crate::file_access::process_visible_path(&shared.join("data.txt"));
        // The runner escapes inner quotes for argv, which cmd does not parse;
        // the fixture path contains no spaces.
        let script = format!("type {}", visible.display());
        for _ in 0..2 {
            // The second invocation reuses the ACE written by the first.
            let read = fixture.run(&script, "read", Some(10), &admitted());
            assert_eq!(read.output["success"], true, "{}", read.output);
            assert!(read.output["stdout"]
                .as_str()
                .unwrap()
                .contains("shared-data"));
        }
        let denied = fixture.run(&script, "read", Some(10), &fixture.context());
        assert_eq!(
            denied.output["success"], false,
            "a persistent ACE must not leak"
        );
        assert!(!denied.output["stdout"]
            .as_str()
            .unwrap()
            .contains("shared-data"));
        let mut writer = fixture.context();
        writer.file_access.write.push(WorkspaceWriteTarget {
            path: shared.clone(),
            directory: true,
        });
        let write = format!("echo changed>{}", visible.display());
        assert_eq!(
            fixture.run(&write, "read", Some(10), &writer).output["success"],
            true
        );
        // Read access to the same path does not include its write capability.
        let reader = fixture.run(
            &write.replace("changed", "again"),
            "read",
            Some(10),
            &admitted(),
        );
        assert_eq!(reader.output["success"], false);
        assert!(fs::read_to_string(shared.join("data.txt"))
            .unwrap()
            .contains("changed"));
    }

    #[test]
    fn an_ungrantable_startup_root_is_skipped_but_a_required_one_fails() {
        let fixture = Fixture::new();
        let locked = fixture.0.join("locked-tools");
        fs::create_dir_all(&locked).unwrap();
        // Explicit volume grants may survive /inheritance:r. Deny WRITE_DAC to
        // Everyone so even an elevated owner cannot add an ACE.
        let status = Command::new("icacls")
            .arg(&locked)
            .args([
                "/inheritance:r",
                "/grant:r",
                "*S-1-3-4:(OI)(CI)(RX)",
                "/deny",
                "*S-1-1-0:(WDAC)",
            ])
            .output()
            .unwrap();
        assert!(
            status.status.success(),
            "{}",
            String::from_utf8_lossy(&status.stdout)
        );
        let mut context = fixture.context();
        context.file_access.read.push(locked.clone());
        context.file_access.best_effort_read.push(locked.clone());
        let skipped = fixture.run("echo started", "read", Some(10), &context);
        assert_eq!(skipped.output["success"], true, "{}", skipped.output);
        let warnings = skipped.output["sandboxWarnings"].to_string();
        assert!(warnings.contains("locked-tools"), "{warnings}");
        context.file_access.best_effort_read.clear();
        let failed = fixture.try_run("echo started", "read", Some(10), &context);
        assert!(failed.is_err(), "a required grant must not be skipped");
    }

    #[test]
    fn windows_lpac_enforces_admitted_files_and_preserves_exit_status() {
        let fixture = Fixture::new();
        // The fixture names cmd.exe with a forward slash ("System32/cmd.exe"),
        // which cmd itself would parse as switches unless the runner normalizes it.
        let read = fixture.run("type README.txt", "read", Some(10), &fixture.context());
        assert_eq!(read.output["success"], true, "{}", read.output);
        assert!(read.output["stdout"]
            .as_str()
            .unwrap()
            .contains("workspace-readable"));
        let denied = fixture.run("type ..\\private.txt", "read", Some(10), &fixture.context());
        assert_eq!(denied.output["success"], false);
        assert!(!denied.output["stdout"]
            .as_str()
            .unwrap()
            .contains("outside-private-data"));
        let denied = fixture.run(
            "echo unexpected>README.txt",
            "read",
            Some(10),
            &fixture.context(),
        );
        assert_eq!(denied.output["success"], false);
        assert_eq!(
            fs::read_to_string(fixture.0.join("workspace/README.txt")).unwrap(),
            "workspace-readable"
        );
        let mut context = fixture.context();
        context.workspace_write_targets = Some(vec![WorkspaceWriteTarget {
            path: fixture.0.join("workspace/output"),
            directory: true,
        }]);
        assert_eq!(
            fixture
                .run(
                    "echo generated>output\\result.txt",
                    "write",
                    Some(10),
                    &context
                )
                .output["success"],
            true
        );
        assert!(
            fs::read_to_string(fixture.0.join("workspace/output/result.txt"))
                .unwrap()
                .contains("generated")
        );
        // A scope that would write the ancestor of .git is refused before launch.
        let rejected = fixture
            .try_run(
                "echo unexpected>.git\\config",
                "write",
                Some(10),
                &fixture.context(),
            )
            .unwrap_err();
        assert!(
            matches!(
                rejected,
                KernelError::Structured {
                    code: "workspace_shell_write_scope_protected",
                    ..
                }
            ),
            "{rejected}"
        );
        assert!(rejected.to_string().contains("protected"), "{rejected}");
        assert_eq!(
            fixture
                .run("echo unexpected>.git\\config", "write", Some(10), &context)
                .output["success"],
            false
        );
        assert_eq!(
            fs::read_to_string(fixture.0.join("workspace/.git/config")).unwrap(),
            "protected"
        );
        // Prior output grants must not allow a later read-only Shell to write project files.
        let reader = fixture.run("echo late>README.txt", "read", Some(10), &fixture.context());
        assert_eq!(reader.output["success"], false, "{}", reader.output);
        let mut context = fixture.context();
        context.file_access.write.push(WorkspaceWriteTarget {
            path: fixture.0.join("workspace/.git/config"),
            directory: false,
        });
        assert_eq!(
            fixture
                .run("echo approved>.git\\config", "read", Some(10), &context)
                .output["success"],
            true
        );
        // The persistent exception ACE serves only Shells that carry its approval.
        let unapproved = fixture.run(
            "echo again>.git\\config",
            "read",
            Some(10),
            &fixture.context(),
        );
        assert_eq!(unapproved.output["success"], false, "{}", unapproved.output);
        // An explicit directory resource capability serves only the admitted Shell.
        let mut context = fixture.context();
        context.file_access.write.push(WorkspaceWriteTarget {
            path: fixture.0.join("workspace/.git"),
            directory: true,
        });
        let approved = fixture.run("echo hook>.git\\hook.txt", "read", Some(10), &context);
        assert_eq!(approved.output["success"], true, "{}", approved.output);
        let again = fixture.run(
            "echo hook>.git\\other.txt",
            "read",
            Some(10),
            &fixture.context(),
        );
        assert_eq!(again.output["success"], false, "{}", again.output);
        assert!(!fixture.0.join("workspace/.git/other.txt").exists());
        let nonzero = fixture.run("exit /b 7", "read", Some(10), &fixture.context());
        assert_eq!(nonzero.output["exitCode"], 7);
        assert_eq!(nonzero.error.unwrap().code, "powershell_exit_nonzero");
    }

    #[test]
    fn windows_lpac_timeout_and_cancellation_keep_their_failure_facts() {
        let fixture = Fixture::new();
        let timeout = fixture.run(
            "for /L %i in (0,0,1) do @rem wait",
            "read",
            Some(1),
            &fixture.context(),
        );
        assert_eq!(timeout.output["timedOut"], true);
        assert_eq!(timeout.error.unwrap().code, "powershell_timed_out");
        let mut context = fixture.context();
        let cancellation = context.cancellation.clone();
        context.progress = KernelProgressSink::new(move |progress| {
            if matches!(progress, KernelToolProgress::Started { .. }) {
                cancellation.cancel();
            }
        });
        let cancelled = fixture.run("for /L %i in (0,0,1) do @rem wait", "read", None, &context);
        assert_eq!(cancelled.output["timedOut"], false);
        assert_eq!(cancelled.error.unwrap().code, "tool_execution_cancelled");
    }
}
