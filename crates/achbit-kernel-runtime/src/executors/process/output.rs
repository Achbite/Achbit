//! Preserve full byte streams while bounding the preview returned to the model.
use super::*;

pub(super) struct ShellOutputArchive {
    directory: PathBuf,
    retained: bool,
}

impl ShellOutputArchive {
    pub(super) fn create(context: &KernelToolExecutionContext) -> KernelResult<Self> {
        let directory = context.output_directory.clone().ok_or_else(|| {
            KernelError::Other("bash output archive directory is missing".to_string())
        })?;
        if let Some(parent) = directory.parent() {
            fs::create_dir_all(parent).map_err(output_archive_error)?;
        }
        fs::create_dir(&directory).map_err(output_archive_error)?;
        Ok(Self {
            directory,
            retained: false,
        })
    }

    pub(super) fn open(&self, stream: &str) -> KernelResult<fs::File> {
        fs::File::create(self.directory.join(format!("{stream}.log"))).map_err(output_archive_error)
    }

    pub(super) fn finish(
        mut self,
        output: &mut Value,
        stdout: &[u8],
        stderr: &[u8],
    ) -> KernelResult<()> {
        {
            let mut paths = serde_json::Map::new();
            for (stream, preview) in [("stdout", stdout), ("stderr", stderr)] {
                let path = self.directory.join(format!("{stream}.log"));
                match fs::metadata(&path) {
                    Ok(metadata) => {
                        let mut file = serde_json::json!({"path": path, "bytes": metadata.len()});
                        // Lossy display text cannot establish original byte counts or encoding.
                        if preview.contains(&0) || std::str::from_utf8(preview).is_err() {
                            file["textReadError"] = serde_json::json!(
                                "The archive contains non-text or invalid UTF-8 bytes."
                            );
                        }
                        paths.insert(stream.to_string(), file);
                    }
                    Err(error)
                        if error.kind() == std::io::ErrorKind::NotFound && stream == "stderr" => {}
                    Err(error) => return Err(output_archive_error(error)),
                }
            }
            if output["truncated"] == true {
                output["previewBytes"] =
                    serde_json::json!({"stdout": stdout.len(), "stderr": stderr.len()});
            }
            output["fullOutput"] = Value::Object(paths);
            self.retained = true;
        }
        Ok(())
    }
}

impl Drop for ShellOutputArchive {
    fn drop(&mut self) {
        if !self.retained {
            let _ = fs::remove_dir_all(&self.directory);
        }
    }
}

fn output_archive_error(error: std::io::Error) -> KernelError {
    KernelError::Other(format!("bash output archive: {error}"))
}

pub(in crate::executors) struct CapturedOutput {
    pub(in crate::executors) bytes: Vec<u8>,
    pub(in crate::executors) truncated: bool,
}

/// The capture thread is the only reader. A duplicate write handle can outlive
/// the process tree, so a blocking read waiting for EOF would also block quit.
#[cfg(windows)]
pub(super) struct WindowsPipe<R>(pub(super) R);

#[cfg(windows)]
impl<R: Read + std::os::windows::io::AsRawHandle> Read for WindowsPipe<R> {
    fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
        use std::ptr::null_mut;
        use windows_sys::Win32::System::Pipes::PeekNamedPipe;

        if buffer.is_empty() {
            return Ok(0);
        }
        let mut available = 0;
        // SAFETY: the pipe remains borrowed and only the byte count is requested.
        if unsafe {
            PeekNamedPipe(
                self.0.as_raw_handle(),
                null_mut(),
                0,
                null_mut(),
                &mut available,
                null_mut(),
            )
        } == 0
        {
            return Err(std::io::Error::last_os_error());
        }
        if available == 0 {
            return Err(std::io::ErrorKind::WouldBlock.into());
        }
        let count = buffer.len().min(available as usize);
        self.0.read(&mut buffer[..count])
    }
}

pub(super) fn spawn_output_reader(
    mut reader: impl Read + Send + 'static,
    mut archive: fs::File,
    max_bytes: usize,
    stop: Arc<AtomicBool>,
    progress: KernelProgressSink,
    stream: &'static str,
    _pty: bool,
) -> thread::JoinHandle<std::io::Result<CapturedOutput>> {
    thread::spawn(move || {
        let mut captured = Vec::new();
        let mut truncated = false;
        let mut offset = 0_u64;
        let mut chunk = [0_u8; 8 * 1024];
        loop {
            // WouldBlock can end capture only when cleanup happened before this read.
            let stopping = stop.load(AtomicOrdering::Acquire);
            let read = match reader.read(&mut chunk) {
                Ok(read) => read,
                Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    if stopping {
                        break;
                    }
                    thread::park_timeout(PROCESS_POLL_INTERVAL);
                    continue;
                }
                #[cfg(windows)]
                Err(error) if error.kind() == std::io::ErrorKind::BrokenPipe => break,
                #[cfg(unix)]
                Err(error) if _pty && error.raw_os_error() == Some(libc::EIO) => break,
                Err(error) => return Err(error),
            };
            if read == 0 {
                break;
            }
            archive.write_all(&chunk[..read])?;
            progress.emit(KernelToolProgress::Output {
                stream: stream.into(),
                offset,
                bytes: chunk[..read].to_vec(),
            });
            offset += read as u64;
            truncated |= append_tail(&mut captured, &chunk[..read], max_bytes);
        }
        Ok(CapturedOutput {
            bytes: captured,
            truncated,
        })
    })
}

