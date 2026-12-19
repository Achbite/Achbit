//! Own the child from spawn through tree termination, pipe joins and stderr collection.
use super::sources::{split_args, McpServerSetting};
use super::transport::McpTransport;
use super::McpRuntimeError;
use achbit_host_connection::process::{
    spawn_owned_host_process, terminate_owned_process_tree_checked, OwnedHostProcess,
};

use std::io::Read;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;

pub(super) const MAX_MCP_STDERR_BYTES: usize = 16 * 1024;

struct ChildStartupGuard {
    child: Option<OwnedHostProcess>,
}

impl ChildStartupGuard {
    fn new(child: OwnedHostProcess) -> Self {
        Self { child: Some(child) }
    }

    fn child_mut(&mut self) -> &mut Child {
        &mut self
            .child
            .as_mut()
            .expect("starting child is present")
            .child
    }

    fn commit(mut self) -> OwnedHostProcess {
        self.child.take().expect("starting child is present")
    }
}

impl Drop for ChildStartupGuard {
    fn drop(&mut self) {
        if let Some(child) = self.child.as_mut() {
            if let Err(error) = terminate_owned_process_tree_checked(child) {
                eprintln!("MCP startup cleanup failed: {error}");
            }
        }
    }
}

pub(super) struct OwnedMcpProcess {
    pub(super) owned: OwnedHostProcess,
    transport: Arc<McpTransport>,
    stdin_writer: Option<JoinHandle<()>>,
    stdout_reader: Option<JoinHandle<()>>,
    pub(super) stderr_reader: Option<JoinHandle<()>>,
    stderr_receipt: Arc<Mutex<Vec<u8>>>,
    pub(super) stopped: bool,
    pub(super) stop_error: Option<McpRuntimeError>,
}

impl std::fmt::Debug for OwnedMcpProcess {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("OwnedMcpProcess")
    }
}

impl OwnedMcpProcess {
    pub(super) fn spawn(
        server: &McpServerSetting,
        workspace: Option<&Path>,
        transport: Arc<McpTransport>,
    ) -> Result<Self, McpRuntimeError> {
        let args = split_args(&server.args)?;
        let mut command = Command::new(&server.command);
        command
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        if let Some(workspace) = workspace {
            command
                .arg("--workspace")
                .arg(workspace)
                .current_dir(workspace);
        }
        let child = spawn_owned_host_process(&mut command).map_err(|error| {
            McpRuntimeError::new(
                "mcp_server_spawn_failed",
                format!("Cannot start MCP server {}: {error}", server.id),
            )
        })?;
        let mut starting = ChildStartupGuard::new(child);
        let stdin = starting.child_mut().stdin.take().ok_or_else(|| {
            McpRuntimeError::new("mcp_server_pipe_failed", "Missing MCP server stdin pipe.")
        })?;
        let stdout = starting.child_mut().stdout.take().ok_or_else(|| {
            McpRuntimeError::new("mcp_server_pipe_failed", "Missing MCP server stdout pipe.")
        })?;

        let stdout_reader = transport.spawn_reader(&server.id, stdout);
        let stderr_receipt = Arc::new(Mutex::new(Vec::new()));
        let stderr_reader = starting.child_mut().stderr.take().map(|mut stderr| {
            let receipt = Arc::clone(&stderr_receipt);
            std::thread::spawn(move || {
                let mut buffer = [0_u8; 4096];
                loop {
                    let read = stderr.read(&mut buffer);
                    let mut tail = receipt.lock().expect("MCP stderr receipt lock");
                    match read {
                        Ok(0) => break,
                        Ok(read) => tail.extend_from_slice(&buffer[..read]),
                        Err(ref error) => {
                            tail.extend_from_slice(
                                format!("\nMCP stderr read failed: {error}").as_bytes(),
                            );
                        }
                    }
                    if tail.len() > MAX_MCP_STDERR_BYTES {
                        let remove = tail.len() - MAX_MCP_STDERR_BYTES;
                        tail.drain(..remove);
                    }
                    if read.is_err() {
                        break;
                    }
                }
            })
        });

        let stdin_writer = transport.spawn_writer(stdin);
        Ok(Self {
            owned: starting.commit(),
            transport,
            stdin_writer: Some(stdin_writer),
            stdout_reader: Some(stdout_reader),
            stderr_reader,
            stderr_receipt,
            stopped: false,
            stop_error: None,
        })
    }

    pub(super) fn stop_after_error(&mut self, mut error: McpRuntimeError) -> McpRuntimeError {
        if let Err(cleanup) = self.stop() {
            // Only confirmed physical cleanup may become the Kernel's cancelled outcome.
            if error.code == "mcp_tool_cancelled" {
                error.code = "mcp_tool_cancel_cleanup_failed";
            }
            error.message.push_str(&format!(
                "; cleanup failed: {}: {}",
                cleanup.code, cleanup.message
            ));
        }
        match self.owned.child.try_wait() {
            Ok(Some(status)) => error.message.push_str(&format!("; MCP process {status}")),
            Ok(None) => {}
            Err(wait_error) => error
                .message
                .push_str(&format!("; MCP process status failed: {wait_error}")),
        }
        match self.stderr_receipt.lock() {
            Ok(tail) if !tail.is_empty() => error.message.push_str(&format!(
                "; MCP stderr (last {MAX_MCP_STDERR_BYTES} bytes): {}",
                String::from_utf8_lossy(&tail).trim()
            )),
            Ok(_) => {}
            Err(lock_error) => error
                .message
                .push_str(&format!("; MCP stderr receipt failed: {lock_error}")),
        }
        error
    }

    pub(super) fn stop(&mut self) -> Result<(), McpRuntimeError> {
        if self.stopped {
            return self.stop_error.clone().map_or(Ok(()), Err);
        }
        self.transport.fail(McpRuntimeError::new(
            "mcp_server_stopped",
            "MCP server stopped.",
        ));
        if let Err(error) = terminate_owned_process_tree_checked(&mut self.owned) {
            let error = McpRuntimeError::new(
                "mcp_server_stop_failed",
                format!("Cannot clean up MCP server process tree: {error}"),
            );
            self.stop_error = Some(error.clone());
            return Err(error);
        }
        let mut first_error = None;
        for (stream, reader) in [
            ("stdin", self.stdin_writer.take()),
            ("stdout", self.stdout_reader.take()),
            ("stderr", self.stderr_reader.take()),
        ] {
            if reader.is_some_and(|reader| reader.join().is_err()) {
                first_error.get_or_insert_with(|| {
                    McpRuntimeError::new(
                        "mcp_server_reader_join_failed",
                        format!("Failed to clean up MCP server {stream} reader."),
                    )
                });
            }
        }
        self.stopped = true;
        self.stop_error = first_error.clone();
        first_error.map_or(Ok(()), Err)
    }
}

impl Drop for OwnedMcpProcess {
    fn drop(&mut self) {
        if let Err(error) = self.stop() {
            eprintln!(
                "MCP process cleanup failed: {}: {}",
                error.code, error.message
            );
        }
    }
}
