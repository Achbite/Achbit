//! Native control of the exact local Host verified by this GUI. Never resolve a new
//! Host from the data directory when carrying out a previously confirmed action.
use super::{HostApiEnvelope, HostProcessGroup};
use achbit_host_connection::installation::wait_for_process_exit;
use achbit_host_connection::loopback_http::request_loopback_json_until;
use achbit_host_connection::{attached_process::AttachedHostProcess, LocalHostConnection};
use achbit_kernel_abi::{
    HostProcessIdentity, HostQuitStatus, HostShutdownReceipt, HOST_SHELL_TOKEN_HEADER,
};
use serde::Serialize;
use serde_json::{json, Value};
use std::time::{Duration, Instant};
use tauri::{AppHandle, Manager};

pub(super) struct QuitCandidate {
    connection: LocalHostConnection,
    process: AttachedHostProcess,
}

#[derive(Clone)]
pub(super) struct Host {
    generation: u64,
    host: String,
    port: String,
    token: String,
    pub(super) identity: HostProcessIdentity,
}
impl Host {
    fn quit_id(&self) -> String {
        format!(
            "{}:{}:{}",
            self.identity.instance_id, self.identity.pid, self.generation
        )
    }

    fn prepare_force_quit<'a>(
        &self,
        process: Option<&'a AttachedHostProcess>,
        deadline: Instant,
    ) -> std::io::Result<achbit_host_connection::PreparedForceQuit<'a>> {
        let process = process
            .ok_or_else(|| std::io::Error::other("Original Host OS identity unavailable"))?;
        LocalHostConnection::new(self.identity.clone(), self.token.clone())?
            .prepare_force_quit_until(&super::runtime_locations().user.data_dir, process, deadline)
    }

    fn post(&self, path: &str, body: Value, timeout: Duration) -> Result<Value, String> {
        let body = body.to_string();
        let request = format!("POST {path} HTTP/1.1\r\nHost: {}:{}\r\n{}: {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}", self.host, self.port, HOST_SHELL_TOKEN_HEADER, self.token, body.len(), body);
        let reply: HostApiEnvelope<Value> =
            request_loopback_json_until(&self.host, &self.port, &request, Instant::now() + timeout)
                .map_err(|e| e.to_string())?;
        reply.into_data().map_err(|e| e.to_string())
    }

    pub(super) fn request(
        &self,
        action: &str,
        token: Option<u64>,
        manual: bool,
        confirmed: bool,
    ) -> Result<Value, String> {
        self.post("/api/host/update", json!({"action":action,"token":token,"expectedIdentity":self.identity,"manual":manual,"confirmed":confirmed}), Duration::from_secs(45))
    }
}
pub(super) fn local_host(app: &AppHandle) -> Result<Option<Host>, String> {
    let processes = app.state::<HostProcessGroup>();
    let state = processes
        .state
        .lock()
        .map_err(|_| "Host process lock poisoned")?;
    if state.active_startups > 0 || state.shutting_down {
        return Err("Host startup or shutdown is in progress".into());
    }
    Ok(state.attached_host())
}

impl super::HostProcessState {
    fn attached_host(&self) -> Option<Host> {
        self.children.as_ref().map(|children| Host {
            generation: self.startup_generation,
            host: children.daemon_host.clone(),
            port: children.daemon_port.clone(),
            token: children.daemon_token.clone(),
            identity: children.daemon_identity.clone(),
        })
    }

    // Failure before attachment grants no update or ordinary client privileges.
    fn quit_host(&self) -> Option<Host> {
        self.attached_host().or_else(|| {
            let connection = &self.quit_candidate.as_ref()?.connection;
            let address = connection.address().ok()?;
            Some(Host {
                generation: self.startup_generation,
                host: address.ip().to_string(),
                port: address.port().to_string(),
                token: connection.shell_token().to_string(),
                identity: connection.identity.clone(),
            })
        })
    }
}

impl HostProcessGroup {
    pub(super) fn remember_for_quit(
        &self,
        root: &std::path::Path,
        connection: &LocalHostConnection,
        deadline: Instant,
    ) {
        let deadline = deadline.min(Instant::now() + Duration::from_millis(750));
        match connection.pin_for_quit_until(root, deadline) {
            Ok(process) => {
                let mut state = self
                    .state
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                if !state.shutting_down {
                    state.quit_candidate = Some(QuitCandidate {
                        connection: connection.clone(),
                        process,
                    });
                }
            }
            Err(error) => eprintln!("quit_host_verification_unavailable: {error}"),
        }
    }

