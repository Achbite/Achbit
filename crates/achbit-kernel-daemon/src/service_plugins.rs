//! Host-owned long-lived plugin processes. They do not register models or tools.
use achbit_host_connection::process::{
    spawn_owned_host_process, terminate_owned_process_tree_until, OwnedHostProcess,
};
use achbit_kernel_abi::{valid_service_plugin_id, ServicePluginManifest, SERVICE_PLUGIN_PROTOCOL};
use achbit_kernel_runtime::file_access::process_visible_path;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, BTreeSet},
    io::{BufRead, BufReader, Read, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{mpsc, Arc, Condvar, Mutex},
    time::{Duration, Instant},
};

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub(crate) struct Source {
    id: String,
    path: PathBuf,
    enabled: bool,
}

pub(crate) fn sources(settings: &Value) -> Result<Vec<Source>, String> {
    let encoded = match settings.get("plugins.services") {
        None => "[]",
        Some(value) => value
            .as_str()
            .ok_or("plugins.services must be a JSON array string")?,
    };
    let sources: Vec<Source> =
        serde_json::from_str(encoded).map_err(|e| format!("plugins.services: {e}"))?;
    let mut ids = BTreeSet::new();
    for source in &sources {
        if !valid_service_plugin_id(&source.id)
            || !source.path.is_absolute()
            || !ids.insert(&source.id)
        {
            return Err(
                "Service plugin sources require unique ids and absolute folder paths".into(),
            );
        }
    }
    Ok(sources)
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Ready {
    protocol: String,
    base_url: String,
    #[serde(default)]
    page_url: Option<String>,
}

fn loopback_url(value: &str) -> Result<(), String> {
    let url = reqwest::Url::parse(value).map_err(|e| e.to_string())?;
    if url.scheme() != "http"
        || url.host_str() != Some("127.0.0.1")
        || url.port().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err("Service plugin URLs must use http://127.0.0.1:PORT without credentials, query or fragment".into());
    }
    Ok(())
}

#[derive(Default)]
struct InstanceState {
    starting: bool,
    ready: Option<Ready>,
    error: Option<String>,
}

struct Supervisor {
    stop: mpsc::Sender<mpsc::SyncSender<Result<bool, String>>>,
    thread: std::thread::JoinHandle<Result<(), String>>,
}

struct Instance {
    source: Source,
    activation: Arc<Activation>,
    supervisor: Option<Supervisor>,
}

/// One identity per supervised launch, even when a service ID and path are reused.
#[derive(Default)]
pub(crate) struct Activation {
    state: Mutex<InstanceState>,
    started: Condvar,
}

impl Activation {
    pub(crate) fn wait(&self) -> Option<String> {
        let state = self.state.lock().expect("service state lock");
        self.started
            .wait_while(state, |state| state.starting)
            .expect("service state lock")
            .error
            .clone()
    }
}

/// Only the supervisor owns Child and the process tree, including shutdown.
#[derive(Default)]
struct ServiceProcess(Option<OwnedHostProcess>);
impl ServiceProcess {
    fn stop(&mut self, graceful: bool) -> Result<(), String> {
        if let Some(process) = &mut self.0 {
            drop(process.child.stdin.take());
            if graceful {
                let deadline = Instant::now() + Duration::from_secs(1);
                while process
                    .child
                    .try_wait()
                    .map_err(|error| error.to_string())?
                    .is_none()
                    && Instant::now() < deadline
                {
                    std::thread::sleep(Duration::from_millis(20));
                }
            }
            terminate_owned_process_tree_until(process, Instant::now() + Duration::from_secs(2))
                .map_err(|error| error.to_string())?;
        }
        self.0 = None;
        Ok(())
    }
}
impl Drop for ServiceProcess {
    fn drop(&mut self) {
        // Preserve ownership until the final stop attempt, including a supervisor panic.
        let _ = self.stop(false);
    }
}

// Notify every caller even if the supervisor unwinds during the handshake.
struct SupervisorStatus<'a> {
    activation: &'a Activation,
    changes: &'a tokio::sync::watch::Sender<()>,
}

