//! Route stdio messages to the right request. A write acknowledgement and a
//! server response may arrive in either order.
use super::frame::{decode_frame, encode_frame, read_frame};
use super::McpRuntimeError;
use serde_json::Value;
use std::collections::BTreeMap;
use std::io::{BufReader, BufWriter, Write};
use std::process::{ChildStdin, ChildStdout};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{mpsc, Arc, Condvar, Mutex};
use std::thread::JoinHandle;
use std::time::Instant;

struct McpWrite {
    bytes: Vec<u8>,
    waiter: Arc<McpWaiter>,
}

#[derive(Default)]
pub(super) struct McpWaiter {
    progress: Mutex<McpWaitProgress>,
    changed: Condvar,
}

#[derive(Default)]
struct McpWaitProgress {
    written: bool,
    response: Option<Value>,
    failure: Option<McpRuntimeError>,
    cancelled: bool,
}

impl McpWaiter {
    pub(super) fn written(&self, result: Result<(), McpRuntimeError>) {
        let mut progress = self.progress.lock().expect("MCP request wait");
        match result {
            Ok(()) => progress.written = true,
            Err(error) => {
                progress.failure.get_or_insert(error);
            }
        }
        self.changed.notify_all();
    }

    pub(super) fn deliver(&self, value: Value) {
        self.progress.lock().expect("MCP request wait").response = Some(value);
        self.changed.notify_all();
    }

    fn fail(&self, error: McpRuntimeError) {
        self.progress
            .lock()
            .expect("MCP request wait")
            .failure
            .get_or_insert(error);
        self.changed.notify_all();
    }

    pub(super) fn cancel(&self) {
        self.progress.lock().expect("MCP request wait").cancelled = true;
        self.changed.notify_all();
    }

    pub(super) fn wait(
        &self,
        response_required: bool,
        write_deadline: Instant,
        response_deadline: Option<Instant>,
        server_id: &str,
    ) -> Result<Option<Value>, McpRuntimeError> {
        let mut progress = self.progress.lock().expect("MCP request wait");
        loop {
            if progress.cancelled {
                return Err(McpRuntimeError::new(
                    "mcp_tool_cancelled",
                    format!("MCP Server {server_id} request was cancelled."),
                ));
            }
            // A complete response remains valid if EOF follows it immediately.
            if response_required && progress.response.is_some()
                || !response_required && progress.written
            {
                return Ok(progress.response.take());
            }
            if let Some(error) = progress.failure.take() {
                return Err(error);
            }
            let deadline = if progress.written {
                response_deadline
            } else {
                Some(write_deadline)
            };
            progress = if let Some(deadline) = deadline {
                let remaining = deadline.saturating_duration_since(Instant::now());
                if remaining.is_zero() {
                    return Err(McpRuntimeError::new(
                        "mcp_server_timeout",
                        format!("MCP server {server_id} request timed out."),
                    ));
                }
                self.changed
                    .wait_timeout(progress, remaining)
                    .expect("MCP request wait")
                    .0
            } else {
                self.changed.wait(progress).expect("MCP request wait")
            };
        }
    }
}

#[derive(Default)]
pub(super) struct McpTransportState {
    next_id: u64,
    next_waiter_id: u64,
    response_waiters: BTreeMap<u64, u64>,
    pub(super) pending: BTreeMap<u64, Arc<McpWaiter>>,
    writes: Option<mpsc::Sender<McpWrite>>,
    terminal: Option<McpRuntimeError>,
}

#[derive(Default)]
pub(super) struct McpTransport {
    pub(super) state: Mutex<McpTransportState>,

    pub(super) tools_revision: AtomicUsize,
    pub(super) list_changes: AtomicBool,
}

impl std::fmt::Debug for McpTransport {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("McpTransport")
    }
}

