use super::*;

#[cfg(unix)]
use std::os::fd::AsRawFd;
#[cfg(unix)]
use std::os::unix::process::CommandExt;
use std::process::{Child, Stdio};

#[cfg(unix)]
fn set_pipe_nonblocking(reader: &impl AsRawFd, stream: &str) -> KernelResult<()> {
    set_raw_fd_nonblocking(reader.as_raw_fd(), stream)
}

/// Execute an already prepared CLI command. Kernel admission belongs to its caller.
/// Plugins share the Shell runner's output, timeout and cancellation lifecycle.
pub fn execute_cli_command(
    invocation_id: String,
    process: Command,
    timeout_seconds: Option<u64>,
    tool_name: &str,
    context: &KernelToolExecutionContext,
    process_scope_id: Option<&str>,
) -> KernelResult<KernelToolExecutionResult> {
    let run = ShellRun {
        invocation_id,
        timeout_seconds,
        tool_name,
        context,
        #[cfg(target_os = "macos")]
        process_scope_id,
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        launch_receipt: None,
    };
    #[cfg(not(target_os = "macos"))]
    let _ = process_scope_id;
    execute(run, process, &mut Trace::native(false))
}

pub(super) fn execute(
    run: ShellRun<'_>,
    mut process: Command,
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
    #[cfg(unix)]
    process.process_group(0);
    process
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let started = Instant::now();
    let archive = ShellOutputArchive::create(context)?;
    let stdout_file = archive.open("stdout")?;
    let stderr_file = archive.open("stderr")?;
    // No instruction runs before the Job owns the process, so no descendant can
    // start outside it (the workspace LPAC runner follows the same order).
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        process.creation_flags(windows_sys::Win32::System::Threading::CREATE_SUSPENDED);
    }
    trace.at(Phase::Launch, "spawn");
    let mut child = process.spawn().map_err(|error| {
        trace.os_error(
            if cfg!(windows) { "win32" } else { "errno" },
            error.raw_os_error(),
        );
        KernelError::Other(format!(
            "spawn {tool_name} in {}: {error}",
            process.get_program().to_string_lossy()
        ))
    })?;
    #[cfg(windows)]
    let process_job = match windows_job::ProcessJob::attach(child.id()).and_then(|job| {
        windows_job::resume_suspended(child.id())?;
        Ok(job)
    }) {
        Ok(job) => job,
        Err(error) => {
            return combine_shell_results(Err(error), terminate_child(&mut child))
                .map(|(result, _)| result);
        }
    };
    #[cfg(unix)]
    let child_id = child.id();
    #[cfg(target_os = "macos")]
    let mut process_scope_guard =
        process_scope_id.map(|scope| ProcessScopeGuard::new(child_id, scope.to_owned()));
    #[allow(unused_mut)]
    let mut stop_process = |child: &mut Child| {
        let reaped = terminate_child(child).map(|_| ());
        #[cfg(windows)]
        let descendants = process_job
            .terminate()
            .and_then(|()| process_job.wait_empty());
        #[cfg(all(unix, not(target_os = "macos")))]
        let descendants = terminate_remaining_process_group(child_id);
        #[cfg(target_os = "macos")]
        let descendants = match process_scope_guard.as_mut() {
            Some(guard) => guard.terminate(),
            None => terminate_remaining_process_group(child_id),
        };
        #[cfg(not(any(unix, windows)))]
        let descendants = Ok(());
        combine_shell_results(reaped, descendants).map(|_| ())
    };
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    if let Some(receipt) = launch_receipt {
        if let Err(e) = receipt.confirm(child_id) {
            return combine_shell_results(
                Err(KernelError::Other(format!("Shell launch: {e}"))),
                stop_process(&mut child),
            )
            .map(|(v, _)| v);
        }
    }
    trace.launched();
    context.progress.started();
    let pipes = (|| {
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| KernelError::Other("bash stdout pipe is unavailable".to_string()))?;
        let stderr = child
            .stderr
            .take()
            .ok_or_else(|| KernelError::Other("bash stderr pipe is unavailable".to_string()))?;
        #[cfg(unix)]
        {
            set_pipe_nonblocking(&stdout, "stdout")?;
            set_pipe_nonblocking(&stderr, "stderr")?;
        }
        #[cfg(windows)]
        let (stdout, stderr) = (output::WindowsPipe(stdout), output::WindowsPipe(stderr));
        Ok((stdout, stderr))
    })();
    let (stdout, stderr) = match pipes {
        Ok(pipes) => pipes,
        Err(error) => {
            return combine_shell_results(Err(error), stop_process(&mut child))
                .map(|(result, ())| result)
        }
    };
    let stop_capture = Arc::new(AtomicBool::new(false));
    let stdout_reader = spawn_output_reader(
        stdout,
        stdout_file,
        BASH_OUTPUT_LIMIT_BYTES,
        Arc::clone(&stop_capture),
        context.progress.clone(),
        "stdout",
        false,
    );
    let stderr_reader = spawn_output_reader(
        stderr,
        stderr_file,
        BASH_OUTPUT_LIMIT_BYTES,
        Arc::clone(&stop_capture),
        context.progress.clone(),
        "stderr",
        false,
    );

    let wait_result = wait_for_bounded_child(
        &mut child,
        timeout_seconds.map(Duration::from_secs),
        &context.cancellation,
    );
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    let wait_result = shell_guardian::Receipt::completed(launch_receipt, wait_result);
    if let Ok((status, timed_out, cancelled)) = &wait_result {
        trace.observe_exit(status.code(), *timed_out, *cancelled, started.elapsed());
    }
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    let group_finished = shell_guardian::Receipt::group_finished(launch_receipt, &wait_result);
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    let group_finished = false;
    let process_cleanup = if group_finished {
        Ok(())
    } else {
        stop_process(&mut child)
    };
    stop_capture.store(true, AtomicOrdering::Release);
    stdout_reader.thread().unpark();
    stderr_reader.thread().unpark();
    if let Err(cleanup) = process_cleanup {
        trace.at(Phase::Cleanup, "processTree");
        return shell_cleanup_failure(wait_result, cleanup);
    }
    trace.reaped();
    let stdout_result = join_output_reader(stdout_reader, "stdout");
    let stderr_result = join_output_reader(stderr_reader, "stderr");

    let (stdout, stderr) = match combine_shell_results(stdout_result, stderr_result) {
        Ok(streams) => streams,
        Err(error) => {
            trace.at(Phase::Cleanup, "output");
            return shell_cleanup_failure(wait_result, error);
        }
    };
    let (status, timed_out, cancelled) = wait_result?;
    complete_shell_output(
        invocation_id,
        tool_name,
        timeout_seconds,
        started,
        status.code(),
        timed_out,
        cancelled,
        archive,
        stdout,
        stderr,
    )
    .inspect_err(|_| trace.at(Phase::Cleanup, "output"))
}