impl Drop for SupervisorStatus<'_> {
    fn drop(&mut self) {
        if std::thread::panicking() {
            if let Ok(mut state) = self.activation.state.lock() {
                state.starting = false;
                state.ready = None;
                state
                    .error
                    .get_or_insert_with(|| "Service supervisor panicked".into());
            }
            self.activation.started.notify_all();
            self.changes.send_replace(());
        }
    }
}

/// A published supervisor owns the process. An explicit settings edit can wait
/// for its own handshakes without holding either shared publication lock.
#[derive(Default)]
pub(crate) struct ServiceStarts {
    pending: Vec<(String, Arc<Activation>)>,
}

impl ServiceStarts {
    fn launch(
        &mut self,
        item: &mut Instance,
        data: &Path,
        node: Result<PathBuf, String>,
        changes: tokio::sync::watch::Sender<()>,
    ) {
        let id = item.source.id.clone();
        if let Err(error) = item.start(&data.join("service-plugins").join(&id), node, changes) {
            let mut state = item.activation.state.lock().expect("service state lock");
            state.starting = false;
            state.error = Some(error);
        }
        self.pending.push((id, item.activation.clone()));
    }

    pub(crate) fn wait(self) -> Vec<String> {
        self.pending
            .into_iter()
            .filter_map(|(id, activation)| activation.wait().map(|error| format!("{id}: {error}")))
            .collect()
    }
}

impl Instance {
    fn start(
        &mut self,
        data: &Path,
        node: Result<PathBuf, String>,
        changes: tokio::sync::watch::Sender<()>,
    ) -> Result<(), String> {
        let source = self.source.clone();
        let data = data.to_owned();
        let activation = Arc::clone(&self.activation);
        activation
            .state
            .lock()
            .expect("service state lock")
            .starting = true;
        let (stop, commands) = mpsc::channel::<mpsc::SyncSender<Result<bool, String>>>();
        let thread = std::thread::Builder::new()
            .name("achbit-plugin-service".into())
            .spawn(move || {
                let state = &activation.state;
                let _status = SupervisorStatus {
                    activation: &activation,
                    changes: &changes,
                };
                let mut process = ServiceProcess::default();
                let startup = start_service(&source, &data, node, &mut process, state);
                let mut active = startup.is_ok();
                match startup {
                    Ok(ready) => {
                        let mut state = state.lock().expect("service state lock");
                        state.starting = false;
                        state.ready = Some(ready);
                    }
                    Err(error) => {
                        let error = with_cleanup_error(error, process.stop(false));
                        let mut state = state.lock().expect("service state lock");
                        state.starting = false;
                        state.error = Some(error);
                    }
                }
                changes.send_replace(());
                activation.started.notify_all();
                while process.0.is_some() {
                    // This Host adapter checks OS exit/cancellation, never GUI or model state.
                    let command = if active {
                        commands.recv_timeout(Duration::from_millis(20))
                    } else {
                        commands
                            .recv()
                            .map_err(|_| mpsc::RecvTimeoutError::Disconnected)
                    };
                    match command {
                        Ok(reply) => {
                            let was_running = active;
                            let result = process.stop(true);
                            active = false;
                            {
                                let mut state = state.lock().expect("service state lock");
                                state.ready = None;
                                if let Err(error) = &result {
                                    state.error = Some(match state.error.take() {
                                        Some(original) => format!("{original}; cleanup: {error}"),
                                        None => error.clone(),
                                    });
                                }
                            }
                            changes.send_replace(());
                            let _ = reply.send(result.map(|()| was_running));
                        }
                        Err(mpsc::RecvTimeoutError::Disconnected) => break,
                        Err(mpsc::RecvTimeoutError::Timeout) => {
                            let failure =
                                match process.0.as_mut().expect("owned service").child.try_wait() {
                                    Ok(None) => None,
                                    Ok(Some(status)) => {
                                        Some(format!("Service exited: {status}; see runtime.log"))
                                    }
                                    Err(error) => Some(error.to_string()),
                                };
                            if let Some(error) = failure {
                                let error = with_cleanup_error(error, process.stop(false));
                                active = false;
                                {
                                    let mut state = state.lock().expect("service state lock");
                                    state.ready = None;
                                    state.error = Some(error);
                                }
                                changes.send_replace(());
                            }
                        }
                    }
                }
                process.stop(false)
            })
            .map_err(|error| error.to_string())?;
        self.supervisor = Some(Supervisor { stop, thread });
        Ok(())
    }

