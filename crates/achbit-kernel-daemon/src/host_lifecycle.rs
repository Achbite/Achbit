//! Physical Host lifetime. Session remains the sole owner of active work.
use crate::prelude::*;
use crate::{finish_host_shutdown, wait_for_host_shutdown, HostState};
use achbit_host_connection::HostStartGuard;
use axum::body::Body;
use std::convert::Infallible;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

#[derive(Default)]
struct Lifetime {
    data_root: PathBuf,
    persistent: bool,
    // Desktop residency survives a window, but unlike start-host does not veto GUI updates.
    desktop_resident: bool,
    admitted: bool,
    clients: usize,
    revision: u64,
    stopping: bool,
    // Retained until process exit, after publication and the data-root lease are gone.
    _shutdown_start_guard: Option<HostStartGuard>,
}

impl Lifetime {
    fn attach(&mut self, persistent: bool, desktop: bool) -> bool {
        if self.stopping {
            return false;
        }
        self.persistent |= persistent;
        self.desktop_resident |= desktop;
        self.admitted = true;
        self.clients += 1;
        self.revision += 1;
        true
    }

    fn detach(&mut self) {
        self.clients = self.clients.checked_sub(1).expect("registered Host client");
        self.revision += 1;
    }

    fn idle_revision(&self) -> Option<u64> {
        (!self.persistent
            && !self.desktop_resident
            && self.admitted
            && self.clients == 0
            && !self.stopping)
            .then_some(self.revision)
    }

    fn stop_if_idle(&mut self, revision: u64, active: bool) -> bool {
        if active || self.idle_revision() != Some(revision) {
            return false;
        }
        self.stopping = true;
        true
    }
}

static LIFETIME: OnceLock<Mutex<Lifetime>> = OnceLock::new();

pub(crate) fn configure_host_lifetime(data_root: &Path) -> Result<(), String> {
    let mode = std::env::var(achbit_host_connection::HOST_LIFETIME_ENV)
        .unwrap_or_else(|_| "persistent".into());
    let persistent = match mode.as_str() {
        "automatic" => false,
        "persistent" => true,
        _ => return Err("ACHBIT_HOST_LIFETIME must be automatic or persistent".into()),
    };
    LIFETIME
        .set(Mutex::new(Lifetime {
            data_root: data_root.to_owned(),
            persistent,
            ..Default::default()
        }))
        .map_err(|_| "Host lifetime already configured".into())
}

pub(crate) struct RegisteredClient;

// A submitted install outlives both its HTTP response and its requesting terminal.
pub(crate) fn attach_installation() -> Result<RegisteredClient, String> {
    let mut state = LIFETIME
        .get()
        .ok_or("Host is not ready")?
        .lock()
        .map_err(|e| e.to_string())?;
    if !state.attach(false, false) {
        return Err("Host is shutting down".into());
    }
    Ok(RegisteredClient)
}
impl Drop for RegisteredClient {
    fn drop(&mut self) {
        LIFETIME
            .get()
            .expect("Host lifetime configured")
            .lock()
            .expect("Host lifetime lock")
            .detach();
    }
}

#[derive(Deserialize)]
pub(crate) struct ClientQuery {
    mode: String,
    #[serde(default)]
    desktop: bool,
}

pub(crate) async fn host_client(Query(query): Query<ClientQuery>) -> Response {
    let persistent = match query.mode.as_str() {
        "client" => false,
        "persistent" => true,
        _ => return StatusCode::BAD_REQUEST.into_response(),
    };
    if !LIFETIME
        .get()
        .expect("Host lifetime configured")
        .lock()
        .expect("Host lifetime lock")
        .attach(persistent, query.desktop)
    {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    }
    let client = RegisteredClient;
    let stream = async_stream::stream! {
        let _client = client;
        yield Ok::<_, Infallible>(bytes::Bytes::from_static(b"attached\n"));
        wait_for_host_shutdown().await;
    };
    Response::builder()
        .header("content-type", "application/octet-stream")
        .body(Body::from_stream(stream))
        .expect("Host client response")
}

pub(crate) async fn monitor_host_lifetime(state: HostState, data_root: PathBuf) {
    if let Err(error) = observe_host_lifetime(&state, &data_root).await {
        if !begin_host_shutdown() {
            return;
        }
        eprintln!("host_lifecycle_failed: {error}");
        // A dead Session cannot own more work. Release this Host's resources
        // before the next normal startup can acquire the data-root lease.
        finish_host_shutdown(state, false).await;
    }
}

pub(crate) fn can_prepare_update() -> bool {
    let state = LIFETIME
        .get()
        .expect("Host lifetime configured")
        .lock()
        .expect("Host lifetime lock");
    !state.stopping && !state.persistent && state.clients <= 1
}

pub(crate) fn begin_host_shutdown() -> bool {
    begin_shutdown(false).expect("unconditional shutdown")
}

// Check installation admission under the very lock used by attach_installation.
// A disconnected caller may still have an accepted job on a worker thread.
pub(crate) fn begin_shutdown(respect_installs: bool) -> Result<bool, String> {
    let Some(lifetime) = LIFETIME.get() else {
        return Ok(false);
    };
    let mut lifetime = lifetime.lock().expect("Host lifetime lock");
    if lifetime.stopping {
        return Ok(false);
    }
    if respect_installs && crate::managed_plugins::busy() {
        return Err(
            "A plugin operation is still active. Wait for it to finish or cancel it.".into(),
        );
    }
    // Keep new shells out until the listener, publication and owner lease are
    // all gone. Desktop startup rollback may itself hold admission while it
    // waits for our receipt, so an explicit quit must never wait on this lock.
    match HostStartGuard::try_acquire(&lifetime.data_root) {
        Ok(guard) => lifetime._shutdown_start_guard = guard,
        Err(error) => eprintln!("host_shutdown_start_guard_failed: {error}"),
    }
    lifetime.stopping = true;
    Ok(true)
}