impl McpTransport {
    pub(super) fn spawn_reader(
        self: &Arc<Self>,
        server_id: &str,
        stdout: ChildStdout,
    ) -> JoinHandle<()> {
        let transport = Arc::clone(self);
        let server_id = server_id.to_owned();
        std::thread::spawn(move || {
            let mut reader = BufReader::new(stdout);
            loop {
                let message = match read_frame(&mut reader) {
                    Ok(None) => {
                        transport.fail(McpRuntimeError::new(
                            "mcp_server_ended",
                            format!("MCP server {server_id} exited."),
                        ));
                        break;
                    }
                    Ok(Some(frame)) => decode_frame(&server_id, frame),
                    Err(error) => Err(McpRuntimeError::new(
                        "mcp_server_read_failed",
                        format!("Cannot read from MCP server {server_id}: {error}"),
                    )),
                };
                let value = match message {
                    Ok(value) => value,
                    Err(error) => {
                        transport.fail(error);
                        break;
                    }
                };
                if let Some(method) = value
                    .get("method")
                    .and_then(Value::as_str)
                    .filter(|_| value.get("id").is_none())
                {
                    if method == "notifications/tools/list_changed"
                        && transport.list_changes.load(Ordering::Acquire)
                    {
                        transport.tools_revision.fetch_add(1, Ordering::AcqRel);
                    }
                    // Notifications never occupy a request response slot.
                    continue;
                }
                transport.deliver(value);
            }
        })
    }

    pub(super) fn spawn_writer(self: &Arc<Self>, stdin: ChildStdin) -> JoinHandle<()> {
        let (writes, pending_writes) = mpsc::channel::<McpWrite>();
        let writer_transport = Arc::clone(self);
        let stdin_writer = std::thread::spawn(move || {
            let mut stdin = BufWriter::new(stdin);
            for write in pending_writes {
                let result = stdin
                    .write_all(&write.bytes)
                    .and_then(|()| stdin.flush())
                    .map_err(|error| {
                        McpRuntimeError::new(
                            "mcp_server_write_failed",
                            format!("Cannot write to MCP server: {error}"),
                        )
                    });
                let failed = result.as_ref().err().cloned();
                write.waiter.written(result);
                if let Some(error) = failed {
                    writer_transport.fail(error);
                    break;
                }
            }
        });
        {
            let mut state = self.state.lock().expect("MCP transport");
            // A child may exit while the pipe workers are still being assembled.
            if state.terminal.is_none() {
                state.writes = Some(writes);
            }
        }

        stdin_writer
    }

    pub(super) fn enqueue(
        &self,
        method: &str,
        params: Value,
        waiter: Arc<McpWaiter>,
        response: bool,
    ) -> Result<u64, McpRuntimeError> {
        let mut state = self.state.lock().expect("MCP transport");
        if let Some(error) = &state.terminal {
            return Err(error.clone());
        }
        let id = state.next_id.checked_add(1).ok_or_else(|| {
            McpRuntimeError::new(
                "mcp_request_id_exhausted",
                "MCP request identity exhausted.",
            )
        })?;
        let waiter_id = state.next_waiter_id.checked_add(1).ok_or_else(|| {
            McpRuntimeError::new("mcp_request_id_exhausted", "MCP wait identity exhausted.")
        })?;

        let bytes = encode_frame(method, params, response.then_some(id))?;
        let writes = state.writes.as_ref().ok_or_else(|| {
            McpRuntimeError::new("mcp_server_stopped", "MCP server input closed.")
        })?;
        writes
            .send(McpWrite {
                bytes,
                waiter: Arc::clone(&waiter),
            })
            .map_err(|_| {
                McpRuntimeError::new("mcp_server_write_failed", "MCP stdin writer has stopped.")
            })?;
        if response {
            state.next_id = id;
            state.response_waiters.insert(id, waiter_id);
        }
        state.next_waiter_id = waiter_id;
        state.pending.insert(waiter_id, waiter);
        Ok(waiter_id)
    }

    fn deliver(&self, value: Value) {
        let Some(id) = value.get("id").and_then(Value::as_u64) else {
            return;
        };
        let waiter = {
            let state = self.state.lock().expect("MCP transport");
            state
                .response_waiters
                .get(&id)
                .and_then(|id| state.pending.get(id))
                .cloned()
        };
        if let Some(waiter) = waiter {
            waiter.deliver(value);
        }
    }

    pub(super) fn forget(&self, id: u64) {
        let mut state = self.state.lock().expect("MCP transport");
        state.pending.remove(&id);
        state
            .response_waiters
            .retain(|_, waiter_id| *waiter_id != id);
    }

    pub(super) fn fail(&self, error: McpRuntimeError) {
        let waiters = {
            let mut state = self.state.lock().expect("MCP transport");
            if state.terminal.is_some() {
                return;
            }
            state.terminal = Some(error.clone());
            state.writes.take();
            state.response_waiters.clear();
            std::mem::take(&mut state.pending)
        };
        for waiter in waiters.into_values() {
            waiter.fail(error.clone());
        }
    }
}