    fn stop(&mut self) -> Result<bool, String> {
        let Some(supervisor) = &self.supervisor else {
            return Ok(false);
        };
        let was_starting = std::mem::take(
            &mut self
                .activation
                .state
                .lock()
                .expect("service state lock")
                .starting,
        );
        let (reply, stopped) = mpsc::sync_channel(1);
        let mut was_running = false;
        if supervisor.stop.send(reply).is_ok() {
            // An independently observed exit can finish between send and receive.
            // Joining below proves cleanup; a missing reply is not assumed success.
            if let Ok(result) = stopped.recv() {
                was_running = result?;
            }
        }
        let supervisor = self.supervisor.take().expect("owned supervisor");
        supervisor
            .thread
            .join()
            .map_err(|_| "Service supervisor panicked".to_owned())??;
        self.activation
            .state
            .lock()
            .expect("service state lock")
            .ready = None;
        Ok(was_running || was_starting)
    }
}

fn with_cleanup_error(error: String, cleanup: Result<(), String>) -> String {
    match cleanup {
        Ok(()) => error,
        Err(cleanup) => format!("{error}; cleanup: {cleanup}"),
    }
}

fn start_service(
    source: &Source,
    data: &Path,
    node: Result<PathBuf, String>,
    owned: &mut ServiceProcess,
    state: &Mutex<InstanceState>,
) -> Result<Ready, String> {
    let (manifest, entry) = ServicePluginManifest::read(&source.path)?;
    if manifest.id != source.id {
        return Err("Service plugin id changed; remove it and import again".into());
    }
    if manifest.debug_only && !cfg!(feature = "debug-control") {
        return Err("This service plugin requires an Achbit Debug build".into());
    }
    std::fs::create_dir_all(data).map_err(|error| error.to_string())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(data, std::fs::Permissions::from_mode(0o700))
            .map_err(|error| error.to_string())?;
    }
    let log = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(data.join("runtime.log"))
        .map_err(|error| error.to_string())?;
    let mut command = Command::new(node?);
    // The manifest validates the canonical entry; Node's main-module loader needs its Win32 spelling.
    command
        .arg(process_visible_path(&entry))
        .args(manifest.args)
        .current_dir(&source.path)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(log);
    owned.0 = Some(spawn_owned_host_process(&mut command).map_err(|error| error.to_string())?);
    let process = owned.0.as_mut().expect("spawned process");
    let stdout = process
        .child
        .stdout
        .take()
        .ok_or("Service stdout missing")?;
    let (tx, rx) = mpsc::sync_channel(1);
    std::thread::Builder::new()
        .spawn(move || {
            let mut reader = BufReader::new(stdout);
            let mut bytes = Vec::new();
            let result = reader
                .by_ref()
                .take(65537)
                .read_until(b'\n', &mut bytes)
                .map_err(|error| error.to_string())
                .and_then(|_| {
                    if bytes.len() > 65536 || !bytes.ends_with(b"\n") {
                        Err(
                            "Service exited or returned an invalid startup line; see runtime.log"
                                .into(),
                        )
                    } else {
                        serde_json::from_slice::<Ready>(&bytes).map_err(|error| error.to_string())
                    }
                });
            let _ = tx.send(result);
            // Pipe EOF is not process exit; only the supervisor publishes that fact.
            let _ = std::io::copy(&mut reader, &mut std::io::sink());
        })
        .map_err(|error| format!("Service startup reader: {error}"))?;
    let stdin = process
        .child
        .stdin
        .as_mut()
        .ok_or("Service stdin missing")?;
    writeln!(
        stdin,
        "{}",
        json!({"protocol":SERVICE_PLUGIN_PROTOCOL,"stateDirectory":data})
    )
    .map_err(|error| error.to_string())?;
    stdin.flush().map_err(|error| error.to_string())?;
    let deadline = Instant::now() + Duration::from_secs(10);
    let ready = loop {
        if !state.lock().expect("service state lock").starting {
            return Err("Service startup cancelled".into());
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        match rx.recv_timeout(remaining.min(Duration::from_millis(50))) {
            Ok(ready) => break ready?,
            Err(mpsc::RecvTimeoutError::Timeout) if Instant::now() < deadline => continue,
            Err(error) => {
                return Err(format!(
                    "Service startup handshake: {error}; see runtime.log"
                ))
            }
        }
    };
    if ready.protocol != SERVICE_PLUGIN_PROTOCOL {
        return Err("Service startup protocol mismatch".into());
    }
    loopback_url(&ready.base_url)?;
    if let Some(page) = &ready.page_url {
        loopback_url(page)?;
    }
    if let Some(status) = process
        .child
        .try_wait()
        .map_err(|error| error.to_string())?
    {
        return Err(format!(
            "Service exited during startup: {status}; see runtime.log"
        ));
    }
    Ok(ready)
}

