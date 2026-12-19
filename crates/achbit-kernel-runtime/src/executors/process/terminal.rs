use super::*;

use portable_pty::{native_pty_system, CommandBuilder, PtySize};

const BASH_TERMINAL_COLS: u16 = 120;
const BASH_TERMINAL_ROWS: u16 = 30;

pub(super) fn open() -> KernelResult<portable_pty::PtyPair> {
    native_pty_system()
        .openpty(PtySize {
            rows: BASH_TERMINAL_ROWS,
            cols: BASH_TERMINAL_COLS,
            pixel_width: 0,
            pixel_height: 0,
        })
        .map_err(|error| KernelError::Other(format!("open bash pty: {error}")))
}

pub(super) fn execute(
    run: ShellRun<'_>,
    pty: portable_pty::PtyPair,
    terminal_stdin: &str,
    prepared_command: PreparedShellCommand,
    environment: AgentShellEnvironment,
    cwd: &Path,
    trace: &mut Trace<'_>,
) -> KernelResult<KernelToolExecutionResult> {
    let ShellRun {
        invocation_id,
        timeout_seconds,
        tool_name,
        context,
        #[cfg(target_os = "macos")]
        process_scope_id,
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        launch_receipt,
    } = run;
    let mut command = CommandBuilder::new(&prepared_command.program);
    command.args(&prepared_command.arguments);
    environment.apply_to_terminal(&mut command);
    command.cwd(cwd);

    let archive = ShellOutputArchive::create(context)?;
    let stdout_file = archive.open("stdout")?;
    #[cfg(unix)]
    if let Some(fd) = pty.master.as_raw_fd() {
        set_raw_fd_nonblocking(fd, "pty")?;
    }
    let reader = pty
        .master
        .try_clone_reader()
        .map_err(|error| KernelError::Other(format!("clone bash pty reader: {error}")))?;
    let mut writer = pty
        .master
        .take_writer()
        .map_err(|error| KernelError::Other(format!("open bash pty writer: {error}")))?;
    trace.at(Phase::Launch, "spawn");
    let mut spawned_child = pty.slave.spawn_command(command).map_err(|error| {
        KernelError::Other(format!("spawn bash pty in {}: {error}", cwd.display()))
    })?;
    #[cfg(windows)]
    let process_job = match spawned_child
        .process_id()
        .map(windows_job::ProcessJob::attach)
    {
        Some(Ok(job)) => job,
        result => {
            let error = result.and_then(Result::err).unwrap_or_else(|| {
                KernelError::Other("Shell PTY process identity is unavailable".into())
            });
            return combine_shell_results(
                Err(error),
                terminate_untracked_pty_child(&mut *spawned_child),
            )
            .map(|(result, ())| result);
        }
    };
    #[cfg(unix)]
    let Some(process_id) = spawned_child.process_id() else {
        return combine_shell_results(
            Err(KernelError::Other(
                "bash pty child process identity is unavailable".to_string(),
            )),
            terminate_untracked_pty_child(&mut *spawned_child),
        )
        .map(|(result, ())| result);
    };
    #[cfg(unix)]
    let mut child = PtyChildGuard::new(spawned_child, process_id);
    #[cfg(not(unix))]
    let mut child = PtyChildGuard::new(spawned_child);
    #[cfg(target_os = "macos")]
    let mut process_scope_guard =
        process_scope_id.map(|scope| ProcessScopeGuard::new(process_id, scope.to_owned()));
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    if let Some(receipt) = launch_receipt {
        if let Err(e) = receipt.confirm(process_id) {
            return combine_shell_results(
                Err(KernelError::Other(format!("Shell launch: {e}"))),
                child.terminate_and_wait(),
            )
            .map(|(v, _)| v);
        }
    }
    trace.launched();
    context.progress.started();
    drop(pty.slave);

    let stop_capture = Arc::new(AtomicBool::new(false));
    let stdout_reader = spawn_output_reader(
        reader,
        stdout_file,
        BASH_OUTPUT_LIMIT_BYTES,
        Arc::clone(&stop_capture),
        context.progress.clone(),
        "stdout",
        true,
    );
    let write_result = writer
        .write_all(terminal_stdin.as_bytes())
        .and_then(|_| writer.flush())
        .map_err(|error| KernelError::Other(format!("write bash pty stdin: {error}")));
    drop(writer);
    let started = Instant::now();
    let wait_result = write_result.and_then(|()| {
        wait_for_bounded_pty_child(
            &mut child,
            timeout_seconds.map(Duration::from_secs),
            &context.cancellation,
        )
    });
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    let wait_result = shell_guardian::Receipt::completed(launch_receipt, wait_result);
    if let Ok((status, timed_out, cancelled)) = &wait_result {
        trace.observe_exit(
            i32::try_from(status.exit_code()).ok(),
            *timed_out,
            *cancelled,
            started.elapsed(),
        );
    }
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    if shell_guardian::Receipt::group_finished(launch_receipt, &wait_result) {
        // The group's own guardian already stopped it. Never target a reused PID.
        child.active = false;
    }
    let process_cleanup = child.terminate_and_wait().map(|_| ());
    #[cfg(windows)]
    let process_cleanup =
        combine_shell_results(process_cleanup, process_job.terminate()).map(|_| ());
    #[cfg(target_os = "macos")]
    let process_cleanup = combine_shell_results(
        process_cleanup,
        match process_scope_guard.as_mut() {
            Some(guard) => guard.terminate(),
            None => Ok(()),
        },
    )
    .map(|_| ());
    stop_capture.store(true, AtomicOrdering::Release);
    stdout_reader.thread().unpark();
    if let Err(cleanup) = process_cleanup {
        trace.at(Phase::Cleanup, "processTree");
        return shell_cleanup_failure(wait_result, cleanup);
    }
    trace.reaped();
    drop(pty.master);
    let stdout_result = join_output_reader(stdout_reader, "pty");

    let stdout = match stdout_result {
        Ok(stdout) => stdout,
        Err(error) => {
            trace.at(Phase::Cleanup, "output");
            return shell_cleanup_failure(wait_result, error);
        }
    };
    let (status, timed_out, cancelled) = wait_result?;

    // The PTY multiplexes both streams. Keep the single archive and a blank stderr.
    complete_shell_output(
        invocation_id,
        tool_name,
        timeout_seconds,
        started,
        i32::try_from(status.exit_code()).ok(),
        timed_out,
        cancelled,
        archive,
        stdout,
        CapturedOutput {
            bytes: Vec::new(),
            truncated: false,
        },
    )
    .inspect_err(|_| trace.at(Phase::Cleanup, "output"))
}

