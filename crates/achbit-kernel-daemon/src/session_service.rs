use crate::session_events::{SessionEvents, SessionNotification};
use achbit_host_connection::process::{
    spawn_owned_host_process, terminate_owned_process_tree_checked, OwnedHostProcess,
};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const PROTOCOL_VERSION: &str = "achbit.local-agent";
pub(crate) const MAX_FRAME_BYTES: usize = 1024 * 1024;
const MAX_STDERR_RECEIPT_BYTES: usize = 16 * 1024;
const STARTUP_TIMEOUT: Duration = Duration::from_secs(5);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(15 * 60);
// Kernel cancellation can spend 30 seconds completing physical cleanup before
// Session can settle the run and acknowledge shutdown.
const SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(45);

#[derive(Debug, Clone)]
pub(crate) struct SessionServiceError {
    pub(crate) code: String,
    pub(crate) message: String,
    pub(crate) details: Option<Value>,
}

impl SessionServiceError {
    pub(crate) fn new(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
            details: None,
        }
    }
}

#[derive(Clone)]
pub(crate) struct SessionServiceProcess {
    process: Arc<Mutex<OwnedSessionService>>,
    // Event and observation registration must not wait for child teardown.
    responses: Arc<Mutex<PendingResponses>>,
    next_request: Arc<AtomicU64>,
}

impl std::fmt::Debug for SessionServiceProcess {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("SessionServiceProcess")
    }
}

// The Session service authenticates to its dedicated local-agent routes.
fn session_environment(command: &mut Command, api_base: &str, service_token: &str, log_dir: &Path) {
    command
        .env_remove(achbit_kernel_abi::HOST_SHELL_TOKEN_ENV)
        .env_remove(achbit_kernel_abi::HOST_UI_TOKEN_ENV)
        .env("ACHBIT_LOG_DIR", log_dir)
        .env("ACHBIT_LOCAL_AGENT_API_BASE", api_base)
        .env("ACHBIT_LOCAL_AGENT_TOKEN", service_token);
}

pub(crate) async fn request_service(
    service: SessionServiceProcess,
    operation: &'static str,
    data: Value,
) -> Result<Value, SessionServiceError> {
    // Reserve child-start waits separately: their completion may need ordinary reads.
    static CHILD_START_SLOTS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(64);
    static READ_SLOTS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(64);
    let slots = match operation {
        "snapshot" if data["waitForChildStart"] == true => Some(&CHILD_START_SLOTS),
        "read" | "snapshot" | "resourceSnapshot" | "contextComposition" | "statuses" => {
            Some(&READ_SLOTS)
        }
        _ => None,
    };
    let slot = match slots {
        Some(slots) => Some(slots.acquire().await.expect("static semaphore")),
        None => None,
    };
    // Disconnects cancel queueing, but an admitted RPC must consume its reply or
    // enforce its deadline even when the original HTTP handler is gone.
    tokio::spawn(async move {
        let _slot = slot;
        service.request_async(operation, data).await
    })
    .await
    .map_err(session_join_error)?
}

impl SessionServiceProcess {
    pub(crate) fn spawn(
        api_base: &str,
        service_token: &str,
        log_dir: &Path,
    ) -> Result<Self, SessionServiceError> {
        let bridge = resolve_bridge()?;
        let node = resolve_node()?;
        let mut command = Command::new(node);
        session_environment(&mut command, api_base, service_token, log_dir);
        command
            .arg(bridge)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let child = spawn_owned_host_process(&mut command).map_err(|error| {
            SessionServiceError::new(
                "session_service_spawn_failed",
                format!("Failed to start Node session service: {error}"),
            )
        })?;
        Self::from_process(child)
    }

    fn from_process(child: OwnedHostProcess) -> Result<Self, SessionServiceError> {
        let mut starting = ChildStartupGuard::new(child);
        let mut stdin = starting.child_mut().stdin.take().ok_or_else(|| {
            SessionServiceError::new(
                "session_service_pipe_failed",
                "Node session service lacks a stdin pipe.",
            )
        })?;
        let stdout = starting.child_mut().stdout.take().ok_or_else(|| {
            SessionServiceError::new(
                "session_service_pipe_failed",
                "Node session service lacks a stdout pipe.",
            )
        })?;
        let stderr_receipt = Arc::new(Mutex::new(Vec::new()));
        let stderr_reader = starting.child_mut().stderr.take().map(|mut stderr| {
            let receipt = Arc::clone(&stderr_receipt);
            std::thread::spawn(move || {
                let mut buffer = [0_u8; 8192];
                while let Ok(read) = stderr.read(&mut buffer) {
                    if read == 0 {
                        break;
                    }
                    append_stderr_receipt(&receipt, &buffer[..read]);
                }
            })
        });
        let responses = Arc::new(Mutex::new(PendingResponses::default()));
        let reader_responses = Arc::clone(&responses);
        let stdout_reader = std::thread::spawn(move || {
            let mut stdout = BufReader::new(stdout);
            loop {
                let encoded = read_response(&mut stdout);
                if encoded.as_ref().is_ok_and(|value| {
                    value.get("type").and_then(Value::as_str) == Some("session.notification")
                }) {
                    let notification = decode_notification(encoded.expect("decoded notification"));
                    let Ok(mut pending) = reader_responses.lock() else {
                        break;
                    };
                    if pending.terminal_error.is_some() {
                        break;
                    }
                    match notification {
                        Ok(notification) => pending.events.publish(notification),
                        Err(error) => {
                            pending.fail(error);
                            break;
                        }
                    }
                    continue;
                }
                #[cfg(feature = "debug-control")]
                if encoded.as_ref().is_ok_and(|value| {
                    value.get("type").and_then(Value::as_str) == Some("debug.observation")
                }) {
                    if let Ok(mut pending) = reader_responses.lock() {
                        pending.deliver_debug_observation(encoded.expect("decoded observation"));
                    }
                    continue;
                }
                let response = encoded.and_then(decode_response);
                let Ok(mut pending) = reader_responses.lock() else {
                    break;
                };
                if pending.terminal_error.is_some() {
                    break;
                }
                match response {
                    Ok((request_id, result)) => match pending.requests.remove(&request_id) {
                        Some(sender) => {
                            sender.send(SessionReply::Response(result));
                        }
                        None => {
                            pending.fail(SessionServiceError::new(
                                "session_service_response_identity_mismatch",
                                "No pending request for session service reply.",
                            ));
                            break;
                        }
                    },
                    Err(error) => {
                        pending.fail(error);
                        break;
                    }
                }
            }
        });
        let (writer, writes) = mpsc::channel::<Vec<u8>>();
        let writer_responses = Arc::clone(&responses);
        let stdin_writer = std::thread::spawn(move || {
            while let Ok(encoded) = writes.recv() {
                let Ok(pending) = writer_responses.lock() else {
                    break;
                };
                if pending.terminal_error.is_some() {
                    break;
                }
                drop(pending);
                if let Err(error) = stdin.write_all(&encoded).and_then(|_| stdin.flush()) {
                    if let Ok(mut pending) = writer_responses.lock() {
                        pending.fail(SessionServiceError::new(
                            "session_service_request_write_failed",
                            format!("Cannot write session service request: {error}"),
                        ));
                    }
                    break;
                }
            }
        });
        let service = Self {
            responses: Arc::clone(&responses),
            process: Arc::new(Mutex::new(OwnedSessionService {
                owned: starting.commit(),
                writer: Some(writer),
                stdin_writer: Some(stdin_writer),
                responses,
                stdout_reader: Some(stdout_reader),
                stderr_receipt,
                stderr_reader,
                stopped: false,
                closing: false,
            })),
            next_request: Arc::new(AtomicU64::new(1)),
        };
        let ready = service.request_with_timeout("health", json!({}), STARTUP_TIMEOUT)?;
        if ready.get("state").and_then(Value::as_str) != Some("ready") {
            return Err(service
                .process
                .lock()
                .map_err(|_| transport_lock_error())?
                .fail_and_stop(SessionServiceError::new(
                    "session_service_not_ready",
                    "Session service startup handshake did not return ready.",
                )));
        }
        Ok(service)
    }

    pub(crate) fn request(
        &self,
        operation: &str,
        data: Value,
    ) -> Result<Value, SessionServiceError> {
        self.request_with_timeout(operation, data, REQUEST_TIMEOUT)
    }