/// Removed supervisors are kept until the settings publication commits.
#[derive(Default)]
pub(crate) struct StoppedServices(Vec<(Instance, bool)>);

pub(crate) struct ServicePlugins {
    entries: BTreeMap<String, Instance>,
    closed: bool,
    changes: tokio::sync::watch::Sender<()>,
}
impl Default for ServicePlugins {
    fn default() -> Self {
        Self {
            entries: BTreeMap::new(),
            closed: false,
            changes: tokio::sync::watch::channel(()).0,
        }
    }
}
impl std::fmt::Debug for ServicePlugins {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_list().entries(self.entries.keys()).finish()
    }
}
impl ServicePlugins {
    /// Stop before publishing a disable/removal. A cleanup failure retains ownership.
    pub(crate) fn prepare(
        &mut self,
        desired: &[Source],
        stopped: &mut StoppedServices,
    ) -> Result<(), String> {
        if self.closed {
            return Err("Host is shutting down".into());
        }
        let removing = self
            .entries
            .iter()
            .filter(|(_, item)| {
                !desired
                    .iter()
                    .any(|source| source.enabled && *source == item.source)
            })
            .map(|(id, _)| id.clone())
            .collect::<Vec<_>>();
        for id in removing {
            let was_running = self
                .entries
                .get_mut(&id)
                .expect("known instance")
                .stop()
                .map_err(|e| format!("{id}: {e}"))?;
            stopped.0.push((
                self.entries.remove(&id).expect("stopped instance"),
                was_running,
            ));
            self.changes.send_replace(());
        }
        Ok(())
    }

    /// Restore only instances whose startup or running process was stopped by the rejected transaction.
    pub(crate) fn restore(
        &mut self,
        stopped: StoppedServices,
        data: &Path,
        node: impl Fn() -> Result<PathBuf, String>,
    ) -> ServiceStarts {
        let mut starts = ServiceStarts::default();
        for (mut item, was_running) in stopped.0 {
            let id = item.source.id.clone();
            if was_running {
                item.activation = Arc::default();
                starts.launch(&mut item, data, node(), self.changes.clone());
            }
            self.entries.insert(id, item);
            self.changes.send_replace(());
        }
        starts
    }

    pub(crate) fn activate_with_node(
        &mut self,
        desired: &[Source],
        data: &Path,
        node: impl Fn() -> Result<PathBuf, String>,
    ) -> ServiceStarts {
        let mut starts = ServiceStarts::default();
        for source in desired.iter().filter(|source| source.enabled) {
            if self.entries.contains_key(&source.id) {
                continue;
            }
            let mut item = Instance {
                source: source.clone(),
                activation: Arc::default(),
                supervisor: None,
            };
            starts.launch(&mut item, data, node(), self.changes.clone());
            self.entries.insert(source.id.clone(), item);
        }
        // Settings also change disabled/imported entries which have no process.
        self.changes.send_replace(());
        starts
    }

    pub(crate) fn subscribe(&self) -> tokio::sync::watch::Receiver<()> {
        self.changes.subscribe()
    }

