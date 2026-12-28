//! Direct CLI execution, pinned to the prepared contribution and owned by one attempt.
mod documents;
mod github;
mod native;
#[cfg(test)]
mod tests;
use crate::local_agent_mcp::{McpRuntimeError, McpToolCallFailure, McpToolCallResult};
use achbit_host_connection::process::{
    spawn_owned_host_process, terminate_owned_process_tree_checked, OwnedHostProcess,
};
use achbit_kernel_runtime::executors::KernelToolExecutionContext;
pub(crate) use documents::{guide_path, has_document_guide, read_document_guide};
pub(crate) use native::{unavailable_code, NativeBinding, NativeExecutable};
use serde_json::{json, Value};
use std::{
    io::{BufWriter, Read, Write},
    process::{Command, Stdio},
    sync::mpsc,
    time::{Duration, Instant},
};

#[derive(Debug)]
pub(crate) struct StopFailure {
    pub first: std::io::Error,
    pub retry: Option<std::io::Error>,
}

impl std::fmt::Display for StopFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "cleanup failed: {}", self.first)?;
        if let Some(retry) = &self.retry {
            write!(f, "; cleanup retry failed: {retry}")?;
        }
        Ok(())
    }
}

#[derive(Clone, Debug)]
pub(crate) struct CliClient {
    pub command: String,
    pub args: Vec<String>,
    pub reader: Option<NativeBinding>,
    /// Local single-file bundle bytes are captured at preparation, before authorization waits.
    pub entry: Option<(String, Vec<u8>)>,
}
impl CliClient {
    pub(crate) fn call(
        &self,
        name: &str,
        arguments: Value,
        metadata: Option<Value>,
        context: &KernelToolExecutionContext,
        cleanup: &mut Option<StopFailure>,
    ) -> Result<McpToolCallResult, McpRuntimeError> {
        if let Some(binding) = self.reader.as_ref().filter(|binding| binding.github()) {
            return self.github_call(binding, name, arguments, context, cleanup);
        }
        self.run_process(name, arguments, metadata, context, cleanup)
    }