fn append_tail(target: &mut Vec<u8>, bytes: &[u8], max_bytes: usize) -> bool {
    if bytes.len() >= max_bytes {
        let truncated = !target.is_empty() || bytes.len() > max_bytes;
        target.clear();
        target.extend_from_slice(&bytes[bytes.len() - max_bytes..]);
        return truncated;
    }
    let overflow = target
        .len()
        .saturating_add(bytes.len())
        .saturating_sub(max_bytes);
    if overflow > 0 {
        target.drain(..overflow);
    }
    target.extend_from_slice(bytes);
    overflow > 0
}

pub(in crate::executors) fn bound_combined_output(
    stdout: &mut CapturedOutput,
    stderr: &mut CapturedOutput,
    max_bytes: usize,
) {
    if stdout.bytes.len().saturating_add(stderr.bytes.len()) <= max_bytes {
        return;
    }
    let half = max_bytes / 2;
    let mut stdout_keep = stdout.bytes.len().min(half);
    let mut stderr_keep = stderr.bytes.len().min(half);
    let mut remaining = max_bytes.saturating_sub(stdout_keep + stderr_keep);
    let stdout_extra = stdout
        .bytes
        .len()
        .saturating_sub(stdout_keep)
        .min(remaining);
    stdout_keep += stdout_extra;
    remaining -= stdout_extra;
    stderr_keep += stderr
        .bytes
        .len()
        .saturating_sub(stderr_keep)
        .min(remaining);
    stdout.truncated |= retain_tail(&mut stdout.bytes, stdout_keep);
    stderr.truncated |= retain_tail(&mut stderr.bytes, stderr_keep);
}

fn retain_tail(bytes: &mut Vec<u8>, keep: usize) -> bool {
    if bytes.len() <= keep {
        return false;
    }
    let remove = bytes.len() - keep;
    bytes.drain(..remove);
    true
}

fn line_count(bytes: &[u8]) -> usize {
    bytes.iter().filter(|byte| **byte == b'\n').count()
        + usize::from(!bytes.is_empty() && bytes.last() != Some(&b'\n'))
}

pub(super) fn retain_tail_lines(bytes: &mut Vec<u8>, keep: usize) -> bool {
    let count = line_count(bytes);
    if count <= keep {
        return false;
    }
    if keep == 0 {
        bytes.clear();
        return true;
    }
    let start = bytes
        .iter()
        .enumerate()
        .filter(|(_, byte)| **byte == b'\n')
        .nth(count - keep - 1)
        .map(|(index, _)| index + 1)
        .expect("line boundary");
    bytes.drain(..start);
    true
}

fn trim_utf8_prefix(output: &mut CapturedOutput) {
    // Only a byte limit can split a code point. Keep malformed input visible
    // to the lossy preview and archive diagnostics on an intact stream.
    if !output.truncated {
        return;
    }
    let count = output
        .bytes
        .iter()
        .take_while(|byte| **byte & 0xc0 == 0x80)
        .count();
    output.bytes.drain(..count);
}

pub(super) fn bound_output_lines(stdout: &mut CapturedOutput, stderr: &mut CapturedOutput) {
    trim_utf8_prefix(stdout);
    trim_utf8_prefix(stderr);
    let stdout_lines = line_count(&stdout.bytes);
    let stderr_lines = line_count(&stderr.bytes);
    let stderr_keep = stderr_lines.min(BASH_OUTPUT_LIMIT_LINES / 2);
    let stdout_keep = stdout_lines.min(BASH_OUTPUT_LIMIT_LINES - stderr_keep);
    stdout.truncated |= retain_tail_lines(&mut stdout.bytes, stdout_keep);
    stderr.truncated |= retain_tail_lines(&mut stderr.bytes, BASH_OUTPUT_LIMIT_LINES - stdout_keep);
}

pub(super) fn join_output_reader(
    reader: thread::JoinHandle<std::io::Result<CapturedOutput>>,
    stream: &str,
) -> KernelResult<CapturedOutput> {
    reader
        .join()
        .map_err(|_| KernelError::Other(format!("bash {stream} reader panicked")))?
        .map_err(|error| KernelError::Other(format!("read bash {stream}: {error}")))
}