    // The GUI shutdown action must remain reachable while another native call
    // is winding down. A busy registry permits closing only this desktop.
    fn quit_state(&self) -> Option<std::sync::MutexGuard<'_, super::HostProcessState>> {
        let deadline = Instant::now() + Duration::from_millis(200);
        loop {
            match self.state.try_lock() {
                Ok(state) => return Some(state),
                Err(std::sync::TryLockError::Poisoned(error)) => return Some(error.into_inner()),
                Err(std::sync::TryLockError::WouldBlock) if Instant::now() >= deadline => {
                    return None
                }
                Err(std::sync::TryLockError::WouldBlock) => {
                    std::thread::sleep(Duration::from_millis(5))
                }
            }
        }
    }

    fn finish_quit(&self, id: &str, force: bool) -> Result<(), String> {
        let Some(mut state) = self.quit_state() else {
            return if force && id == desktop_id() {
                exit_desktop()
            } else {
                Err("Desktop process registry is busy".into())
            };
        };
        let host = state.quit_host();
        if state.shutting_down
            || host.as_ref().map(Host::quit_id).unwrap_or_else(desktop_id) != id
            || (host.is_some() && state.active_startups != 0)
        {
            return Err("quit_host_changed".into());
        }
        state.shutting_down = true;
        let mut children = state.children.take();
        let candidate = state.quit_candidate.take();
        let deadline = Instant::now() + Duration::from_secs(5);
        if let Some(host) = host.filter(|_| force) {
            drop(state);
            let (proxy, process) = match children.as_mut() {
                Some(c) => (
                    Some(&mut c.proxy),
                    c.client_lease
                        .as_ref()
                        .and_then(|lease| lease.desktop_process.as_ref()),
                ),
                None => (None, candidate.as_ref().map(|c| &c.process)),
            };
            let result = host.prepare_force_quit(process, deadline);
            match result {
                Ok(target) => {
                    arm_desktop_exit();
                    std::thread::scope(|scope| {
                        if let Some(proxy) = proxy {
                            scope.spawn(move || stop_proxy(proxy, deadline));
                        }
                        if let Err(error) = target.terminate_until(deadline) {
                            eprintln!("quit_host_exit_unconfirmed: {id}: {error}");
                        }
                    });
                    return Ok(());
                }
                Err(error) => {
                    // Refuse a stale confirmation without dropping the live desktop.
                    state = self
                        .state
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                    state.shutting_down = false;
                    state.children = children;
                    state.quit_candidate = candidate;
                    return Err(format!("quit_host_exit_unconfirmed: {error}"));
                }
            }
        }
        // A verified explicit quit now owns this GUI and its private proxy.
        // Bound the GUI even if a driver or a native exit callback itself blocks.
        arm_desktop_exit();
        let Some(mut children) = children else {
            while state.active_startups > 0 {
                let left = deadline.saturating_duration_since(Instant::now());
                if left.is_zero() {
                    eprintln!("quit_host_unconfirmed: local startup rollback timed out");
                    break;
                }
                state = self
                    .startup_idle
                    .wait_timeout(state, left)
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .0;
            }
            return Ok(());
        };
        drop(state);
        stop_proxy(&mut children.proxy, deadline);
        Ok(())
    }
}

fn stop_proxy(proxy: &mut super::OwnedHostProcess, deadline: Instant) {
    if let Err(error) =
        achbit_host_connection::process::terminate_owned_process_tree_until(proxy, deadline)
    {
        eprintln!("quit_proxy_exit_unconfirmed: {error}");
    }
}

fn desktop_id() -> String {
    format!("desktop:{}", std::process::id())
}

fn exit_desktop() -> ! {
    #[cfg(unix)]
    unsafe {
        libc::_exit(0);
    }
    #[cfg(windows)]
    unsafe {
        use windows_sys::Win32::System::Threading::{GetCurrentProcess, TerminateProcess};
        TerminateProcess(GetCurrentProcess(), 0);
        std::process::exit(0);
    }
}

fn arm_desktop_exit() {
    if let Err(error) = std::thread::Builder::new()
        .name("achbit-gui-quit".into())
        .spawn(|| {
            std::thread::sleep(Duration::from_secs(7));
            eprintln!("quit_desktop_timeout: native exit has not completed; ending this GUI");
            exit_desktop();
        })
    {
        eprintln!("quit_desktop_watchdog_unavailable: {error}");
    }
}

#[derive(Debug, Serialize)]
#[serde(
    tag = "status",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub(super) enum QuitOutcome {
    ConfirmationRequired {
        host_id: String,
        active: bool,
        desktop_only: bool,
        #[serde(skip_serializing_if = "Option::is_none")]
        force_reason: Option<String>,
    },
    Exiting,
}