    fn run_process(
        &self,
        name: &str,
        arguments: Value,
        metadata: Option<Value>,
        context: &KernelToolExecutionContext,
        cleanup: &mut Option<StopFailure>,
    ) -> Result<McpToolCallResult, McpRuntimeError> {
        let fail = |code, message| McpRuntimeError::new(code, message);
        if context.cancellation.is_cancelled() {
            return Err(fail(
                "tool_cancelled",
                "CLI call cancelled before spawn".into(),
            ));
        }
        let mut metadata = metadata.unwrap_or_else(|| json!({}));
        if let Some(directory) = context
            .output_directory
            .as_ref()
            .filter(|_| self.reader.is_none())
        {
            std::fs::create_dir_all(directory)
                .map_err(|error| fail("cli_archive_failed", error.to_string()))?;
            metadata["achbit"]["outputDirectory"] = json!(directory);
        }
        let executable = std::path::Path::new(&self.command);
        let image = self
            .reader
            .as_ref()
            .map(|binding| binding.image(executable))
            .transpose()?;
        let mut command = match &image {
            Some(image) if self.reader.as_ref().is_some_and(NativeBinding::github) => {
                image.github_command()?
            }
            Some(image) => {
                let mut command = image.command();
                if let Some(binding) = &self.reader {
                    binding.configure_network(&mut command)?;
                }
                command
            }
            None => Command::new(&self.command),
        };
        if let Some((filename, bytes)) = &self.entry {
            let archive = context.output_directory.as_ref().ok_or_else(|| {
                fail(
                    "cli_archive_missing",
                    "CLI bundle requires an attempt archive".into(),
                )
            })?;
            std::fs::create_dir_all(archive)
                .map_err(|error| fail("cli_bundle_write_failed", error.to_string()))?;
            let path = archive.join(format!("plugin-{filename}"));
            std::fs::write(&path, bytes)
                .map_err(|error| fail("cli_bundle_write_failed", error.to_string()))?;
            command.arg(path);
        }
        command
            .args(&self.args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        if image.is_none() {
            if let Some(directory) = &context.workspace_root {
                command.current_dir(directory);
            }
        }
        let launch = self
            .reader
            .as_ref()
            .map(|reader| crate::managed_plugins::launch_guard().map_err(|e| reader.unavailable(e)))
            .transpose()?;
        if let Some(reader) = &self.reader {
            reader
                .authorize(executable)
                .map_err(|e| reader.unavailable(e))?;
            if context.cancellation.is_cancelled() {
                return Err(fail(
                    "tool_cancelled",
                    "Native plugin call cancelled before spawn".into(),
                ));
            }
        }
        let child = spawn_owned_host_process(&mut command)
            .map_err(|error| fail("cli_spawn_failed", format!("{}: {error}", self.command)))?;
        drop(launch);
        let mut owned = OwnedCli {
            process: child,
            cleanup_attempted: false,
            workers: None,
        };
        let (Some(stdin), Some(stdout), Some(stderr)) = (
            owned.process.child.stdin.take(),
            owned.process.child.stdout.take(),
            owned.process.child.stderr.take(),
        ) else {
            let error = fail("cli_pipe_failed", "CLI standard pipe is unavailable".into());
            *cleanup = owned.stop();
            return Err(error);
        };
        let (wake, activity) = mpsc::channel();
        let output = capture_output(stdout, 4 * 1024 * 1024, wake.clone());
        let errors = capture_output(stderr, 64 * 1024, wake.clone());
        // Writing also runs on a pipe worker so cancellation can stop a non-reading process.
        let request = json!({"name":name,"arguments":arguments,"context":metadata});
        let input = std::thread::spawn(move || write_request(stdin, &request));
        owned.workers = Some(CliWorkers {
            input,
            output,
            errors,
        });
        let start = Instant::now();
        // Keep the channel connected until cancellation, even if both pipes close early.
        let _cancel = context.cancellation.on_cancel(move || {
            let _ = wake.send(());
        });
        // The two isolated GitHub phases only plan and project. Network
        // and credential retrieval have their own deadlines in the Host.
        let timeout_seconds = if self.reader.as_ref().is_some_and(NativeBinding::github) {
            5
        } else {
            60
        };
        // EOF can precede exit or be held open by a descendant. Only try_wait
        // establishes exit. Keep polling even after both workers finish.
        const INITIAL_POLL: Duration = Duration::from_millis(2);
        let mut interval = INITIAL_POLL;
        let status = loop {
            if context.cancellation.is_cancelled() {
                break Err(fail("tool_cancelled", "CLI call cancelled".into()));
            }
            if start.elapsed() >= Duration::from_secs(timeout_seconds) {
                break Err(fail(
                    "cli_timeout",
                    format!("CLI call exceeded {timeout_seconds} seconds"),
                ));
            }
            match owned.process.child.try_wait() {
                Ok(Some(status)) => break Ok(status),
                Ok(None) => {
                    interval = if activity.recv_timeout(interval).is_ok() {
                        INITIAL_POLL
                    } else {
                        (interval * 2).min(Duration::from_millis(25))
                    };
                }
                Err(error) => break Err(fail("cli_wait_failed", error.to_string())),
            }
        };
        *cleanup = owned.stop();
        let stopped = cleanup
            .as_ref()
            .is_none_or(|failure| failure.retry.is_none());
        let workers = owned
            .workers
            .take()
            .expect("CLI workers belong to this attempt");
        let input = join_pipe(workers.input, "stdin", stopped);
        let output = join_pipe(workers.output, "stdout", stopped);
        let errors = join_pipe(workers.errors, "stderr", stopped);
        let status = status.and_then(|status| {
            if status.success() {
                return Ok(());
            }
            let detail = match &errors {
                Ok(bytes) => String::from_utf8_lossy(bytes).into_owned(),
                Err(error) => format!("stderr capture failed: {}", error.message),
            };
            Err(fail(
                "cli_process_failed",
                format!("{} exited {status}: {detail}", self.command),
            ))
        });
        status?;
        input?;
        let output = output?;
        // A valid stdout receipt is independent of a surviving stderr writer.
        if stopped {
            errors?;
        }
        let value: Value = serde_json::from_slice(&output).map_err(|error| {
            fail(
                "cli_output_invalid",
                format!("CLI must return one JSON result: {error}"),
            )
        })?;
        let failure = value
            .get("error")
            .filter(|error| !error.is_null())
            .map(|error| McpToolCallFailure {
                code: error["code"]
                    .as_str()
                    .unwrap_or("cli_tool_failed")
                    .to_string(),
                message: error["message"]
                    .as_str()
                    .map(str::to_owned)
                    .unwrap_or_else(|| error.to_string()),
            });
        Ok(McpToolCallResult {
            output: value,
            failure,
        })
    }
}

fn write_request(stdin: impl Write, request: &Value) -> Result<(), String> {
    let mut writer = BufWriter::new(stdin);
    let result = serde_json::to_writer(&mut writer, request)
        .map_err(|error| error.to_string())
        .and_then(|_| writer.flush().map_err(|error| error.to_string()));
    // A failed write must not be retried implicitly when the buffer drops.
    let _ = writer.into_parts();
    result
}

fn capture_output(
    reader: impl Read + Send + 'static,
    limit: usize,
    wake: mpsc::Sender<()>,
) -> std::thread::JoinHandle<Result<Vec<u8>, String>> {
    std::thread::spawn(move || {
        let result = bounded_output(reader, limit);
        let _ = wake.send(());
        result
    })
}

fn bounded_output(mut reader: impl Read, limit: usize) -> Result<Vec<u8>, String> {
    let mut result = Vec::new();
    let mut buffer = [0; 8192];
    let mut overflow = false;
    loop {
        let size = reader
            .read(&mut buffer)
            .map_err(|error| error.to_string())?;
        if size == 0 {
            break;
        }
        let keep = size.min(limit.saturating_sub(result.len()));
        result.extend_from_slice(&buffer[..keep]);
        overflow |= keep < size;
    }
    if overflow {
        Err(format!("CLI output exceeds {limit} bytes"))
    } else {
        Ok(result)
    }
}
// A surviving descendant may still own a pipe. Never wait on it without a
// confirmed stop, but keep diagnostics that were already captured.
fn join_pipe<T>(
    worker: std::thread::JoinHandle<Result<T, String>>,
    stream: &str,
    stopped: bool,
) -> Result<T, McpRuntimeError> {
    let code = if stream == "stdin" {
        "cli_input_failed"
    } else {
        "cli_output_failed"
    };
    if !stopped && !worker.is_finished() {
        return Err(McpRuntimeError::new(
            code,
            format!("CLI {stream} pipe still open"),
        ));
    }
    worker
        .join()
        .unwrap_or_else(|_| Err(format!("CLI {stream} worker failed")))
        .map_err(|message| McpRuntimeError::new(code, message))
}

struct CliWorkers {
    input: std::thread::JoinHandle<Result<(), String>>,
    output: std::thread::JoinHandle<Result<Vec<u8>, String>>,
    errors: std::thread::JoinHandle<Result<Vec<u8>, String>>,
}

struct OwnedCli {
    process: OwnedHostProcess,
    cleanup_attempted: bool,
    workers: Option<CliWorkers>,
}
impl OwnedCli {
    fn stop(&mut self) -> Option<StopFailure> {
        self.cleanup_attempted = true;
        terminate_owned_process_tree_checked(&mut self.process)
            .err()
            .map(|first| StopFailure {
                first,
                retry: terminate_owned_process_tree_checked(&mut self.process).err(),
            })
    }
}
impl Drop for OwnedCli {
    fn drop(&mut self) {
        if self.cleanup_attempted {
            return;
        }
        if let Some(failure) = self.stop() {
            eprintln!("CLI {failure}");
            if failure.retry.is_some() {
                return;
            }
        }
        if let Some(workers) = self.workers.take() {
            for result in [
                join_pipe(workers.input, "stdin", true),
                join_pipe(workers.output, "stdout", true).map(drop),
                join_pipe(workers.errors, "stderr", true).map(drop),
            ] {
                if let Err(error) = result {
                    eprintln!("CLI cleanup failed: {}", error.message);
                }
            }
        }
    }
}