#[cfg(unix)]
pub(super) fn set_raw_fd_nonblocking(fd: std::os::fd::RawFd, stream: &str) -> KernelResult<()> {
    let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
    if flags < 0 {
        return Err(KernelError::Other(format!(
            "read bash {stream} pipe flags: {}",
            std::io::Error::last_os_error()
        )));
    }
    if unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) } < 0 {
        return Err(KernelError::Other(format!(
            "set bash {stream} pipe nonblocking: {}",
            std::io::Error::last_os_error()
        )));
    }
    Ok(())
}

fn shell_exit_message(tool_name: &str, exit_code: Option<i32>) -> String {
    match exit_code {
        Some(code) => format!("{tool_name} command exited with status {code}."),
        None => format!("{tool_name} command terminated without an exit status."),
    }
}

pub(super) fn complete_shell_output(
    invocation_id: String,
    tool_name: &str,
    timeout_seconds: Option<u64>,
    started: Instant,
    exit_code: Option<i32>,
    timed_out: bool,
    cancelled: bool,
    archive: ShellOutputArchive,
    mut stdout: CapturedOutput,
    mut stderr: CapturedOutput,
) -> KernelResult<KernelToolExecutionResult> {
    bound_combined_output(&mut stdout, &mut stderr, BASH_OUTPUT_LIMIT_BYTES);
    bound_output_lines(&mut stdout, &mut stderr);
    // A process the Kernel terminated has no program exit status on any platform
    // (Windows would otherwise report the termination code 1).
    let exit_code = exit_code.filter(|_| !timed_out && !cancelled);
    let duration_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
    let captured_bytes = stdout.bytes.len().saturating_add(stderr.bytes.len());
    let truncated = stdout.truncated || stderr.truncated;
    let success = !timed_out && !cancelled && exit_code == Some(0);

    let mut output = serde_json::json!({
        "stdout": String::from_utf8_lossy(&stdout.bytes),
        "stderr": String::from_utf8_lossy(&stderr.bytes),
        "exitCode": exit_code, "success": success, "timedOut": timed_out,
        "truncated": truncated, "capturedBytes": captured_bytes, "durationMs": duration_ms,
    });
    archive.finish(&mut output, &stdout.bytes, &stderr.bytes)?;
    if cancelled {
        Ok(known_failure(
            invocation_id,
            output,
            "tool_execution_cancelled",
            format!("{tool_name} was cancelled"),
        ))
    } else if success {
        Ok(ok(invocation_id, output))
    } else if timed_out {
        Ok(known_failure(
            invocation_id,
            output,
            match tool_name {
                "powershell" => "powershell_timed_out",
                "bash" => "bash_timed_out",
                _ => "process_timed_out",
            },
            format!(
                "{tool_name} command exceeded its {}-second timeout.",
                timeout_seconds.expect("timed out with a deadline")
            ),
        ))
    } else {
        Ok(known_failure(
            invocation_id,
            output,
            match tool_name {
                "powershell" => "powershell_exit_nonzero",
                "bash" => "bash_exit_nonzero",
                _ => "process_exit_nonzero",
            },
            shell_exit_message(tool_name, exit_code),
        ))
    }
}

#[test]
fn invalid_leading_bytes_survive_untruncated_shell_output() {
    let dir = tempfile::tempdir().unwrap();
    let archive = ShellOutputArchive {
        directory: dir.path().to_owned(),
        retained: false,
    };
    let capture = |stream, bytes: &[u8]| {
        archive.open(stream).unwrap().write_all(bytes).unwrap();
        CapturedOutput {
            bytes: bytes.to_vec(),
            truncated: false,
        }
    };
    let raw = [0x80, 0x81];
    let stdout = capture("stdout", &raw);
    let stderr = capture("stderr", b"ok");
    let result = complete_shell_output(
        "attempt".into(),
        "bash",
        None,
        Instant::now(),
        Some(0),
        false,
        false,
        archive,
        stdout,
        stderr,
    )
    .unwrap()
    .output;
    assert_eq!(result["stdout"], String::from_utf8_lossy(&raw).as_ref());
    assert_eq!(result["stderr"], "ok");
    assert_eq!(result["capturedBytes"], 4);
    assert_eq!(result["truncated"], false);
    assert_eq!(result["fullOutput"]["stdout"]["bytes"], 2);
    assert!(result["fullOutput"]["stdout"]["textReadError"].is_string());
    assert!(result["fullOutput"]["stderr"]
        .get("textReadError")
        .is_none());
    assert_eq!(fs::read(dir.path().join("stdout.log")).unwrap(), raw);
}