    pub(crate) async fn activity(
        &self,
        include_execution: bool,
    ) -> Result<Value, SessionServiceError> {
        let data = if include_execution {
            json!({"includeExecution":true})
        } else {
            json!({})
        };
        request_service(self.clone(), "activity", data).await
    }

    /// Live-only subscription. Register before the client reads its current Session baseline.
    pub(crate) fn subscribe_events(
        &self,
    ) -> Result<tokio::sync::broadcast::Receiver<SessionNotification>, SessionServiceError> {
        let pending = self.responses.lock().map_err(|_| transport_lock_error())?;
        if let Some(error) = pending.terminal_error.as_ref() {
            return Err(error.clone());
        }
        Ok(pending.events.subscribe())
    }

    /// Register before submitting a task. The stdout reader delivers events without polling.
    #[cfg(feature = "debug-control")]
    pub(crate) async fn debug_subscribe(
        &self,
        session_id: &str,
        run_id: Option<&str>,
        input_budget_tokens: Option<u64>,
    ) -> Result<PendingDebugSubscription, SessionServiceError> {
        let id = format!(
            "observation:{}",
            self.next_request.fetch_add(1, Ordering::Relaxed)
        );
        let (sender, receiver) = debug_observation_channel(MAX_DEBUG_OBSERVATION_QUEUE_BYTES);
        let responses = &self.responses;
        responses.lock().map_err(|_| transport_lock_error())?.debug_observers.insert(id.clone(), DebugObserver {
            sender: Some(sender), status: json!({"subscriptionId":id,"status":"active","coverage":"complete","lastDeliveredSequence":0}),
        });
        let mut data = json!({"subscriptionId":id,"sessionId":session_id});
        if let Some(run_id) = run_id {
            data["runId"] = json!(run_id);
        }
        if let Some(budget) = input_budget_tokens {
            data["inputBudgetTokens"] = json!(budget);
        }
        // The subscription can outlive a cancelled HTTP request. Finish registering
        // before closing it, even if the caller left before the acknowledgement.
        let service = self.clone();
        tokio::spawn(async move {
            if let Err(error) = service.clone().request_async("debug.subscribe", data).await {
                service
                    .responses
                    .lock()
                    .map_err(|_| transport_lock_error())?
                    .debug_observers
                    .remove(&id);
                return Err(error);
            }
            Ok(PendingDebugSubscription {
                service,
                observation: Some((id, receiver)),
            })
        })
        .await
        .map_err(session_join_error)?
    }

    #[cfg(feature = "debug-control")]
    pub(crate) async fn debug_unsubscribe(&self, id: &str) -> Result<Value, SessionServiceError> {
        tokio::spawn(self.clone().close_debug_observer(id.to_owned(), true))
            .await
            .map_err(session_join_error)?
    }

    #[cfg(feature = "debug-control")]
    async fn close_debug_observer(
        self,
        id: String,
        published: bool,
    ) -> Result<Value, SessionServiceError> {
        let reply = self
            .clone()
            .request_async("debug.unsubscribe", json!({"subscriptionId":id}))
            .await;
        let responses = &self.responses;
        let mut pending = responses.lock().map_err(|_| transport_lock_error())?;
        if !published {
            pending.debug_observers.remove(&id);
        } else if reply.is_ok() {
            if let Some(observer) = pending.debug_observers.get_mut(&id) {
                observer.sender = None;
                if observer.status["status"] != "failed" {
                    observer.status["status"] = json!("closed");
                }
            }
        }
        reply
    }

    #[cfg(feature = "debug-control")]
    pub(crate) async fn debug_observation_status(
        &self,
        id: &str,
    ) -> Result<Value, SessionServiceError> {
        let responses = &self.responses;
        let transport = responses
            .lock()
            .map_err(|_| transport_lock_error())?
            .debug_observers
            .get(id)
            .map(|o| o.status.clone());
        if transport
            .as_ref()
            .is_some_and(|value| value["status"] == "failed")
        {
            return Ok(transport.expect("present"));
        }
        let mut status = request_service(
            self.clone(),
            "debug.observationStatus",
            json!({"subscriptionId":id}),
        )
        .await?;
        if let Some(transport) = transport {
            status["transport"] = transport;
        }
        Ok(status)
    }

    fn begin_request(
        &self,
        operation: &str,
        data: Value,
        sender: ReplySender,
    ) -> Result<(), SessionServiceError> {
        let id = format!("host:{}", self.next_request.fetch_add(1, Ordering::Relaxed));
        self.process
            .lock()
            .map_err(|_| transport_lock_error())?
            .begin_request(&id, operation, data, sender)
    }

    fn request_with_timeout(
        &self,
        operation: &str,
        data: Value,
        timeout: Duration,
    ) -> Result<Value, SessionServiceError> {
        let deadline = Instant::now() + timeout;
        let (sender, receiver) = mpsc::channel();
        self.begin_request(operation, data, ReplySender::Blocking(sender))?;
        self.receive_response(receiver, deadline.saturating_duration_since(Instant::now()))
    }

    fn receive_response(
        &self,
        receiver: mpsc::Receiver<SessionReply>,
        timeout: Duration,
    ) -> Result<Value, SessionServiceError> {
        match receiver.recv_timeout(timeout) {
            Ok(SessionReply::Response(result)) => result,
            Ok(SessionReply::TransportFailure(error)) => self.stop_failed_transport(error),
            Err(error) => self.stop_failed_transport(response_error(error)),
        }
    }

    // The Session may need a blocking Host worker to answer this very request.
    // Only process access and cleanup belong on blocking workers, never the wait.
    async fn request_async(
        self,
        operation: &'static str,
        data: Value,
    ) -> Result<Value, SessionServiceError> {
        let deadline = tokio::time::Instant::now() + REQUEST_TIMEOUT;
        let (sender, receiver) = tokio::sync::oneshot::channel();
        let service = self.clone();
        tokio::task::spawn_blocking(move || {
            service.begin_request(operation, data, ReplySender::Async(sender))
        })
        .await
        .map_err(session_join_error)??;
        let failure = match tokio::time::timeout_at(deadline, receiver).await {
            Ok(Ok(SessionReply::Response(result))) => return result,
            Ok(Ok(SessionReply::TransportFailure(error))) => error,
            Ok(Err(_)) => response_error(mpsc::RecvTimeoutError::Disconnected),
            Err(_) => response_error(mpsc::RecvTimeoutError::Timeout),
        };
        tokio::task::spawn_blocking(move || self.stop_failed_transport(failure))
            .await
            .map_err(session_join_error)?
    }

    fn stop_failed_transport(
        &self,
        error: SessionServiceError,
    ) -> Result<Value, SessionServiceError> {
        Err(self
            .process
            .lock()
            .map_err(|_| transport_lock_error())?
            .fail_and_stop(error))
    }

    pub(crate) fn check_ready(&self) -> Result<(), SessionServiceError> {
        let mut process = self.process.lock().map_err(|_| transport_lock_error())?;
        process.ensure_running()
    }

    pub(crate) fn shutdown(&self) -> Result<(), SessionServiceError> {
        self.shutdown_for_update(false)
    }

    pub(crate) fn shutdown_for_update(
        &self,
        cancel_active_runs: bool,
    ) -> Result<(), SessionServiceError> {
        let deadline = Instant::now() + SHUTDOWN_TIMEOUT;
        let receiver = {
            let mut process = self.process.lock().map_err(|_| transport_lock_error())?;
            if process.stopped {
                return Ok(());
            }
            let (sender, receiver) = mpsc::channel();
            process.begin_request(
                "host:shutdown",
                "shutdown",
                json!({"cancelActiveRuns":cancel_active_runs}),
                ReplySender::Blocking(sender),
            )?;
            process.closing = true;
            receiver
        };
        let result =
            self.receive_response(receiver, deadline.saturating_duration_since(Instant::now()));
        let mut process = self.process.lock().map_err(|_| transport_lock_error())?;
        match (result, process.finish_shutdown()) {
            (result, Ok(())) => result.map(|_| ()),
            (Ok(_), Err(cleanup)) => Err(cleanup),
            (Err(mut original), Err(cleanup)) => {
                original
                    .message
                    .push_str(&format!(" Cleanup failed: {}", cleanup.message));
                Err(original)
            }
        }
    }
}

fn transport_lock_error() -> SessionServiceError {
    SessionServiceError::new(
        "session_service_lock_failed",
        "Session service transport lock poisoned.",
    )
}

