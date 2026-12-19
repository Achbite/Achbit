//! Wait for a direct child. Its adapter still owns descendant and output cleanup.
use super::*;

use std::process::{Child, ExitStatus};

pub(in crate::executors) fn wait_for_bounded_child(
    child: &mut Child,
    timeout: Option<Duration>,
    cancellation: &KernelCancellationToken,
) -> KernelResult<(ExitStatus, bool, bool)> {
    let deadline = timeout.map(|timeout| Instant::now() + timeout);
    let wait_error = |error| KernelError::Other(format!("wait for bash exit: {error}"));
    if let Some(status) = child.try_wait().map_err(wait_error)? {
        return Ok((status, false, false));
    }
    let exit = exit_wait::ChildExit::new(child).map_err(wait_error)?;
    loop {
        if let Some(status) = child
            .try_wait()
            .map_err(|error| KernelError::Other(format!("poll bash: {error}")))?
        {
            return Ok((status, false, false));
        }
        if cancellation.is_cancelled() {
            return terminate_child(child).map(|status| (status, false, true));
        }
        if deadline.is_some_and(|deadline| Instant::now() >= deadline) {
            return terminate_child(child).map(|status| (status, true, false));
        }
        // Wake on exit, but keep checking cancellation while the child is running.
        let interval = deadline.map_or(PROCESS_POLL_INTERVAL, |end| {
            PROCESS_POLL_INTERVAL.min(end.saturating_duration_since(Instant::now()))
        });
        exit.wait(interval).map_err(wait_error)?;
    }
}

#[cfg(unix)]
pub(super) fn terminate_child(child: &mut Child) -> KernelResult<ExitStatus> {
    if let Some(status) = child
        .try_wait()
        .map_err(|error| KernelError::Other(format!("poll bash termination: {error}")))?
    {
        return Ok(status);
    }
    signal_process_group(child.id(), UNIX_SIGTERM)?;
    let deadline = Instant::now() + PROCESS_TERMINATION_GRACE;
    loop {
        if let Some(status) = child
            .try_wait()
            .map_err(|error| KernelError::Other(format!("poll timed-out bash: {error}")))?
        {
            return Ok(status);
        }
        if Instant::now() >= deadline {
            break;
        }
        thread::sleep(PROCESS_POLL_INTERVAL);
    }
    signal_process_group(child.id(), UNIX_SIGKILL)?;
    child
        .wait()
        .map_err(|error| KernelError::Other(format!("reap timed-out bash: {error}")))
}

#[cfg(not(unix))]
pub(super) fn terminate_child(child: &mut Child) -> KernelResult<ExitStatus> {
    if let Some(status) = child
        .try_wait()
        .map_err(|error| KernelError::Other(format!("poll bash termination: {error}")))?
    {
        return Ok(status);
    }
    child
        .kill()
        .map_err(|error| KernelError::Other(format!("terminate bash: {error}")))?;
    child
        .wait()
        .map_err(|error| KernelError::Other(format!("reap timed-out bash: {error}")))
}
