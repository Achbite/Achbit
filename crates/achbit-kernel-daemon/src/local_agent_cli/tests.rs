use super::*;

#[derive(Default)]
struct Pipe {
    data: Vec<u8>,
    writes: usize,
    reject_write: bool,
    reject_flush: bool,
}

impl Write for Pipe {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.writes += 1;
        if self.reject_write {
            return Err(std::io::Error::other("write failed"));
        }
        self.data.extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        if self.reject_flush {
            return Err(std::io::Error::other("flush failed"));
        }
        Ok(())
    }
}

#[test]
fn small_cli_request_uses_one_write_and_reports_flush_failure() {
    let request = json!({"name":"test", "arguments":{"path":"测试", "page":2}, "context":{}});
    let mut pipe = Pipe::default();
    write_request(&mut pipe, &request).unwrap();
    assert_eq!(pipe.data, serde_json::to_vec(&request).unwrap());
    assert_eq!(pipe.writes, 1);
    pipe.reject_flush = true;
    let error = write_request(&mut pipe, &request).unwrap_err();
    assert_eq!(error, "flush failed");
}

#[test]
fn cli_input_write_failure_is_not_retried() {
    let mut pipe = Pipe {
        reject_write: true,
        ..Pipe::default()
    };
    let error = write_request(&mut pipe, &json!({"name":"test"})).unwrap_err();
    assert_eq!(error, "write failed");
    assert_eq!(pipe.writes, 1);
}

#[cfg(unix)]
fn run_script(
    script: &str,
    arguments: Value,
    context: &KernelToolExecutionContext,
) -> Result<McpToolCallResult, McpRuntimeError> {
    let cli = CliClient {
        command: "sh".into(),
        args: vec!["-c".into(), script.into()],
        reader: None,
        entry: None,
    };
    let mut cleanup = None;
    let result = cli.call("test", arguments, None, context, &mut cleanup);
    assert!(cleanup.is_none(), "{cleanup:?}");
    result
}

#[cfg(unix)]
fn context() -> KernelToolExecutionContext {
    KernelToolExecutionContext {
        output_directory: None,
        workspace_root: None,
        workspace_id: None,
        private_resolved_targets: vec![],
        workspace_write_targets: None,
        file_access: Default::default(),
        cancellation: Default::default(),
        progress: Default::default(),
    }
}

#[cfg(unix)]
#[test]
fn cli_round_trips_large_input_while_draining_output() {
    let arguments = json!({"values": ["line\n".repeat(32_768), "tail"]});
    let result = run_script("exec cat", arguments.clone(), &context()).unwrap();
    assert_eq!(result.output["arguments"], arguments);
}

#[cfg(unix)]
#[test]
fn cli_preserves_failure_after_both_output_pipes_close() {
    let error = run_script(
        "cat >/dev/null; echo '{}'; echo 'late error' >&2; exec 1>&- 2>&-; sleep 0.05; exit 7",
        json!({}),
        &context(),
    )
    .unwrap_err();
    assert_eq!(error.code, "cli_process_failed");
    assert!(error.message.contains("exit status: 7"), "{error:?}");
    assert!(error.message.contains("late error"), "{error:?}");
}

#[cfg(unix)]
#[test]
fn cli_cancel_stops_a_non_reader_even_after_both_output_pipes_close() {
    let dir = tempfile::tempdir().unwrap();
    let mut context = context();
    context.workspace_root = Some(dir.path().to_str().unwrap().into());
    let marker = dir.path().join("ready");
    let cancellation = context.cancellation.clone();
    let task = std::thread::spawn(move || {
        run_script(
            "exec 1>&- 2>&-; : > ready; exec sleep 5",
            json!({"data":"x".repeat(1_048_576)}),
            &context,
        )
    });
    let deadline = Instant::now() + Duration::from_secs(3);
    while !marker.exists() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(5));
    }
    cancellation.cancel();
    let error = task.join().unwrap().unwrap_err();
    assert!(marker.exists());
    assert_eq!(error.code, "tool_cancelled");
}