fn session_join_error(error: tokio::task::JoinError) -> SessionServiceError {
    SessionServiceError::new(
        "session_service_join_failed",
        format!("Session service request task failed: {error}"),
    )
}

fn response_error(error: mpsc::RecvTimeoutError) -> SessionServiceError {
    match error {
        mpsc::RecvTimeoutError::Timeout => SessionServiceError::new(
            "session_service_response_timeout",
            "Session service did not respond within the local transport deadline.",
        ),
        mpsc::RecvTimeoutError::Disconnected => SessionServiceError::new(
            "session_service_response_reader_failed",
            "Session service reply reader thread ended unexpectedly.",
        ),
    }
}

enum ReplySender {
    Blocking(mpsc::Sender<SessionReply>),
    Async(tokio::sync::oneshot::Sender<SessionReply>),
}

impl ReplySender {
    fn send(self, reply: SessionReply) {
        match self {
            Self::Blocking(sender) => {
                let _ = sender.send(reply);
            }
            Self::Async(sender) => {
                let _ = sender.send(reply);
            }
        }
    }
}

enum SessionReply {
    Response(Result<Value, SessionServiceError>),
    TransportFailure(SessionServiceError),
}

#[derive(Default)]
struct PendingResponses {
    requests: HashMap<String, ReplySender>,
    terminal_error: Option<SessionServiceError>,
    events: SessionEvents,
    #[cfg(feature = "debug-control")]
    debug_observers: HashMap<String, DebugObserver>,
}

// Match the Debug observer's existing capture/delivery byte budget. A frame
// count would reject legitimate small-fragment bursts before this budget is used.
#[cfg(feature = "debug-control")]
const MAX_DEBUG_OBSERVATION_QUEUE_BYTES: usize = 4 * 1024 * 1024;

#[cfg(feature = "debug-control")]
struct QueuedDebugObservation {
    value: Value,
    _capacity: tokio::sync::OwnedSemaphorePermit,
}

#[cfg(feature = "debug-control")]
struct DebugObservationSender {
    sender: tokio::sync::mpsc::UnboundedSender<QueuedDebugObservation>,
    capacity: Arc<tokio::sync::Semaphore>,
}

#[cfg(feature = "debug-control")]
pub(crate) struct DebugObservationReceiver {
    receiver: tokio::sync::mpsc::UnboundedReceiver<QueuedDebugObservation>,
}

#[cfg(feature = "debug-control")]
fn debug_observation_channel(bytes: usize) -> (DebugObservationSender, DebugObservationReceiver) {
    let (sender, receiver) = tokio::sync::mpsc::unbounded_channel();
    (
        DebugObservationSender {
            sender,
            capacity: Arc::new(tokio::sync::Semaphore::new(bytes)),
        },
        DebugObservationReceiver { receiver },
    )
}

#[cfg(feature = "debug-control")]
impl DebugObservationSender {
    fn try_send(&self, value: Value) -> Result<(), tokio::sync::mpsc::error::TrySendError<Value>> {
        use tokio::sync::mpsc::error::TrySendError;
        if self.sender.is_closed() {
            return Err(TrySendError::Closed(value));
        }
        let Ok(bytes) = u32::try_from(value.to_string().len()) else {
            return Err(TrySendError::Full(value));
        };
        let Ok(capacity) = Arc::clone(&self.capacity).try_acquire_many_owned(bytes) else {
            return Err(TrySendError::Full(value));
        };
        // This enqueue never waits on the HTTP consumer or the shared Session reader.
        self.sender
            .send(QueuedDebugObservation {
                value,
                _capacity: capacity,
            })
            .map_err(|error| TrySendError::Closed(error.0.value))
    }
}

#[cfg(feature = "debug-control")]
impl DebugObservationReceiver {
    pub(crate) async fn recv(&mut self) -> Option<Value> {
        // Moving the Value drops its byte permit when the consumer takes the frame.
        self.receiver.recv().await.map(|queued| queued.value)
    }

    #[cfg(test)]
    fn blocking_recv(&mut self) -> Option<Value> {
        self.receiver.blocking_recv().map(|queued| queued.value)
    }
}

// Until the control registry owns the receiver, cancellation must release
// both the IPC observer and its Session-side capture.
#[cfg(feature = "debug-control")]
pub(crate) struct PendingDebugSubscription {
    service: SessionServiceProcess,
    observation: Option<(String, DebugObservationReceiver)>,
}

#[cfg(feature = "debug-control")]
impl PendingDebugSubscription {
    pub(crate) fn publish(mut self) -> (String, DebugObservationReceiver) {
        self.observation.take().expect("pending subscription")
    }
}

#[cfg(feature = "debug-control")]
impl Drop for PendingDebugSubscription {
    fn drop(&mut self) {
        if let Some((id, receiver)) = self.observation.take() {
            let service = self.service.clone();
            tokio::spawn(async move {
                if let Err(error) = service.close_debug_observer(id, false).await {
                    eprintln!("debug_subscription_cleanup_failed: {error:?}");
                }
                drop(receiver);
            });
        }
    }
}

#[cfg(feature = "debug-control")]
struct DebugObserver {
    sender: Option<DebugObservationSender>,
    status: Value,
}

impl PendingResponses {
    #[cfg(feature = "debug-control")]
    fn deliver_debug_observation(&mut self, value: Value) {
        let Some(id) = value.get("subscriptionId").and_then(Value::as_str) else {
            return;
        };
        let Some(observer) = self.debug_observers.get_mut(id) else {
            return;
        };
        let Some(sender) = observer.sender.as_ref() else {
            return;
        };
        let sequence = value.get("sequence").and_then(Value::as_u64);
        if value["protocolVersion"] != PROTOCOL_VERSION || sequence.is_none() {
            observer.status["status"] = json!("failed");
            observer.status["coverage"] = json!("partial");
            observer.status["error"] = json!({"code":"observation_frame_invalid","message":"Observation frame identity is invalid."});
            observer.sender = None;
            return;
        }
        let terminal = matches!(
            value.get("status").and_then(Value::as_str),
            Some("settled" | "failed")
        );
        let terminal_status = value["status"].clone();
        let terminal_error = value["error"].clone();
        match sender.try_send(value) {
            Ok(()) => {
                observer.status["lastDeliveredSequence"] = json!(sequence);
                if terminal {
                    observer.status["status"] = terminal_status;
                    observer.sender = None;
                    if !terminal_error.is_null() {
                        observer.status["error"] = terminal_error;
                        observer.status["coverage"] = json!("partial");
                    }
                }
            }
            Err(error) => {
                observer.status["status"] = json!("failed");
                observer.status["coverage"] = json!("partial");
                let (code, message) = match error {
                    tokio::sync::mpsc::error::TrySendError::Full(_) => (
                        "observation_receiver_backpressure",
                        "Observation delivery queue exceeded its bounded byte capacity."
                            .to_string(),
                    ),
                    tokio::sync::mpsc::error::TrySendError::Closed(_) => (
                        "observation_receiver_unavailable",
                        "Observation receiver is closed.".to_string(),
                    ),
                };
                observer.status["error"] = json!({"code":code,"message":message,
                    "missingRange":{"fromObservationSequence":sequence,"through":"unknown"},"notificationDelivered":false});
                observer.sender = None;
            }
        }
    }
    fn fail(&mut self, error: SessionServiceError) -> SessionServiceError {
        if self.terminal_error.is_none() {
            self.events.publish(SessionNotification::Error {
                code: error.code.clone(),
                message: error.message.clone(),
            });
        }
        let error = self.terminal_error.get_or_insert(error).clone();
        #[cfg(feature = "debug-control")]
        for observer in self.debug_observers.values_mut() {
            if observer.sender.take().is_some() {
                observer.status["status"] = json!("failed");
                observer.status["coverage"] = json!("partial");
                observer.status["error"] = json!({"code":error.code,"message":error.message,"missingRange":{"through":"unknown"},"notificationDelivered":false});
            }
        }
        for (_, sender) in self.requests.drain() {
            sender.send(SessionReply::TransportFailure(error.clone()));
        }
        error
    }
}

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
            let _ = terminate_owned_process_tree_checked(child);
        }
    }
}

