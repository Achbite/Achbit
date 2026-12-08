//! Windows one-shot member execution. The blocking owner outlives all pipe
//! workers and settles only after the LPAC Job has been reaped.
use super::{Sandbox, Trace, finish, member_bridge::Bridge, runner};
use crate::file_access::FileAccessScope;
use std::{
    io::{Read, Write},
    path::Path,
    process::Command,
    thread,
    time::{Duration, Instant},
};

/// The Host records the verified backend while the new process is still suspended.
pub struct Launch<'a> {
    pub command: &'a Command,
    pub workspace: &'a Path,
    pub scratch: &'a Path,
    pub files: &'a FileAccessScope,
    pub record_ready: &'a dyn Fn() -> Result<(), String>,
}

pub struct Request<'a> {
    pub launch: Launch<'a>,
    pub payload: &'a [u8],
    pub timeout: Duration,
    pub max_output: usize,
}

pub fn execute(
    request: Request<'_>,
    cancelled: impl Fn() -> bool,
    released: &mut bool,
) -> Result<String, String> {
    with_child(&request.launch, &cancelled, released, |child, released| {
        exchange(child, &request, &cancelled, released)
    })
}

pub type Stream = tokio::io::Join<tokio::io::DuplexStream, tokio::io::DuplexStream>;

/// Run a vendor protocol on a blocking Job owner. The closure owns the protocol
/// deadline and cancellation. The owner reaps the tree before joining the pipes.
pub fn interact<T, F: std::future::Future<Output = Result<T, String>>>(
    launch: &Launch<'_>,
    runtime: &tokio::runtime::Handle,
    cancelled: impl Fn() -> bool,
    released: &mut bool,
    protocol: impl FnOnce(Stream) -> F,
) -> Result<T, String> {
    with_child(launch, cancelled, released, |child, released| {
        let (stream, bridge) = Bridge::open(child, runtime);
        let outcome = runtime.block_on(protocol(stream));
        let stopped = bridge.close(child);
        *released = stopped.is_ok();
        finish(outcome, stopped)
    })
}

fn with_child<T>(
    launch: &Launch<'_>,
    cancelled: impl Fn() -> bool,
    released: &mut bool,
    exchange: impl FnOnce(&mut runner::Child, &mut bool) -> Result<T, String>,
) -> Result<T, String> {
    if cancelled() {
        return Err("external_agent_cancelled".into());
    }
    let tool = "external-agent";
    let mut trace = Trace::native(launch.files.network_access);
    let mut sandbox = Sandbox::prepare(
        launch.workspace,
        "read",
        None,
        launch.scratch,
        Path::new(launch.command.get_program()),
        launch.files,
        tool,
        &mut trace,
    )
    .map_err(|e| format!("external_agent_launch_failed: {e}"))?;
    if cancelled() {
        return Err("external_agent_cancelled".into());
    }
    let record_ready = || {
        if cancelled() {
            return Err("external_agent_cancelled".into());
        }
        (launch.record_ready)()
            .map_err(|error| format!("external_agent_backend_receipt_failed: {error}"))
    };
    let mut child = match sandbox.spawn_and_record(launch.command, false, &mut trace, record_ready)
    {
        Ok(child) => child,
        Err(error) => {
            *released = trace.process_reaped != Some(false);
            return finish(
                Err(format!("external_agent_launch_failed: {error}")),
                sandbox.cleanup(),
            );
        }
    };
    *released = false;
    let result = exchange(&mut child, released);
    let cleanup = sandbox.cleanup();
    finish(result, cleanup)
}

fn exchange(
    child: &mut runner::Child,
    request: &Request<'_>,
    cancelled: impl Fn() -> bool,
    released: &mut bool,
) -> Result<String, String> {
    // A non-terminal child always has three separate pipes.
    let mut input = child.stdin.take().expect("LPAC stdin");
    let output = child.stdout.take().expect("LPAC stdout");
    let mut diagnostic = child.stderr.take().expect("LPAC stderr");
    let payload = request.payload.to_vec();
    let max_output = request.max_output;
    // Scope joins would wait before Drop can terminate the Job on panic. The
    // owner explicitly stops the Job first, so blocking pipe calls unwind.
    let writer = thread::spawn(move || input.write_all(&payload));
    let mut reader = Some(thread::spawn(move || {
        let mut bytes = Vec::new();
        output
            .take(max_output.saturating_add(1) as u64)
            .read_to_end(&mut bytes)?;
        Ok::<_, std::io::Error>(bytes)
    }));
    let stderr = thread::spawn(move || std::io::copy(&mut diagnostic, &mut std::io::sink()));
    let started = Instant::now();
    let mut received = None;
    let result = (|| loop {
        if cancelled() {
            return Err("external_agent_cancelled".into());
        }
        if reader.as_ref().is_some_and(|reader| reader.is_finished()) {
            let bytes = reader
                .take()
                .unwrap()
                .join()
                .map_err(|_| "oneshot_stdout_worker_panicked")?
                .map_err(|e| format!("oneshot_stdout: {e}"))?;
            if bytes.len() > max_output {
                return Err("oneshot_output_too_large".into());
            }
            received = Some(bytes);
        }
        if let Some(code) = child.poll()? {
            if code != 0 {
                return Err(format!("oneshot_nonzero_exit: {code}"));
            }
            if received.is_some() && writer.is_finished() {
                return Ok(());
            }
        }
        if started.elapsed() >= request.timeout {
            return Err("oneshot_timeout".into());
        }
        thread::sleep(Duration::from_millis(10));
    })();
    if let Err(error) = child.stop() {
        return finish(
            result.map(|()| String::new()),
            Err(format!("external_agent_cleanup_failed: {error}")),
        );
    }
    let input = writer.join();
    if let Some(reader) = reader {
        let _ = reader.join();
    }
    let error_stream = stderr.join();
    *released = true;
    result?;
    input
        .map_err(|_| "oneshot_stdin_worker_panicked")?
        .map_err(|e| format!("oneshot_stdin: {e}"))?;
    error_stream
        .map_err(|_| "oneshot_stderr_worker_panicked")?
        .map_err(|e| format!("oneshot_stderr: {e}"))?;
    let text = String::from_utf8(received.ok_or("oneshot_missing_output")?)
        .map_err(|_| "oneshot_invalid_utf8")?;
    if text.trim().is_empty() {
        return Err("oneshot_empty_delivery".into());
    }
    Ok(text)
}