    pub(crate) fn activation(&self, id: &str) -> Option<Arc<Activation>> {
        self.entries.get(id).map(|item| item.activation.clone())
    }

    pub(crate) fn receipt(&self, id: &str, activation: &Arc<Activation>, data: &Path) -> Value {
        let Some(item) = self
            .entries
            .get(id)
            .filter(|item| Arc::ptr_eq(activation, &item.activation))
        else {
            return json!({"status":"failed","error":"Service activation was superseded"});
        };
        let mut result = self.application(id, &item.source.path, data);
        result["logPath"] = json!(data.join("service-plugins").join(id).join("runtime.log"));
        result
    }

    /// Inspect one running service after its manifest has already been checked.
    pub(crate) fn application(&self, id: &str, path: &Path, data: &Path) -> Value {
        let state = self
            .entries
            .get(id)
            .filter(|item| item.source.path == path)
            .map(|item| item.activation.state.lock().expect("service state lock"));
        let (status, ready, error) = match state.as_deref() {
            Some(state) => (
                if state.error.is_some() {
                    "failed"
                } else if state.ready.is_some() {
                    "running"
                } else if state.starting {
                    "starting"
                } else {
                    "stopped"
                },
                state.ready.as_ref(),
                state.error.as_deref(),
            ),
            None => ("stopped", None, None),
        };
        json!({"status":status, "error":error, "baseUrl":ready.map(|r| &r.base_url),
            "pageUrl":ready.and_then(|r| r.page_url.as_ref()),
            "stateDirectory":data.join("service-plugins").join(id)})
    }

    pub(crate) fn snapshot(&self, desired: &[Source], data: &Path) -> Value {
        let items = desired
            .iter()
            .map(|source| {
                let metadata =
                    ServicePluginManifest::read(&source.path).map(|(manifest, _)| manifest);
                let mut item = self.application(&source.id, &source.path, data);
                item["id"] = json!(source.id);
                item["path"] = json!(source.path);
                item["enabled"] = json!(source.enabled);
                item["name"] = json!(metadata
                    .as_ref()
                    .map(|m| m.name.as_str())
                    .unwrap_or(&source.id));
                item["description"] = json!(metadata
                    .as_ref()
                    .map(|m| m.description.as_str())
                    .unwrap_or(""));
                if item["error"].is_null() {
                    item["error"] = json!(metadata.err());
                }
                item
            })
            .collect::<Vec<_>>();
        json!({"services":items})
    }

    pub(crate) fn shutdown(&mut self) -> Result<(), String> {
        self.closed = true;
        let errors = self
            .entries
            .iter_mut()
            .filter_map(|(id, entry)| entry.stop().err().map(|e| format!("{id}: {e}")))
            .collect::<Vec<_>>();
        if errors.is_empty() {
            self.entries.clear();
            self.changes.send_replace(());
            Ok(())
        } else {
            Err(errors.join("; "))
        }
    }
}
impl Drop for ServicePlugins {
    fn drop(&mut self) {
        let _ = self.shutdown();
    }
}

pub(crate) async fn list(
    crate::ReadyState(state): crate::ReadyState,
) -> axum::Json<crate::ApiResponse> {
    match tokio::task::spawn_blocking(move || {
        let gui = state.gui.lock().expect("gui state lock");
        let desired = sources(&gui.user_settings)?;
        let data = gui.paths.directories.data_dir.clone();
        Ok::<_, String>(gui.service_plugins.snapshot(&desired, &data))
    })
    .await
    {
        Ok(Ok(value)) => crate::ApiResponse::ok(value),
        Ok(Err(error)) => crate::ApiResponse::error("plugin_services_unavailable", error),
        Err(error) => crate::ApiResponse::error("plugin_services_unavailable", error.to_string()),
    }
}