async fn observe_host_lifetime(state: &HostState, data_root: &Path) -> Result<(), String> {
    loop {
        tokio::time::sleep(Duration::from_millis(250)).await;
        if LIFETIME
            .get()
            .expect("Host lifetime configured")
            .lock()
            .expect("Host lifetime lock")
            .stopping
        {
            return Ok(());
        }
        let services = match state.execution.current() {
            Some(Ok(services)) => Some(services),
            // No Session can own work yet. Client leases still own Host lifetime.
            None | Some(Err(_)) => None,
        };
        if let Some(services) = &services {
            let service = services.session_service.clone();
            tokio::task::spawn_blocking(move || service.check_ready())
                .await
                .map_err(|error| error.to_string())?
                .map_err(|error| format!("{}: {}", error.code, error.message))?;
        }
        let revision = LIFETIME
            .get()
            .expect("Host lifetime configured")
            .lock()
            .expect("Host lifetime lock")
            .idle_revision();
        let Some(revision) = revision else {
            continue;
        };
        let active = if let Some(services) = services {
            let service = services.session_service;
            let result =
                tokio::task::spawn_blocking(move || service.request("activity", json!({}))).await;
            let active = match result {
                Ok(Ok(value)) => match value.get("active").and_then(Value::as_bool) {
                    Some(active) => active,
                    None => {
                        return Err("host_lifecycle_activity_invalid".into());
                    }
                },
                error => {
                    return Err(format!("host_lifecycle_activity_failed: {error:?}"));
                }
            };
            active
        } else {
            false
        };
        if active {
            continue;
        }
        // A shell holds this same lock through discovery, health and its client
        // lease. Either it attaches before we recheck idle, or waits until this
        // Host has exited; it cannot observe a half-disposed Session Service.
        let Some(start_guard) =
            HostStartGuard::try_acquire(data_root).map_err(|error| error.to_string())?
        else {
            continue;
        };
        let stopping = {
            let mut lifetime = LIFETIME
                .get()
                .expect("Host lifetime configured")
                .lock()
                .expect("Host lifetime lock");
            if lifetime.stop_if_idle(revision, active) {
                lifetime._shutdown_start_guard = Some(start_guard);
                true
            } else {
                false
            }
        };
        if stopping {
            // Passive HTTP observers do not own Host lifetime. Release owned
            // processes before graceful HTTP draining can wait on those observers.
            finish_host_shutdown(state.clone(), false).await;
            return Ok(());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn client_socket_drop_releases_only_that_registered_client() {
        let state = LIFETIME.get_or_init(|| Mutex::new(Lifetime::default()));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let server = tokio::spawn(async move {
            axum::serve(
                listener,
                Router::new().route("/api/host/client", get(host_client)),
            )
            .await
            .unwrap();
        });
        let connect = |url: String| {
            tokio::task::spawn_blocking(move || {
                achbit_host_connection::HostClientLease::connect(
                    &url,
                    &format!("achost_{}", "a".repeat(64)),
                    false,
                )
                .unwrap()
            })
        };
        let first = connect(url.clone()).await.unwrap();
        let second = connect(url).await.unwrap();
        assert_eq!(state.lock().unwrap().clients, 2);
        drop(first);
        tokio::time::timeout(Duration::from_secs(2), async {
            while state.lock().unwrap().clients != 1 {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        assert_eq!(state.lock().unwrap().idle_revision(), None);
        drop(second);
        tokio::time::timeout(Duration::from_secs(2), async {
            while state.lock().unwrap().clients != 0 {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        assert!(state.lock().unwrap().idle_revision().is_some());
        server.abort();
        let _ = server.await;
    }

    #[test]
    fn automatic_host_waits_for_clients_and_background_work() {
        let mut state = Lifetime::default();
        assert_eq!(state.idle_revision(), None);
        assert!(state.attach(false, false));
        assert!(state.attach(false, false));
        state.detach();
        assert_eq!(state.idle_revision(), None);
        state.detach();
        let revision = state.idle_revision().unwrap();
        assert!(!state.stop_if_idle(revision, true));
        assert!(state.stop_if_idle(revision, false));
        assert!(!state.attach(false, false));
    }

    #[test]
    fn desktop_residency_outlives_its_window_without_marking_an_explicit_service() {
        let mut state = Lifetime::default();
        assert!(state.attach(false, false)); // CLI-started Host is initially automatic.
        state.detach();
        assert!(state.idle_revision().is_some());
        assert!(state.attach(false, true)); // Local desktop joins the same Host.
        state.detach();
        assert!(state.idle_revision().is_none());
        assert!(
            !state.persistent,
            "desktop residency must not disable automatic desktop updates"
        );
        assert!(state.attach(false, false));
        state.detach();
        assert!(state.idle_revision().is_none());
    }

    #[test]
    fn reconnect_and_explicit_service_prevent_idle_shutdown() {
        let mut state = Lifetime::default();
        state.attach(false, false);
        state.detach();
        let revision = state.idle_revision().unwrap();
        state.attach(false, false);
        state.detach();
        assert!(!state.stop_if_idle(revision, false));
        state.attach(true, false);
        state.detach();
        assert_eq!(state.idle_revision(), None);
    }
}