// The idle fast path uses the existing atomic admission/activity barrier. Once
// confirmed, explicit shutdown drains even in-flight work without another idle veto.
fn quit_local_host(
    host: &Host,
    confirmation: Option<&str>,
    unsaved: bool,
) -> Result<QuitOutcome, String> {
    let id = host.quit_id();
    let ask = |active| QuitOutcome::ConfirmationRequired {
        host_id: id.clone(),
        active,
        desktop_only: false,
        force_reason: None,
    };
    // All desktop quit checks share a short deadline; a slow endpoint must
    // yield the user's force choice. Updater/CLI shutdown budgets stay separate.
    let deadline = Instant::now() + Duration::from_secs(if confirmation.is_some() { 8 } else { 3 });
    let remaining = || deadline.saturating_duration_since(Instant::now());
    let update = |action: &str, token: Option<u64>, manual: bool| {
        host.post(
        "/api/host/update",
        json!({"action":action, "token":token, "expectedIdentity":host.identity, "manual":manual, "confirmed":false}),
        remaining(),
    )
    };
    if confirmation.is_none() {
        let status: HostQuitStatus = serde_json::from_value(update("quitStatus", None, false)?)
            .map_err(|error| error.to_string())?;
        match status {
            HostQuitStatus::InitializationFailed { code, message } => {
                eprintln!("{code}: {message}");
                // Nothing can be submitted to this failed runtime. Leave the decision (including
                // any unsaved edits) to the user and retain the original expected identity.
                return Ok(ask(false));
            }
            HostQuitStatus::Ready { active } if active || unsaved => return Ok(ask(active)),
            HostQuitStatus::Ready { .. } => {} // The atomic prepare still rechecks work below.
        }
    }
    let result = if confirmation.is_some() {
        host.post(
            "/api/host/shutdown?cancelActiveRuns=true",
            json!({"expectedIdentity":host.identity}),
            remaining(),
        )?
    } else {
        let prepared = update("prepare", None, true)?;
        match (prepared["prepared"].as_bool(), prepared["reason"].as_str()) {
            (Some(false), Some("tasks")) => return Ok(ask(true)),
            (Some(false), Some("requests")) => {
                let busy = update("status", None, false)?["active"]
                    .as_bool()
                    .ok_or("Invalid Host activity response")?;
                return Ok(ask(busy));
            }
            (Some(false), Some(reason)) => {
                return Err(format!("Host shutdown could not start: {reason}"))
            }
            (Some(true), _) => {}
            _ => return Err("Invalid Host shutdown preparation".into()),
        }
        let token = prepared["token"]
            .as_u64()
            .ok_or("Host shutdown preparation token is missing")?;
        update("commit", Some(token), true)?
    };
    let receipt: HostShutdownReceipt = serde_json::from_value(result).map_err(|e| e.to_string())?;
    if !receipt.accepts_shutdown_of(&host.identity) {
        return Err("The Host shutdown receipt did not match the requested instance".into());
    }
    wait_for_process_exit(host.identity.pid, remaining()).map_err(|e| e.to_string())?;
    if !receipt.cleanup_complete {
        // An incomplete cleanup is not a live Host. Preserve the failure, but don't
        // strand the user in a disconnected window after an explicit Quit.
        eprintln!(
            "quit_host_cleanup_incomplete: {}",
            host.identity.instance_id
        );
    }
    Ok(QuitOutcome::Exiting)
}

#[tauri::command]
pub(super) async fn achbit_quit(
    app: AppHandle,
    confirm_host_id: Option<String>,
    has_unsaved_changes: bool,
    force: Option<bool>,
) -> Result<QuitOutcome, String> {
    if app.state::<super::LaunchTarget>().ssh.is_some()
        || super::env_truthy("ACHBIT_SHELL_CONNECT_ONLY")
    {
        return Err("Quit Achbit requires a local desktop Host".into());
    }
    let processes = app.state::<HostProcessGroup>();
    if force == Some(true) {
        let id = confirm_host_id.ok_or("Missing confirmation for this desktop")?;
        let handle = app.clone();
        tauri::async_runtime::spawn_blocking(move || {
            handle.state::<HostProcessGroup>().finish_quit(&id, true)
        })
        .await
        .map_err(|e| e.to_string())??;
        eprintln!("quit_forced: ending this desktop; task cleanup is unconfirmed");
        exit_desktop();
    }
    let Some(host) = processes.quit_state().map(|state| state.quit_host()) else {
        return Ok(QuitOutcome::ConfirmationRequired {
            host_id: desktop_id(),
            active: false,
            desktop_only: true,
            force_reason: Some("Desktop process registry is busy".into()),
        });
    };
    let id = host.as_ref().map(Host::quit_id).unwrap_or_else(desktop_id);
    if confirm_host_id
        .as_ref()
        .is_some_and(|selected| selected != &id)
    {
        return Err("quit_host_changed".into());
    }
    let Some(host) = host else {
        return Ok(QuitOutcome::ConfirmationRequired {
            host_id: id,
            active: false,
            desktop_only: true,
            force_reason: Some("No local Host is attached".into()),
        });
    };
    let outcome = tauri::async_runtime::spawn_blocking(move || {
        quit_local_host(&host, confirm_host_id.as_deref(), has_unsaved_changes)
    })
    .await
    .map_err(|e| e.to_string())?;
    match outcome {
        Ok(QuitOutcome::Exiting) => {
            // Reap the private proxy before asking Tauri to run ordinary exit
            // callbacks. A blocked native callback must not keep the GUI alive
            // after this explicit quit has already stopped the selected Host.
            let handle = app.clone();
            tauri::async_runtime::spawn_blocking(move || {
                handle.state::<HostProcessGroup>().finish_quit(&id, false)
            })
            .await
            .map_err(|e| e.to_string())??;
            app.exit(0);
            Ok(QuitOutcome::Exiting)
        }
        Ok(outcome) => Ok(outcome),
        Err(reason) => Ok(QuitOutcome::ConfirmationRequired {
            host_id: id,
            active: false,
            desktop_only: false,
            force_reason: Some(reason),
        }),
    }
}