pub(crate) async fn events(
    crate::ReadyState(state): crate::ReadyState,
) -> axum::response::Response {
    use axum::response::{sse::Event, IntoResponse, Sse};
    let mut changes = state
        .gui
        .lock()
        .expect("gui state lock")
        .service_plugins
        .subscribe();
    let stream = async_stream::stream! {
        let shutdown = crate::wait_for_host_shutdown();
        tokio::pin!(shutdown);
        // Subscribe before ready, then read the inventory without an event gap.
        yield Ok::<_, std::convert::Infallible>(Event::default().event("ready").data("{}"));
        loop {
            let changed = tokio::select! {
                biased;
                _ = &mut shutdown => break,
                changed = changes.changed() => changed,
            };
            if changed.is_err() { break; }
            yield Ok(Event::default().event("change").data("{}"));
        }
    };
    Sse::new(stream)
        .keep_alive(axum::response::sse::KeepAlive::default())
        .into_response()
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::net::{SocketAddr, TcpStream};
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[test]
    fn supervisor_panic_ends_starting_and_notifies_observers() {
        let activation = Activation::default();
        activation.state.lock().unwrap().starting = true;
        let (changes, observed) = tokio::sync::watch::channel(());
        std::thread::scope(|scope| {
            let stopped = scope.spawn(|| {
                let _status = SupervisorStatus {
                    activation: &activation,
                    changes: &changes,
                };
                panic!("fixture supervisor stopped before the handshake");
            });
            assert!(stopped.join().is_err());
        });
        assert!(observed.has_changed().unwrap());
        let state = activation.state.lock().unwrap();
        assert!(!state.starting);
        assert_eq!(state.error.as_deref(), Some("Service supervisor panicked"));
    }

    static NEXT: AtomicUsize = AtomicUsize::new(0);
    struct Fixture(PathBuf);
    impl Fixture {
        fn new(script: &str, debug_only: bool) -> Self {
            let root = std::env::temp_dir().join(format!(
                "achbit service test-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            std::fs::create_dir_all(&root).unwrap();
            std::fs::write(root.join("entry.cjs"), script).unwrap();
            std::fs::write(root.join("achbit-service.json"), serde_json::to_vec(&json!({"schema":SERVICE_PLUGIN_PROTOCOL,"id":"sample","name":"Sample","description":"Fixture","entry":"entry.cjs","debugOnly":debug_only})).unwrap()).unwrap();
            Self(root)
        }
        fn source(&self, enabled: bool) -> Vec<Source> {
            vec![Source {
                id: "sample".into(),
                path: self.0.canonicalize().unwrap(),
                enabled,
            }]
        }
        fn address(&self) -> SocketAddr {
            std::fs::read_to_string(self.0.join("address"))
                .unwrap()
                .parse()
                .unwrap()
        }
    }
    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    const SERVER: &str = r#"
const fs=require('node:fs'), http=require('node:http'), readline=require('node:readline');
readline.createInterface({input:process.stdin}).once('line', line => {
 const init=JSON.parse(line);
 const server=http.createServer((req,res)=>{if(req.url==='/crash'){process.exit(7)}else{res.end('ok')}});
 server.listen(0,'127.0.0.1',()=>{
  fs.appendFileSync('starts','1'); fs.writeFileSync('address','127.0.0.1:'+server.address().port);
  console.log(JSON.stringify({protocol:init.protocol,baseUrl:'http://127.0.0.1:'+server.address().port+'/v1'}));
 });
 process.stdin.once('end',()=>{server.closeAllConnections();server.close()});
});
"#;

    pub(crate) const GATED_SERVER: &str = r#"
const fs = require('node:fs');
const server = require('node:net').createServer();
require('node:readline').createInterface({input:process.stdin}).once('line', line => {
  const init = JSON.parse(line);
  server.listen(0, '127.0.0.1', () => {
    const address = '127.0.0.1:' + server.address().port;
    fs.writeFileSync('address.tmp', address);
    fs.renameSync('address.tmp', 'address');
    const gate = setInterval(() => {
      if (!fs.existsSync('release')) return;
      clearInterval(gate);
      console.log(JSON.stringify({protocol:init.protocol,baseUrl:'http://' + address}));
    }, 10);
    process.stdin.once('end', () => { clearInterval(gate); server.close(); });
  });
});
"#;

    #[test]
    fn cold_start_publishes_the_service_without_waiting_for_its_handshake() {
        let fixture = Fixture::new(GATED_SERVER, false);
        let desired = fixture.source(true);
        let timeout = Duration::from_secs(3);
        let mut registry = std::thread::scope(|threads| {
            let (registered, registration) = mpsc::channel();
            let fixture_ref = &fixture;
            let desired_ref = &desired;
            threads.spawn(move || {
                let mut registry = ServicePlugins::default();
                registry.activate_with_node(desired_ref, &fixture_ref.0, || Ok("node".into()));
                let _ = registered.send(registry);
            });
            let registry = registration.recv_timeout(timeout);
            let before_handshake = registry
                .as_ref()
                .ok()
                .map(|r| r.snapshot(&desired, &fixture.0));
            std::fs::write(fixture.0.join("release"), "").unwrap();
            assert_eq!(
                before_handshake.expect("cold startup blocked behind the optional handshake")
                    ["services"][0]["status"],
                "starting"
            );
            registry.unwrap()
        });
        let deadline = Instant::now() + timeout;
        while registry.snapshot(&desired, &fixture.0)["services"][0]["status"] != "running" {
            assert!(
                Instant::now() < deadline,
                "the service did not publish its ready event"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
        registry.shutdown().unwrap();
        assert!(TcpStream::connect(fixture.address()).is_err());
    }

    #[test]
    fn withdrawing_a_starting_service_releases_its_child_and_preserves_rollback_ownership() {
        let fixture = Fixture::new(GATED_SERVER, false);
        let desired = fixture.source(true);
        let mut registry = ServicePlugins::default();
        registry.activate_with_node(&desired, &fixture.0, || Ok("node".into()));
        let deadline = Instant::now() + Duration::from_secs(3);
        while !fixture.0.join("address").is_file() {
            assert!(
                Instant::now() < deadline,
                "fixture did not bind its listener"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
        let address = fixture.address();
        let mut stopped = StoppedServices::default();
        registry.prepare(&[], &mut stopped).unwrap();
        assert!(
            Instant::now() < deadline,
            "stop blocked on the unfinished handshake"
        );
        assert!(registry.entries.is_empty() && TcpStream::connect(address).is_err());
        assert!(
            stopped.0[0].1,
            "a rejected settings transaction must be able to restore interrupted startup"
        );
    }

    #[test]
    fn service_lifecycle_starts_once_and_releases_on_disable_remove_shutdown() {
        let fixture = Fixture::new(SERVER, false);
        let mut registry = ServicePlugins::default();
        let mut changes = registry.subscribe();
        for removal in [false, true, false] {
            let desired = fixture.source(true);
            registry
                .activate_with_node(&desired, &fixture.0, || Ok("node".into()))
                .wait();
            assert!(
                changes.has_changed().unwrap(),
                "startup publishes a service change"
            );
            changes.borrow_and_update();
            let value = registry.snapshot(&desired, &fixture.0);
            assert_eq!(value["services"][0]["status"], "running", "{value}");
            let address = fixture.address();
            assert!(TcpStream::connect(address).is_ok());
            let starts = std::fs::read_to_string(fixture.0.join("starts")).unwrap();
            registry
                .activate_with_node(&desired, &fixture.0, || panic!("must not relaunch"))
                .wait();
            assert_eq!(
                std::fs::read_to_string(fixture.0.join("starts")).unwrap(),
                starts
            );
            changes.borrow_and_update();
            if starts.len() == 3 {
                registry.shutdown().unwrap();
            } else {
                registry
                    .prepare(
                        &if removal {
                            vec![]
                        } else {
                            fixture.source(false)
                        },
                        &mut StoppedServices::default(),
                    )
                    .unwrap();
            }
            assert!(
                changes.has_changed().unwrap(),
                "disable/remove/shutdown publishes a service change"
            );
            assert!(
                registry.entries.is_empty(),
                "successful stop joins and removes the supervisor"
            );
            assert!(
                TcpStream::connect(address).is_err(),
                "port must be released"
            );
        }
        assert!(registry
            .prepare(&fixture.source(true), &mut StoppedServices::default())
            .unwrap_err()
            .contains("shutting down"));
    }

    #[tokio::test]
    async fn service_exit_and_startup_errors_remain_visible_without_restart() {
        let fixture = Fixture::new(SERVER, false);
        let desired = fixture.source(true);
        let mut registry = ServicePlugins::default();
        let mut changes = registry.subscribe();
        registry
            .activate_with_node(&desired, &fixture.0, || Ok("node".into()))
            .wait();
        changes.borrow_and_update();
        let mut socket = TcpStream::connect(fixture.address()).unwrap();
        socket
            .write_all(b"GET /crash HTTP/1.1\r\nHost: localhost\r\n\r\n")
            .unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        let mut bytes = Vec::new();
        let _ = socket.read_to_end(&mut bytes);
        tokio::time::timeout(Duration::from_secs(3), changes.changed())
            .await
            .unwrap()
            .unwrap();
        // No inventory/status read has occurred since launch. Exit detection and
        // cleanup must already be complete before the first read after the event.
        let value = registry.snapshot(&desired, &fixture.0);
        assert_eq!(value["services"][0]["status"], "failed", "{value}");
        assert!(value["services"][0]["error"]
            .as_str()
            .unwrap()
            .contains('7'));
        assert!(!value["services"][0]["error"]
            .as_str()
            .unwrap()
            .contains("cleanup:"));
        assert!(value["services"][0]["baseUrl"].is_null());
        assert!(
            TcpStream::connect(fixture.address()).is_err(),
            "exit notification follows process cleanup"
        );
        registry
            .activate_with_node(&desired, &fixture.0, || panic!("no automatic restart"))
            .wait();
        assert_eq!(
            std::fs::read_to_string(fixture.0.join("starts")).unwrap(),
            "1"
        );
        registry
            .prepare(&fixture.source(false), &mut StoppedServices::default())
            .unwrap();
        std::fs::write(
            fixture.0.join("entry.cjs"),
            "process.stderr.write('fixture startup failure');process.exit(3)",
        )
        .unwrap();
        registry
            .activate_with_node(&desired, &fixture.0, || Ok("node".into()))
            .wait();
        let value = registry.snapshot(&desired, &fixture.0);
        assert_eq!(value["services"][0]["status"], "failed");
        assert!(value["services"][0]["error"]
            .as_str()
            .unwrap()
            .contains("startup line"));
        assert!(
            std::fs::read_to_string(fixture.0.join("service-plugins/sample/runtime.log"))
                .unwrap()
                .contains("fixture startup failure")
        );
    }

    #[test]
    fn service_manifest_rejects_escape_and_settings_reject_duplicate_ids() {
        let fixture = Fixture::new(SERVER, false);
        assert!(ServicePluginManifest::read(&fixture.0).is_ok());
        assert!(
            !fixture.0.join("starts").exists(),
            "inspection must not execute"
        );
        let path = fixture.0.join("achbit-service.json");
        let mut manifest: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        manifest["entry"] = json!("../entry.cjs");
        std::fs::write(&path, serde_json::to_vec(&manifest).unwrap()).unwrap();
        assert!(ServicePluginManifest::read(&fixture.0)
            .unwrap_err()
            .contains("relative file"));
        let mut duplicate = fixture.source(true);
        duplicate.extend(fixture.source(false));
        assert!(
            sources(&json!({"plugins.services":serde_json::to_string(&duplicate).unwrap()}))
                .is_err()
        );
        assert!(sources(&json!({"plugins.services":[]})).is_err());
        assert!(loopback_url("http://0.0.0.0:1234").is_err());
        assert!(loopback_url("http://127.0.0.1:1234/?token=secret").is_err());
    }

    #[test]
    fn service_debug_only_gate_matches_host_build() {
        let fixture = Fixture::new(SERVER, true);
        let desired = fixture.source(true);
        let mut registry = ServicePlugins::default();
        registry
            .activate_with_node(&desired, &fixture.0, || Ok("node".into()))
            .wait();
        let value = registry.snapshot(&desired, &fixture.0);
        assert_eq!(
            value["services"][0]["status"],
            if cfg!(feature = "debug-control") {
                "running"
            } else {
                "failed"
            }
        );
        if !cfg!(feature = "debug-control") {
            assert!(!fixture.0.join("starts").exists());
        }
    }
}