struct OwnedSessionService {
    owned: OwnedHostProcess,
    writer: Option<mpsc::Sender<Vec<u8>>>,
    stdin_writer: Option<std::thread::JoinHandle<()>>,
    responses: Arc<Mutex<PendingResponses>>,
    stdout_reader: Option<std::thread::JoinHandle<()>>,
    stderr_receipt: Arc<Mutex<Vec<u8>>>,
    stderr_reader: Option<std::thread::JoinHandle<()>>,
    stopped: bool,
    closing: bool,
}

impl OwnedSessionService {
    fn begin_request(
        &mut self,
        request_id: &str,
        operation: &str,
        data: Value,
        sender: ReplySender,
    ) -> Result<(), SessionServiceError> {
        self.ensure_running()?;
        let mut encoded = serde_json::to_vec(&json!({
            "protocolVersion": PROTOCOL_VERSION,
            "requestId": request_id,
            "operation": operation,
            "data": data,
        }))
        .map_err(|error| {
            SessionServiceError::new(
                "session_service_request_encode_failed",
                format!("Cannot encode session service request: {error}"),
            )
        })?;
        if encoded.len() > MAX_FRAME_BYTES {
            return Err(SessionServiceError::new(
                "session_service_request_too_large",
                "Session service request exceeds local transport limit.",
            ));
        }
        encoded.push(b'\n');
        {
            let mut responses = self.responses.lock().map_err(|_| transport_lock_error())?;
            if let Some(error) = responses.terminal_error.clone() {
                drop(responses);
                return Err(self.fail_and_stop(error));
            }
            responses.requests.insert(request_id.to_string(), sender);
        }
        if self
            .writer
            .as_ref()
            .is_none_or(|writer| writer.send(encoded).is_err())
        {
            return Err(self.fail_and_stop(SessionServiceError::new(
                "session_service_request_write_failed",
                "Session service input writer thread ended.",
            )));
        }
        Ok(())
    }

    fn ensure_running(&mut self) -> Result<(), SessionServiceError> {
        let terminal = self
            .responses
            .lock()
            .map_err(|_| transport_lock_error())?
            .terminal_error
            .clone();
        if self.stopped || self.closing {
            return Err(terminal.unwrap_or_else(|| {
                SessionServiceError::new("session_service_stopped", "Session service stopped.")
            }));
        }
        if let Some(error) = terminal {
            return Err(self.fail_and_stop(error));
        }
        match self.owned.child.try_wait() {
            Ok(None) => Ok(()),
            Ok(Some(_)) => Err(self.fail_and_stop(SessionServiceError::new(
                "session_service_unavailable",
                "Session service exited.",
            ))),
            Err(error) => Err(self.fail_and_stop(process_wait_error(error))),
        }
    }

    fn join_io(&mut self) -> Result<(), SessionServiceError> {
        let mut failed = Vec::new();
        if let Some(writer) = self.stdin_writer.take() {
            if writer.join().is_err() {
                failed.push("stdin writer");
            }
        }
        if let Some(reader) = self.stdout_reader.take() {
            if reader.join().is_err() {
                failed.push("stdout reader");
            }
        }
        if let Some(reader) = self.stderr_reader.take() {
            if reader.join().is_err() {
                failed.push("stderr reader");
            }
        }
        if failed.is_empty() {
            Ok(())
        } else {
            Err(SessionServiceError::new(
                "session_service_io_thread_failed",
                format!(
                    "Session service I/O thread ended unexpectedly: {}",
                    failed.join(", ")
                ),
            ))
        }
    }

    fn fail_and_stop(&mut self, error: SessionServiceError) -> SessionServiceError {
        let mut terminal = self
            .responses
            .lock()
            .map(|mut responses| responses.fail(error.clone()))
            .unwrap_or(error);
        if self.stopped {
            return terminal;
        }
        self.writer.take();
        self.closing = true;
        match terminate_owned_process_tree_checked(&mut self.owned) {
            Ok(()) => {
                self.stopped = true;
                if let Err(error) = self.join_io() {
                    terminal
                        .message
                        .push_str(&format!(" Cleanup failed: {}", error.message));
                }
            }
            Err(error) => terminal
                .message
                .push_str(&format!(" Session service process cleanup failed: {error}")),
        }
        terminal.message = message_with_stderr(&terminal.message, &self.stderr_receipt);
        if let Ok(mut responses) = self.responses.lock() {
            responses.terminal_error = Some(terminal.clone());
        }
        terminal
    }