fn terminate_untracked_pty_child(child: &mut dyn portable_pty::Child) -> KernelResult<()> {
    child
        .kill()
        .map_err(|error| KernelError::Other(format!("terminate bash pty child: {error}")))?;
    child
        .wait()
        .map_err(|error| KernelError::Other(format!("reap bash pty child: {error}")))?;
    Ok(())
}

struct PtyChildGuard {
    child: Box<dyn portable_pty::Child + Send + Sync>,
    #[cfg(unix)]
    process_id: u32,
    active: bool,
}

impl PtyChildGuard {
    #[cfg(unix)]
    fn new(child: Box<dyn portable_pty::Child + Send + Sync>, process_id: u32) -> Self {
        Self {
            child,
            process_id,
            active: true,
        }
    }

    #[cfg(not(unix))]
    fn new(child: Box<dyn portable_pty::Child + Send + Sync>) -> Self {
        Self {
            child,
            active: true,
        }
    }

    fn terminate_and_wait(&mut self) -> KernelResult<portable_pty::ExitStatus> {
        if !self.active {
            return self
                .child
                .wait()
                .map_err(|error| KernelError::Other(format!("reap bash pty child: {error}")));
        }
        #[cfg(unix)]
        {
            signal_process_group(self.process_id, UNIX_SIGTERM)?;
            let deadline = Instant::now() + PROCESS_TERMINATION_GRACE;
            loop {
                if let Some(status) = self.child.try_wait().map_err(|error| {
                    KernelError::Other(format!("poll bash pty termination: {error}"))
                })? {
                    terminate_remaining_process_group(self.process_id)?;
                    self.active = false;
                    return Ok(status);
                }
                if Instant::now() >= deadline {
                    break;
                }
                thread::sleep(PROCESS_POLL_INTERVAL);
            }
            signal_process_group(self.process_id, UNIX_SIGKILL)?;
        }
        #[cfg(not(unix))]
        if let Some(status) = self
            .child
            .try_wait()
            .map_err(|error| KernelError::Other(format!("poll bash pty termination: {error}")))?
        {
            self.active = false;
            return Ok(status);
        }
        #[cfg(not(unix))]
        self.child
            .kill()
            .map_err(|error| KernelError::Other(format!("terminate bash pty child: {error}")))?;
        let status = self
            .child
            .wait()
            .map_err(|error| KernelError::Other(format!("reap bash pty child: {error}")))?;
        #[cfg(unix)]
        terminate_remaining_process_group(self.process_id)?;
        self.active = false;
        Ok(status)
    }
}

impl Drop for PtyChildGuard {
    fn drop(&mut self) {
        if self.active {
            let _ = self.terminate_and_wait();
        }
    }
}

fn wait_for_bounded_pty_child(
    child: &mut PtyChildGuard,
    timeout: Option<Duration>,
    cancellation: &KernelCancellationToken,
) -> KernelResult<(portable_pty::ExitStatus, bool, bool)> {
    let deadline = timeout.map(|timeout| Instant::now() + timeout);
    loop {
        if let Some(status) = child
            .child
            .try_wait()
            .map_err(|error| KernelError::Other(format!("poll bash pty: {error}")))?
        {
            return Ok((status, false, false));
        }
        if cancellation.is_cancelled() {
            return child
                .terminate_and_wait()
                .map(|status| (status, false, true));
        }
        if deadline.is_some_and(|deadline| Instant::now() >= deadline) {
            return child
                .terminate_and_wait()
                .map(|status| (status, true, false));
        }
        thread::sleep(PROCESS_POLL_INTERVAL);
    }
}