    fn finish_shutdown(&mut self) -> Result<(), SessionServiceError> {
        if self.stopped {
            return Ok(());
        }
        self.writer.take();
        let deadline = Instant::now() + Duration::from_secs(3);
        while Instant::now() < deadline {
            if self
                .owned
                .child
                .try_wait()
                .map_err(process_wait_error)?
                .is_some()
            {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        terminate_owned_process_tree_checked(&mut self.owned).map_err(|error| {
            SessionServiceError::new(
                "session_service_kill_failed",
                format!("Cannot terminate the remaining session service process: {error}"),
            )
        })?;
        self.stopped = true;
        self.join_io()
    }
}

impl Drop for OwnedSessionService {
    fn drop(&mut self) {
        self.fail_and_stop(SessionServiceError::new(
            "session_service_stopped",
            "Session service stopped.",
        ));
    }
}

fn read_frame(reader: &mut impl BufRead) -> Result<Vec<u8>, SessionServiceError> {
    let mut encoded = Vec::new();
    // Bound even an unterminated line. The extra byte distinguishes a full
    // frame ending in LF from one exceeding the existing wire limit.
    let size = reader
        .take((MAX_FRAME_BYTES + 2) as u64)
        .read_until(b'\n', &mut encoded)
        .map_err(|error| {
            SessionServiceError::new(
                "session_service_response_read_failed",
                format!("Cannot read session service reply: {error}"),
            )
        })?;
    if size == 0 {
        return Err(SessionServiceError::new(
            "session_service_response_missing",
            "No reply from session service.",
        ));
    }
    if size > MAX_FRAME_BYTES + 1 {
        return Err(SessionServiceError::new(
            "session_service_response_invalid",
            "Session service reply exceeds local transport limit.",
        ));
    }
    if encoded.pop() != Some(b'\n') {
        return Err(SessionServiceError::new(
            "session_service_response_invalid",
            "Session service reply lacks a local line terminator.",
        ));
    }
    if encoded.last() == Some(&b'\r') {
        encoded.pop();
    }
    Ok(encoded)
}

fn read_response(reader: &mut impl BufRead) -> Result<Value, SessionServiceError> {
    let first = read_frame(reader)?;
    let first_value: Value = serde_json::from_slice(&first).map_err(|error| {
        SessionServiceError::new("session_service_response_invalid", error.to_string())
    })?;
    if first_value.get("type").and_then(Value::as_str) != Some("response.chunk") {
        return Ok(first_value);
    }
    let mut chunk = first_value;
    let mut response = Vec::new();
    let mut index = 0_u64;
    loop {
        let valid = chunk.as_object().is_some_and(|object| object.len() == 5)
            && chunk.get("protocolVersion").and_then(Value::as_str) == Some(PROTOCOL_VERSION)
            && chunk.get("type").and_then(Value::as_str) == Some("response.chunk")
            && chunk.get("index").and_then(Value::as_u64) == Some(index);
        let text = chunk.get("text").and_then(Value::as_str);
        let final_chunk = chunk.get("final").and_then(Value::as_bool);
        if !valid || text.is_none_or(str::is_empty) || final_chunk.is_none() {
            return Err(SessionServiceError::new(
                "session_service_response_invalid",
                "Invalid session service reply framing.",
            ));
        }
        response.extend_from_slice(text.expect("validated chunk text").as_bytes());
        if final_chunk == Some(true) {
            return decode_response_json(&response);
        }
        index += 1;
        chunk = serde_json::from_slice(&read_frame(reader)?).map_err(|error| {
            SessionServiceError::new("session_service_response_invalid", error.to_string())
        })?;
    }
}

fn append_stderr_receipt(receipt: &Arc<Mutex<Vec<u8>>>, chunk: &[u8]) {
    let Ok(mut buffer) = receipt.lock() else {
        return;
    };
    buffer.extend_from_slice(chunk);
    if buffer.len() > MAX_STDERR_RECEIPT_BYTES {
        let remove = buffer.len() - MAX_STDERR_RECEIPT_BYTES;
        buffer.drain(..remove);
    }
}

fn message_with_stderr(message: &str, receipt: &Arc<Mutex<Vec<u8>>>) -> String {
    let stderr = receipt
        .lock()
        .ok()
        .map(|value| String::from_utf8_lossy(&value).trim().to_string())
        .unwrap_or_default();
    if stderr.is_empty() {
        message.to_string()
    } else {
        format!("{message} Session stderr: {stderr}")
    }
}

fn decode_response_json(encoded: &[u8]) -> Result<Value, SessionServiceError> {
    serde_json::from_slice(encoded).map_err(|error| {
        SessionServiceError::new(
            "session_service_response_json_invalid",
            format!("Invalid JSON in session service reply: {error}"),
        )
    })
}

fn decode_response(
    mut value: Value,
) -> Result<(String, Result<Value, SessionServiceError>), SessionServiceError> {
    let request_id = value
        .get("requestId")
        .and_then(Value::as_str)
        .filter(|id| !id.is_empty());
    if value.get("protocolVersion").and_then(Value::as_str) != Some(PROTOCOL_VERSION)
        || request_id.is_none()
    {
        return Err(SessionServiceError::new(
            "session_service_response_identity_mismatch",
            "Invalid session service reply identity.",
        ));
    }
    let request_id = request_id.expect("validated requestId").to_string();
    let result = if value.get("ok").and_then(Value::as_bool) == Some(true) {
        Ok(value
            .get_mut("data")
            .map(Value::take)
            .unwrap_or(Value::Null))
    } else {
        let error = value.get("error").and_then(Value::as_object);
        let mut failure = SessionServiceError::new(
            error
                .and_then(|value| value.get("code"))
                .and_then(Value::as_str)
                .unwrap_or("session_service_request_failed"),
            error
                .and_then(|value| value.get("message"))
                .and_then(Value::as_str)
                .unwrap_or("Session service request failed."),
        );
        failure.details = error.and_then(|value| value.get("details")).cloned();
        Err(failure)
    };
    Ok((request_id, result))
}

fn resolve_bridge() -> Result<PathBuf, SessionServiceError> {
    runtime_file(
        "ACHBIT_SESSION_BRIDGE",
        if cfg!(feature = "debug-control") {
            "session-core/dist/debug/sessionServiceBridge.js"
        } else {
            "session-core/dist/sessionServiceBridge.js"
        },
    )
}

pub(crate) fn resolve_node() -> Result<PathBuf, SessionServiceError> {
    runtime_file(
        "ACHBIT_NODE",
        if cfg!(windows) {
            "node/bin/node.exe"
        } else {
            "node/bin/node"
        },
    )
}

fn runtime_file(environment: &str, relative: &str) -> Result<PathBuf, SessionServiceError> {
    if let Some(path) = environment_file(environment)? {
        return Ok(path);
    }
    let root = std::env::var_os("ACHBIT_RUNTIME_DIR").ok_or_else(|| {
        SessionServiceError::new(
            "session_service_asset_root_unavailable",
            "Host has not set ACHBIT_RUNTIME_DIR.",
        )
    })?;
    let path = PathBuf::from(root).join(relative);
    if !path.is_file() {
        return Err(SessionServiceError::new(
            "session_service_asset_missing",
            format!("Runtime resource not found: {}", path.display()),
        ));
    }
    Ok(path)
}

fn environment_file(name: &str) -> Result<Option<PathBuf>, SessionServiceError> {
    let Some(value) = std::env::var_os(name) else {
        return Ok(None);
    };
    let path = PathBuf::from(value);
    if !path.is_file() {
        return Err(SessionServiceError::new(
            "session_service_configured_path_invalid",
            format!("File specified by {name} not found: {}", path.display()),
        ));
    }
    Ok(Some(path))
}

fn process_wait_error(error: std::io::Error) -> SessionServiceError {
    SessionServiceError::new(
        "session_service_wait_failed",
        format!("Cannot check session service status: {error}"),
    )
}

fn decode_notification(value: Value) -> Result<SessionNotification, SessionServiceError> {
    if value["protocolVersion"] != PROTOCOL_VERSION {
        return Err(SessionServiceError::new(
            "session_notification_invalid",
            "Session notification protocol is invalid.",
        ));
    }
    serde_json::from_value(value["notification"].clone()).map_err(|error| {
        SessionServiceError::new(
            "session_notification_invalid",
            format!("Invalid Session notification: {error}"),
        )
    })
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn session_child_receives_only_its_dedicated_transport_credential() {
        let mut command = Command::new("node");
        for key in [
            achbit_kernel_abi::HOST_SHELL_TOKEN_ENV,
            achbit_kernel_abi::HOST_UI_TOKEN_ENV,
            "ACHBIT_LOCAL_AGENT_TOKEN",
        ] {
            command.env(key, "synthetic-ambient-marker");
        }
        session_environment(
            &mut command,
            "http://localhost",
            "synthetic-session-only",
            Path::new("."),
        );
        command.arg("-e").arg("process.exit(process.env.ACHBIT_HOST_SHELL_TOKEN === undefined && process.env.ACHBIT_HOST_UI_TOKEN === undefined && process.env.ACHBIT_LOCAL_AGENT_TOKEN === 'synthetic-session-only' ? 0 : 1)");
        assert!(command.status().unwrap().success());
    }

    #[test]
    fn ordinary_session_notifications_share_ipc_and_disconnect_independently() {
        let child = spawn_owned_host_process(Command::new("node").arg("-e").arg(r#"
const input = require('node:readline').createInterface({ input: process.stdin });
function reply(request, data) { process.stdout.write(JSON.stringify({ protocolVersion: 'achbit.local-agent', requestId: request.requestId, ok: true, data }) + '\n'); }
function notify(notification) { process.stdout.write(JSON.stringify({ protocolVersion: 'achbit.local-agent', type: 'session.notification', notification }) + '\n'); }
input.on('line', line => {
  const request = JSON.parse(line);
  if (request.operation === 'health') reply(request, { state: 'ready' });
  else if (request.operation === 'complete') {
    notify({kind:'change', sessionId:'session:new'});
    notify({kind:'settled', sessionId:'session:new', runId:'run:new', eventSequence:12, outcome:'completed'});
    reply(request, { done: true });
  } else if (request.operation === 'shutdown') { reply(request, {}); input.close(); process.stdin.destroy(); }
});
"#).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped())).unwrap();
        let service = SessionServiceProcess::from_process(child).unwrap();
        let mut first = service.subscribe_events().unwrap();
        let mut second = service.subscribe_events().unwrap();
        assert_eq!(
            service.request("complete", json!({})).unwrap()["done"],
            true
        );
        assert_eq!(
            first.blocking_recv().unwrap(),
            SessionNotification::Change {
                session_id: "session:new".into()
            }
        );
        assert_eq!(
            second.blocking_recv().unwrap(),
            SessionNotification::Change {
                session_id: "session:new".into()
            }
        );
        drop(first);
        assert_eq!(
            second.blocking_recv().unwrap(),
            SessionNotification::Settled {
                session_id: "session:new".into(),
                run_id: "run:new".into(),
                event_sequence: 12,
                outcome: crate::session_events::RunOutcome::Completed,
            }
        );
        let mut later = service.subscribe_events().unwrap();
        assert!(matches!(
            later.try_recv(),
            Err(tokio::sync::broadcast::error::TryRecvError::Empty)
        ));
        assert_eq!(
            service.request("health", json!({})).unwrap()["state"],
            "ready"
        );
        service.shutdown().unwrap();
        assert!(matches!(
            second.blocking_recv().unwrap(),
            SessionNotification::Error { .. }
        ));
        assert!(service.subscribe_events().is_err());
    }

    #[test]
    fn notification_decoding_rejects_invalid_protocol_and_outcome_without_fake_completion() {
        for frame in [
            json!({"protocolVersion":"wrong","notification":{"kind":"change","sessionId":"session:one"}}),
            json!({"protocolVersion":PROTOCOL_VERSION,"notification":{"kind":"settled","sessionId":"session:one","runId":"run:one","eventSequence":1,"outcome":"running"}}),
        ] {
            assert_eq!(
                decode_notification(frame).unwrap_err().code,
                "session_notification_invalid"
            );
        }
    }

    #[cfg(feature = "debug-control")]
    #[tokio::test]
    async fn active_observations_share_ipc_without_becoming_request_replies() {
        let child = spawn_owned_host_process(Command::new("node").arg("-e").arg(r#"
const input = require('node:readline').createInterface({ input: process.stdin });
function reply(request, data) { process.stdout.write(JSON.stringify({ protocolVersion: 'achbit.local-agent', requestId: request.requestId, ok: true, data }) + '\n'); }
input.on('line', line => {
  const request = JSON.parse(line);
  if (request.operation === 'health') reply(request, { state: 'ready' });
  else if (request.operation === 'debug.subscribe') {
    reply(request, { status: 'active' });
    setImmediate(() => process.stdout.write(JSON.stringify({ protocolVersion: 'achbit.local-agent', type: 'debug.observation', subscriptionId: request.data.subscriptionId, sequence: 1, status: 'active', items: [{kind:'text',text:'First response.'}] }) + '\n'));
  } else if (request.operation === 'debug.unsubscribe') reply(request, { status: 'closed' });
  else if (request.operation === 'shutdown') { reply(request, {}); input.close(); process.stdin.destroy(); }
});
"#).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped())).unwrap();
        let service = SessionServiceProcess::from_process(child).unwrap();
        let (id, mut receiver) = service
            .debug_subscribe("session:test", None, Some(4096))
            .await
            .unwrap()
            .publish();
        let observed = receiver
            .recv()
            .await
            .expect("unsolicited pushed observation");
        assert_eq!(observed["items"][0]["text"], "First response.");
        assert_eq!(
            service.request("health", json!({})).unwrap()["state"],
            "ready"
        );
        service.debug_unsubscribe(&id).await.unwrap();
        assert!(receiver.recv().await.is_none());
        service.shutdown().unwrap();
    }

    #[cfg(feature = "debug-control")]
    #[tokio::test]
    async fn observation_burst_preserves_order_without_blocking_shared_rpc() {
        let child = spawn_owned_host_process(Command::new("node").arg("-e").arg(r#"
const input = require('node:readline').createInterface({ input: process.stdin });
function reply(request, data) { process.stdout.write(JSON.stringify({ protocolVersion: 'achbit.local-agent', requestId: request.requestId, ok: true, data }) + '\n'); }
input.on('line', line => {
  const request = JSON.parse(line);
  if (request.operation === 'health') reply(request, { state: 'ready' });
  else if (request.operation === 'debug.subscribe') {
    for (let sequence = 1; sequence <= 32; sequence++) process.stdout.write(JSON.stringify({ protocolVersion: 'achbit.local-agent', type: 'debug.observation', subscriptionId: request.data.subscriptionId, sequence, status: sequence === 32 ? 'settled' : 'active', items: [{kind:'text',text:'One fragment.'}] }) + '\n');
    reply(request, { status: 'active' });
  } else if (request.operation === 'debug.unsubscribe') reply(request, { status: 'closed' });
  else if (request.operation === 'shutdown') { reply(request, {}); input.close(); process.stdin.destroy(); }
});
"#).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped())).unwrap();
        let service = SessionServiceProcess::from_process(child).unwrap();
        let (id, mut receiver) = service
            .debug_subscribe("session:test", None, Some(256))
            .await
            .unwrap()
            .publish();
        // Subscribe and health replies share the same stdout reader as this burst.
        assert_eq!(
            service.request("health", json!({})).unwrap()["state"],
            "ready"
        );
        for sequence in 1..=32 {
            let observed = receiver
                .recv()
                .await
                .expect("all accepted observation frames remain available");
            assert_eq!(observed["sequence"], sequence);
            assert_eq!(
                observed["status"],
                if sequence == 32 { "settled" } else { "active" }
            );
        }
        assert!(receiver.recv().await.is_none());
        service.debug_unsubscribe(&id).await.unwrap();
        service.shutdown().unwrap();
    }

    #[cfg(feature = "debug-control")]
    #[test]
    fn slow_observation_consumers_fail_only_their_subscription() {
        let mut pending = PendingResponses::default();
        let first = json!({"protocolVersion":PROTOCOL_VERSION,"type":"debug.observation","subscriptionId":"sub","sequence":1});
        let (sender, mut receiver) = debug_observation_channel(first.to_string().len());
        pending.debug_observers.insert(
            "sub".into(),
            DebugObserver {
                sender: Some(sender),
                status: json!({"status":"active"}),
            },
        );
        for sequence in 1..=2 {
            pending.deliver_debug_observation(json!({"protocolVersion":PROTOCOL_VERSION,"type":"debug.observation","subscriptionId":"sub","sequence":sequence}));
        }
        assert!(pending.terminal_error.is_none());
        let status = &pending.debug_observers["sub"].status;
        assert_eq!(status["status"], "failed");
        assert_eq!(status["error"]["code"], "observation_receiver_backpressure");
        assert_eq!(
            status["error"]["missingRange"]["fromObservationSequence"],
            2
        );
        assert_eq!(receiver.blocking_recv().unwrap()["sequence"], 1);
        assert!(receiver.blocking_recv().is_none());
    }

    #[cfg(feature = "debug-control")]
    #[test]
    fn observation_consumption_releases_its_byte_capacity() {
        let value = json!({"sequence":1,"items":[{"text":"retained"}]});
        let bytes = value.to_string().len();
        let (sender, mut receiver) = debug_observation_channel(bytes);
        sender.try_send(value.clone()).unwrap();
        assert_eq!(sender.capacity.available_permits(), 0);
        assert_eq!(receiver.blocking_recv().unwrap(), value);
        assert_eq!(sender.capacity.available_permits(), bytes);
        sender.try_send(value.clone()).unwrap();
        assert_eq!(receiver.blocking_recv().unwrap(), value);
    }

    #[cfg(feature = "debug-control")]
    #[test]
    fn closed_observation_consumer_preserves_failure_and_other_subscriptions() {
        let mut pending = PendingResponses::default();
        let (sender, receiver) = debug_observation_channel(MAX_DEBUG_OBSERVATION_QUEUE_BYTES);
        pending.debug_observers.insert(
            "closed".into(),
            DebugObserver {
                sender: Some(sender),
                status: json!({"status":"active"}),
            },
        );
        drop(receiver);
        let (sender, mut healthy) = debug_observation_channel(MAX_DEBUG_OBSERVATION_QUEUE_BYTES);
        pending.debug_observers.insert(
            "healthy".into(),
            DebugObserver {
                sender: Some(sender),
                status: json!({"status":"active"}),
            },
        );
        for subscription in ["closed", "healthy"] {
            pending.deliver_debug_observation(json!({"protocolVersion":PROTOCOL_VERSION,"type":"debug.observation","subscriptionId":subscription,"sequence":1,"status":"active"}));
        }
        assert!(pending.terminal_error.is_none());
        assert_eq!(
            pending.debug_observers["closed"].status["error"]["code"],
            "observation_receiver_unavailable"
        );
        assert_eq!(
            pending.debug_observers["closed"].status["coverage"],
            "partial"
        );
        assert_eq!(
            pending.debug_observers["closed"].status["error"]["missingRange"]
                ["fromObservationSequence"],
            1
        );
        assert_eq!(healthy.blocking_recv().unwrap()["sequence"], 1);
        assert_eq!(
            pending.debug_observers["healthy"].status["status"],
            "active"
        );
    }

    #[test]
    fn partial_deletion_response_preserves_original_error_and_structured_details() {
        let details =
            json!({"deletedSessionIds":["session:child"],"remainingSessionIds":["session:owner"]});
        let (_, result) = decode_response(json!({
            "protocolVersion":PROTOCOL_VERSION,"requestId":"request:delete","ok":false,
            "error":{"code":"session_delete_partial","message":"session_delete_partial: original journal failure","details":details}
        })).unwrap();
        let error = result.unwrap_err();
        assert_eq!(error.code, "session_delete_partial");
        assert_eq!(
            error.message,
            "session_delete_partial: original journal failure"
        );
        assert_eq!(error.details, Some(details));
    }

    #[test]
    fn session_eof_keeps_stderr_for_the_failed_and_later_requests() {
        let child = spawn_owned_host_process(Command::new("node")
            .arg("-e")
            .arg(r#"
const input = require('node:readline').createInterface({ input: process.stdin });
input.on('line', line => {
  const request = JSON.parse(line);
  if (request.operation === 'health') {
    process.stdout.write(JSON.stringify({ protocolVersion: 'achbit.local-agent', requestId: request.requestId, ok: true, data: { state: 'ready' } }) + '\n');
  } else {
    process.stderr.write('session-exit-diagnostic\n', () => process.exit(7));
  }
});
"#)
            .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped())
            ).expect("spawn test service");
        let service = SessionServiceProcess::from_process(child).unwrap();
        let failure = service
            .request_with_timeout("snapshot", json!({}), Duration::from_secs(3))
            .unwrap_err();
        assert_eq!(failure.code, "session_service_response_missing");
        assert!(failure.message.contains("session-exit-diagnostic"));
        let health_failure = service.check_ready().unwrap_err();
        assert_eq!(health_failure.code, failure.code);
        assert_eq!(health_failure.message, failure.message);
        let later = service.request("activity", json!({})).unwrap_err();
        assert_eq!(later.code, failure.code);
        assert_eq!(later.message, failure.message);
        service.shutdown().unwrap();
        let mut process = service.process.lock().unwrap();
        assert!(process.owned.child.try_wait().unwrap().is_some());
        assert!(process.stdin_writer.is_none());
        assert!(process.stdout_reader.is_none());
        assert!(process.stderr_reader.is_none());
    }

    pub(crate) fn held_reads_service() -> SessionServiceProcess {
        let child = spawn_owned_host_process(Command::new("node")
            .arg("-e")
            .arg(r#"
const lines = require('node:readline').createInterface({input: process.stdin});
const pending = [];
const subscriptions = new Set();
let closeMode;
function reply(request, data) {
  process.stdout.write(JSON.stringify({protocolVersion:'achbit.local-agent',requestId:request.requestId,ok:true,data})+'\n');
}
lines.on('line', line => {
  const request = JSON.parse(line);
  if (request.operation === 'health') reply(request, {state:'ready'});
  else if (request.operation === 'read') pending.push(request);
  else if (request.operation === 'debug.subscribe') {
    subscriptions.add(request.data.subscriptionId);
    pending.push(request);
  }
  else if (request.operation === 'closeMode') {
    closeMode = request.data.mode;
    reply(request, {});
  }
  else if (request.operation === 'debug.unsubscribe') {
    const mode = closeMode;
    closeMode = undefined;
    if (mode === 'fail') {
      process.stdout.write(JSON.stringify({protocolVersion:'achbit.local-agent',requestId:request.requestId,
        ok:false,error:{code:'fixture_close_failed',message:'original close error'}})+'\n');
    } else {
      const data = { closed: subscriptions.delete(request.data.subscriptionId) };
      if (mode === 'hold') pending.push({ ...request, data });
      else reply(request, data);
    }
  }
  else if (request.operation === 'subscriptions') reply(request, { count: subscriptions.size });
  else if (request.operation === 'activity') {
    const data = { active: true, keepAwake: false };
    if (request.data.includeExecution) data.executing = false;
    pending.push({ ...request, data });
  }
  else {
    for (const read of pending.splice(0).reverse()) reply(read, read.data);
    reply(request, {});
    if (request.operation === 'shutdown') { lines.close(); process.stdin.destroy(); }
  }
});
"#)
            .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()))
            .expect("spawn session fixture");
        SessionServiceProcess::from_process(child).unwrap()
    }

    #[cfg(feature = "debug-control")]
    #[test]
    fn disconnected_debug_subscribe_releases_capture_and_leaves_workers_available() {
        let service = held_reads_service();
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .max_blocking_threads(1)
            .build()
            .unwrap();
        let (health, cleanup) = runtime.block_on(async {
            let subscriber = service.clone();
            let subscribe = tokio::spawn(async move {
                subscriber
                    .debug_subscribe("session:test", None, None)
                    .await
                    .unwrap()
            });
            wait_for_requests(&service, 1).await;
            subscribe.abort();
            assert!(matches!(subscribe.await, Err(error) if error.is_cancelled()));
            let check = service.clone();
            let health = tokio::time::timeout(
                Duration::from_secs(2),
                tokio::task::spawn_blocking(move || check.check_ready()),
            )
            .await;
            service
                .request_with_timeout("release", json!({}), Duration::from_secs(3))
                .unwrap();
            let responses = &service.responses;
            let cleanup = tokio::time::timeout(Duration::from_secs(2), async {
                while !responses.lock().unwrap().debug_observers.is_empty() {
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
            })
            .await;
            (health, cleanup)
        });
        let subscriptions = service.request("subscriptions", json!({})).unwrap();
        service.shutdown().unwrap();
        assert!(
            health.is_ok() && cleanup.is_ok() && subscriptions["count"] == 0,
            "health={health:?}, cleanup={cleanup:?}, capture={subscriptions}"
        );
        health.unwrap().unwrap().unwrap();
    }

    #[test]
    fn conversation_replies_leave_blocking_workers_for_session_callbacks() {
        let service = held_reads_service();
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .max_blocking_threads(2)
            .build()
            .unwrap();
        let callback = runtime.block_on(async {
            let start = |id| {
                tokio::spawn(request_service(
                    service.clone(),
                    "read",
                    json!({"view":"overview","id":id}),
                ))
            };
            let abandoned = start(1);
            let live = start(2);
            wait_for_requests(&service, 2).await;
            abandoned.abort();
            assert!(abandoned.await.unwrap_err().is_cancelled());

            // Session needs another Host worker to read the journal before it can reply.
            let probe = service.clone();
            let callback = tokio::time::timeout(
                Duration::from_secs(2),
                tokio::task::spawn_blocking(move || probe.check_ready()),
            )
            .await;
            // Release the fixture even on the old, starved implementation.
            service
                .request_with_timeout("release", json!({}), Duration::from_secs(3))
                .unwrap();
            assert_eq!(
                live.await.unwrap().unwrap(),
                json!({"view":"overview","id":2})
            );
            callback
        });
        service.check_ready().unwrap();
        service.shutdown().unwrap();
        callback
            .expect("Session waits exhausted the Host blocking pool")
            .unwrap()
            .unwrap();
    }

    #[test]
    fn activity_probes_leave_workers_for_health_and_journal_reads() {
        let service = held_reads_service();
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .max_blocking_threads(2)
            .build()
            .unwrap();
        let health = runtime.block_on(async {
            let probe = |execution| {
                let service = service.clone();
                tokio::spawn(async move { service.activity(execution).await })
            };
            let quit = probe(false);
            let notes = probe(true);
            wait_for_requests(&service, 2).await;
            let check = service.clone();
            let health = tokio::time::timeout(
                Duration::from_secs(2),
                tokio::task::spawn_blocking(move || check.check_ready()),
            )
            .await;
            // Unblock both requests even when the worker pool was exhausted.
            service
                .request_with_timeout("release", json!({}), Duration::from_secs(3))
                .unwrap();
            assert_eq!(
                quit.await.unwrap().unwrap(),
                json!({"active":true,"keepAwake":false})
            );
            assert_eq!(
                notes.await.unwrap().unwrap(),
                json!({"active":true,"keepAwake":false,"executing":false})
            );
            health
        });
        service.check_ready().unwrap();
        service.shutdown().unwrap();
        health
            .expect("Activity probes exhausted the Host blocking pool")
            .unwrap()
            .unwrap();
    }

    #[test]
    fn disconnected_conversation_still_enforces_its_session_deadline() {
        let service = held_reads_service();
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async {
            let request = tokio::spawn(request_service(
                service.clone(),
                "read",
                json!({"view":"overview"}),
            ));
            wait_for_requests(&service, 1).await;
            request.abort();
            assert!(request.await.unwrap_err().is_cancelled());
            tokio::time::pause();
            tokio::time::advance(REQUEST_TIMEOUT + Duration::from_secs(1)).await;
            tokio::time::resume();
            wait_for_requests(&service, 0).await;
        });
        assert_eq!(
            service.check_ready().unwrap_err().code,
            "session_service_response_timeout"
        );
        assert!(service.process.lock().unwrap().stopped);
    }

    pub(crate) async fn wait_for_requests(service: &SessionServiceProcess, count: usize) {
        let responses = &service.responses;
        tokio::time::timeout(Duration::from_secs(5), async {
            while responses.lock().unwrap().requests.len() != count {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("pending Session request count did not converge");
    }

    #[test]
    fn requests_complete_independently_and_shutdown_releases_the_child() {
        let child = spawn_owned_host_process(Command::new("node")
            .arg("-e")
            .arg(r#"
const input = require('node:readline').createInterface({ input: process.stdin });
let slow;
function reply(request, data) {
  process.stdout.write(JSON.stringify({ protocolVersion: 'achbit.local-agent', requestId: request.requestId, ok: true, data }) + '\n');
}
input.on('line', line => {
  const request = JSON.parse(line);
  if (request.operation === 'health') reply(request, { state: 'ready' });
  else if (request.operation === 'slow') slow = request;
  else if (request.operation === 'fast') { reply(request, { source: 'fast' }); reply(slow, { source: 'slow' }); }
  else if (request.operation === 'shutdown') { reply(request, {}); input.close(); process.stdin.destroy(); }
});
"#)
            .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped())
            ).expect("spawn test service");
        let service = SessionServiceProcess::from_process(child).unwrap();
        std::thread::scope(|scope| {
            let slow = scope
                .spawn(|| service.request_with_timeout("slow", json!({}), Duration::from_secs(5)));
            let deadline = Instant::now() + Duration::from_secs(3);
            loop {
                let process = service.process.lock().unwrap();
                let has_pending = !process.responses.lock().unwrap().requests.is_empty();
                drop(process);
                if has_pending {
                    break;
                }
                assert!(Instant::now() < deadline, "slow request was not admitted");
                std::thread::sleep(Duration::from_millis(1));
            }
            assert_eq!(
                service
                    .request_with_timeout("fast", json!({}), Duration::from_secs(3))
                    .unwrap(),
                json!({"source": "fast"})
            );
            assert_eq!(slow.join().unwrap().unwrap(), json!({"source": "slow"}));
        });
        service.shutdown().unwrap();
        let mut process = service.process.lock().unwrap();
        assert!(process.owned.child.try_wait().unwrap().is_some());
        assert!(process.stdin_writer.is_none());
        assert!(process.stdout_reader.is_none());
        assert!(process.stderr_reader.is_none());
    }

    #[test]
    fn request_deadline_covers_blocked_stdin_and_joins_the_writer() {
        let child = spawn_owned_host_process(Command::new("node")
            .arg("-e")
            .arg(r#"
const input = require('node:readline').createInterface({ input: process.stdin });
input.once('line', line => {
  const request = JSON.parse(line);
  input.close();
  process.stdin.pause();
  process.stdout.write(JSON.stringify({ protocolVersion: 'achbit.local-agent', requestId: request.requestId, ok: true, data: { state: 'ready' } }) + '\n');
  setInterval(() => {}, 1000);
});
"#)
            .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()))
            .expect("spawn test service");
        let service = SessionServiceProcess::from_process(child).unwrap();
        let started = Instant::now();
        let failure = service
            .request_with_timeout(
                "snapshot",
                json!({"payload": "x".repeat(512 * 1024)}),
                Duration::from_millis(150),
            )
            .unwrap_err();
        assert_eq!(failure.code, "session_service_response_timeout");
        assert!(started.elapsed() < Duration::from_secs(3));
        let mut process = service.process.lock().unwrap();
        assert!(process.stopped);
        assert!(process.owned.child.try_wait().unwrap().is_some());
        assert!(process.stdin_writer.is_none());
        assert!(process.stdout_reader.is_none());
        assert!(process.stderr_reader.is_none());
        drop(process);
        assert_eq!(
            service.request("activity", json!({})).unwrap_err().code,
            failure.code
        );
        service.shutdown().unwrap();
    }

    #[test]
    fn chunked_snapshot_preserves_unicode_and_next_response_boundary() {
        let expected = json!({"text": "中文🙂\n".repeat(180_000)});
        let encoded = json!({"protocolVersion": PROTOCOL_VERSION, "requestId": "large", "ok": true, "data": expected}).to_string();
        assert!(encoded.len() > MAX_FRAME_BYTES);
        let chars: Vec<char> = encoded.chars().collect();
        let chunks: Vec<_> = chars.chunks(64 * 1024).collect();
        let mut wire = String::new();
        for (index, chunk) in chunks.iter().enumerate() {
            wire.push_str(&json!({"protocolVersion": PROTOCOL_VERSION, "type": "response.chunk",
                "index": index, "final": index + 1 == chunks.len(), "text": chunk.iter().collect::<String>()}).to_string());
            wire.push('\n');
        }
        wire.push_str(&json!({"protocolVersion": PROTOCOL_VERSION, "requestId": "next", "ok": true, "data": {"ok": true}}).to_string());
        wire.push('\n');
        let mut reader = Cursor::new(wire);
        assert_eq!(
            decode_response(read_response(&mut reader).unwrap())
                .map(|(id, data)| (id, data.unwrap()))
                .unwrap(),
            ("large".to_string(), expected)
        );
        assert_eq!(
            decode_response(read_response(&mut reader).unwrap())
                .map(|(id, data)| (id, data.unwrap()))
                .unwrap(),
            ("next".to_string(), json!({"ok": true}))
        );
    }

    #[test]
    fn bounded_frames_keep_the_next_line_and_distinguish_missing_or_truncated_input() {
        let mut wire = vec![b'x'; MAX_FRAME_BYTES];
        wire.extend_from_slice(b"\nnext\r\n");
        let mut reader = BufReader::with_capacity(137, Cursor::new(wire));
        assert_eq!(read_frame(&mut reader).unwrap().len(), MAX_FRAME_BYTES);
        assert_eq!(read_frame(&mut reader).unwrap(), b"next");
        assert_eq!(
            read_frame(&mut reader).unwrap_err().code,
            "session_service_response_missing"
        );
        let short = read_frame(&mut Cursor::new("truncated")).unwrap_err();
        assert_eq!(short.code, "session_service_response_invalid");
        assert!(short.message.contains("line terminator"));
        let mut crlf = vec![b'x'; MAX_FRAME_BYTES - 1];
        crlf.extend_from_slice(b"\r\n");
        let frame = read_frame(&mut Cursor::new(crlf)).unwrap();
        assert_eq!(frame.len(), MAX_FRAME_BYTES - 1);
        let mut unterminated = Cursor::new(vec![b'x'; MAX_FRAME_BYTES * 2]);
        let error = read_frame(&mut unterminated).unwrap_err();
        assert!(error.message.contains("transport limit"));
        assert!(unterminated.position() <= (MAX_FRAME_BYTES + 2) as u64);
        let mut oversized = vec![b'x'; MAX_FRAME_BYTES + 1];
        oversized.push(b'\n');
        let error = read_frame(&mut Cursor::new(oversized)).unwrap_err();
        assert_eq!(error.code, "session_service_response_invalid");
        assert!(error.message.contains("transport limit"));
    }

    #[test]
    fn incomplete_or_out_of_order_chunks_remain_transport_errors() {
        let first = json!({"protocolVersion": PROTOCOL_VERSION, "type": "response.chunk", "index": 0, "final": false, "text": "{"});
        let wrong = json!({"protocolVersion": PROTOCOL_VERSION, "type": "response.chunk", "index": 2, "final": true, "text": "}"});
        assert!(read_response(&mut Cursor::new(format!("{first}\n"))).is_err());
        assert_eq!(
            read_response(&mut Cursor::new(format!("{first}\n{wrong}\n")))
                .unwrap_err()
                .code,
            "session_service_response_invalid"
        );
    }

    #[test]
    fn invalid_wire_and_reassembled_json_keep_distinct_diagnostics() {
        let error = read_response(&mut Cursor::new("{\n")).unwrap_err();
        assert_eq!(error.code, "session_service_response_invalid");
        let chunk = json!({"protocolVersion": PROTOCOL_VERSION, "type": "response.chunk",
            "index": 0, "final": true, "text": "{\"data\":"});
        let error = read_response(&mut Cursor::new(format!("{chunk}\n"))).unwrap_err();
        assert_eq!(error.code, "session_service_response_json_invalid");
        assert!(error
            .message
            .starts_with("Invalid JSON in session service reply:"));
        let value = read_response(&mut Cursor::new("null\n")).unwrap();
        assert_eq!(
            decode_response(value).unwrap_err().code,
            "session_service_response_identity_mismatch"
        );
    }

    #[test]
    fn local_frame_reader_decodes_one_session_service_response() {
        let encoded = format!(
            "{}\r\n",
            json!({
                "protocolVersion": PROTOCOL_VERSION,
                "requestId": "request:test",
                "ok": true,
                "data": {"revision": 7}
            })
        );
        let mut reader = BufReader::new(Cursor::new(encoded.into_bytes()));

        let value = read_response(&mut reader).expect("read response frame");
        let (request_id, data) = decode_response(value).expect("decode response identity");
        assert_eq!(request_id, "request:test");
        let data = data.unwrap();

        assert_eq!(data["revision"], 7);
    }
}
