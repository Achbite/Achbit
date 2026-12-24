//! Native product updates. Session remains the authority for task activity.
mod download;
mod feed;
#[cfg(any(target_os = "macos", all(test, unix)))]
mod macos;

use super::{host_control::local_host, runtime_locations, HostProcessGroup};
use achbit_host_connection::installation::{wait_for_process_exit, Installation};
use achbit_kernel_abi::HostShutdownReceipt;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::{
    collections::BTreeMap,
    io::Write,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        Arc, Mutex,
    },
    time::{Duration, Instant},
};
use tauri::{AppHandle, Emitter, Manager, State};
use tauri_plugin_updater::{Update, UpdaterExt};
use tokio::sync::{oneshot, Notify};

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Status {
    phase: String,
    current_version: String,
    version: Option<String>,
    downloaded: u64,
    total: Option<u64>,
    reason: Option<String>,
    error: Option<String>,
}

#[derive(Serialize, Deserialize)]
struct Restart {
    version: String,
    // Updaters predating release notices only saved the target version.
    #[serde(default)]
    show_release_highlights: Option<bool>,
    storage: BTreeMap<String, String>,
    error: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Preparation {
    storage: BTreeMap<String, String>,
    confirmed: bool,
}
type Reply = Option<Preparation>;
pub struct ProductUpdates {
    local_restart: Option<PathBuf>,
    status: Mutex<Status>,
    preparation: Mutex<Option<(u64, oneshot::Sender<Reply>)>>,
    sequence: AtomicU64,
    wake: Notify,
    installation: Installation,
    enabled: AtomicBool,
    automatic: AtomicBool,
    check_requested: AtomicBool,
    install_requested: AtomicBool,
}

fn restart_path() -> PathBuf {
    runtime_locations()
        .user
        .data_dir
        .join("gui-update-restart.json")
}

impl ProductUpdates {
    fn publish(&self, app: &AppHandle, phase: &str, reason: Option<&str>, error: Option<String>) {
        let mut status = self.status.lock().expect("Product update status");
        if status.phase != phase || status.reason.as_deref() != reason || error.is_some() {
            eprintln!(
                "[product-update] phase={phase} version={:?} reason={reason:?} error={error:?}",
                status.version
            );
        }
        status.phase = phase.into();
        status.reason = reason.map(str::to_owned);
        status.error = error;
        let _ = app.emit("achbit:product-update", status.clone());
    }
}

pub fn start(app: &AppHandle) -> Result<(), Box<dyn std::error::Error>> {
    let installation = Installation::current()?;
    // Only the local window owns the restart draft, including when updates are disabled.
    let local_restart = app
        .state::<super::LaunchTarget>()
        .ssh
        .is_none()
        .then(restart_path);
    let enabled = installation.root().is_some()
        && local_restart.is_some()
        && !super::env_truthy("ACHBIT_SHELL_CONNECT_ONLY")
        && (!cfg!(target_os = "linux") || std::env::var_os("APPIMAGE").is_some());
    #[cfg(feature = "debug-control")]
    let enabled = enabled && std::env::var_os("ACHBIT_DEBUG_UPDATE_URL").is_some();
    let current_version = app.package_info().version.to_string();
    let mut status = Status {
        phase: if enabled { "idle" } else { "disabled" }.into(),
        current_version: current_version.clone(),
        version: None,
        downloaded: 0,
        total: None,
        reason: None,
        error: None,
    };
    if let Some(restart) = read_restart(local_restart.as_deref())? {
        status.version = Some(restart.version.clone());
        status.error = restart.error.or_else(|| {
            (restart.version != current_version).then(|| {
                format!(
                    "Expected version {}, started {current_version}",
                    restart.version
                )
            })
        });
        status.phase = if status.error.is_some() {
            "error"
        } else {
            "updated"
        }
        .into();
    }
    let failed_restart = status.error.is_some();
    app.manage(ProductUpdates {
        local_restart,
        status: Mutex::new(status),
        installation,
        preparation: Mutex::new(None),
        sequence: AtomicU64::new(0),
        wake: Notify::new(),
        enabled: AtomicBool::new(enabled),
        // The GUI supplies the saved preference after loading user settings.
        automatic: AtomicBool::new(false),
        check_requested: AtomicBool::new(false),
        install_requested: AtomicBool::new(false),
    });
    if enabled {
        let app = app.clone();
        tauri::async_runtime::spawn(async move {
            let updates = app.state::<ProductUpdates>();
            let mut automatic_retry = !failed_restart;
            let mut next_check = Instant::now() + Duration::from_secs(5);
            loop {
                let manual = updates.check_requested.swap(false, Ordering::SeqCst);
                automatic_retry |= manual;
                let automatic = updates.enabled.load(Ordering::SeqCst)
                    && automatic_retry
                    && updates.automatic.load(Ordering::SeqCst);
                if updates.enabled.load(Ordering::SeqCst)
                    && (manual || (automatic && Instant::now() >= next_check))
                {
                    if let Err(error) = check(&app, manual).await {
                        updates.publish(&app, "error", None, Some(error));
                    }
                    next_check = Instant::now() + Duration::from_secs(30 * 60);
                    continue;
                }
                if automatic {
                    let _ = tokio::time::timeout(
                        next_check.saturating_duration_since(Instant::now()),
                        updates.wake.notified(),
                    )
                    .await;
                } else {
                    updates.wake.notified().await;
                }
            }
        });
    }
    Ok(())
}

#[tauri::command]
pub fn achbit_update_status(updates: State<'_, ProductUpdates>) -> Status {
    updates
        .status
        .lock()
        .expect("Product update status")
        .clone()
}
#[tauri::command]
pub fn achbit_update_check(updates: State<'_, ProductUpdates>) -> Result<(), String> {
    if !updates.enabled.load(Ordering::SeqCst) {
        return Err(updates
            .status
            .lock()
            .map_err(|_| "Product update status lock poisoned")?
            .error
            .clone()
            .unwrap_or_else(|| "Product updates are unavailable for this window".into()));
    }
    updates.check_requested.store(true, Ordering::SeqCst);
    updates.wake.notify_one();
    Ok(())
}
#[tauri::command]
pub fn achbit_update_configure(updates: State<'_, ProductUpdates>, enabled: bool) {
    updates.automatic.store(enabled, Ordering::SeqCst);
    updates.wake.notify_one();
}
#[tauri::command]
pub fn achbit_update_install(updates: State<'_, ProductUpdates>) -> Result<(), String> {
    let status = updates
        .status
        .lock()
        .map_err(|_| "Product update status lock poisoned")?;
    if !updates.enabled.load(Ordering::SeqCst) || status.phase != "waiting" {
        return Err("No downloaded update is ready to install".into());
    }
    updates.install_requested.store(true, Ordering::SeqCst);
    updates.wake.notify_one();
    Ok(())
}
#[tauri::command]
pub fn achbit_update_prepare_response(
    updates: State<'_, ProductUpdates>,
    nonce: u64,
    storage: Reply,
) -> Result<(), String> {
    if let Some(storage) = &storage {
        if storage.storage.keys().any(|key| {
            !(key.starts_with("achbit:composer:")
                || key.starts_with("achbit:reader:")
                || key == "achbit:interface-reload")
        }) {
            return Err("Update snapshot contains unsupported state".into());
        }
    }
    let mut pending = updates
        .preparation
        .lock()
        .map_err(|_| "Update preparation lock poisoned")?;
    resolve_preparation(&mut pending, nonce, storage)
}

fn resolve_preparation(
    pending: &mut Option<(u64, oneshot::Sender<Reply>)>,
    nonce: u64,
    storage: Reply,
) -> Result<(), String> {
    if pending.as_ref().map(|(expected, _)| *expected) != Some(nonce) {
        return Err("Update preparation expired or does not match".into());
    }
    let (_, reply) = pending.take().expect("Matching preparation");
    reply
        .send(storage)
        .map_err(|_| "Update preparation is no longer waiting".into())
}

fn read_restart(path: Option<&Path>) -> Result<Option<Restart>, String> {
    let Some(path) = path else { return Ok(None) };
    match std::fs::read(path) {
        Ok(bytes) => serde_json::from_slice(&bytes)
            .map(Some)
            .map_err(|error| error.to_string()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.to_string()),
    }
}

#[tauri::command]
pub fn achbit_update_restore(
    updates: State<'_, ProductUpdates>,
) -> Result<Option<BTreeMap<String, String>>, String> {
    Ok(read_restart(updates.local_restart.as_deref())?.map(|restart| restart.storage))
}

#[tauri::command]
pub fn achbit_update_restored(
    app: AppHandle,
    updates: State<'_, ProductUpdates>,
) -> Result<Option<String>, String> {
    let Some(path) = updates.local_restart.as_deref() else {
        return Ok(None);
    };
    consume_restart(path, &app.package_info().version.to_string())
}

fn consume_restart(path: &Path, current: &str) -> Result<Option<String>, String> {
    // Separate WebViews and processes can acknowledge the same restored snapshot.
    // Keep the lock inode stable while the receipt itself is consumed.
    let lock = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(path.with_extension("lock"))
        .map_err(|error| error.to_string())?;
    fs2::FileExt::lock_exclusive(&lock).map_err(|error| error.to_string())?;
    let Some(restart) = read_restart(Some(path))? else {
        return Ok(None);
    };
    match std::fs::remove_file(path) {
        Ok(()) => Ok((restart.error.is_none()
            && restart.version == current
            && restart.show_release_highlights.unwrap_or(true))
        .then_some(restart.version)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.to_string()),
    }
}

fn update_error(stage: &str, error: tauri_plugin_updater::Error) -> String {
    let mut heading = stage.to_owned();
    let error = match error {
        tauri_plugin_updater::Error::Reqwest(request) => {
            if let Some(url) = request.url() {
                heading.push_str(&format!(" ({})", url.origin().ascii_serialization()));
            }
            // Redirect targets can contain signed queries and private path segments.
            tauri_plugin_updater::Error::Reqwest(request.without_url())
        }
        other => other,
    };
    let mut details = vec![heading];
    let mut cause: Option<&dyn std::error::Error> = Some(&error);
    while let Some(error) = cause {
        let mut message = error.to_string();
        if message.contains("://") {
            message = message
                .split_whitespace()
                .map(|word| if word.contains("://") { "[URL]" } else { word })
                .collect::<Vec<_>>()
                .join(" ");
        }
        if details.last() != Some(&message) {
            details.push(message);
        }
        cause = error.source();
    }
    details.join(": ")
}

async fn check(app: &AppHandle, manual_check: bool) -> Result<(), String> {
    let state = app.state::<ProductUpdates>();
    state.publish(app, "checking", None, None);
    let builder = download::with_idle_timeout(
        app.updater_builder().timeout(feed::ATTEMPT_TIMEOUT),
        download::IDLE_TIMEOUT,
    );
    #[cfg(feature = "debug-control")]
    let builder = {
        let url = std::env::var("ACHBIT_DEBUG_UPDATE_URL").map_err(|error| error.to_string())?;
        let endpoint = url
            .parse::<tauri::Url>()
            .map_err(|error| error.to_string())?;
        if !matches!(
            endpoint.host_str(),
            Some("127.0.0.1" | "localhost" | "[::1]" | "::1")
        ) {
            return Err("Debug update feed must use loopback".into());
        }
        builder
            .endpoints(vec![endpoint])
            .map_err(|error| error.to_string())?
            .no_proxy()
    };
    #[cfg(windows)]
    let builder = {
        // The standard updater launches NSIS and exits this process.
        let handle = app.clone();
        let builder = builder.on_before_exit(move || {
            handle.state::<HostProcessGroup>().detach();
            if let Some(browser) = handle.try_state::<super::native_browser::NativeBrowser>() {
                browser.stop();
            }
            handle.cleanup_before_exit();
        });
        let root = state
            .installation
            .root()
            .ok_or("Installation directory is unavailable")?;
        builder.installer_arg(format!("/D={}", root.display()))
    };
    let updater = builder.build().map_err(|error| error.to_string())?;
    let Some(update) = feed::check(&updater, || {
        manual_check || state.automatic.load(Ordering::SeqCst)
    })
    .await
    .map_err(|error| update_error("Check for updates", error))?
    else {
        state.publish(app, "current", None, None);
        return Ok(());
    };
    let mut last_progress = None;
    let bytes = download::fetch(
        &update,
        || manual_check || state.automatic.load(Ordering::SeqCst),
        |progress| {
            let mut status = state.status.lock().expect("Product update status");
            match progress {
                download::Progress::Started => {
                    status.version = Some(update.version.clone());
                    status.downloaded = 0;
                    status.total = None;
                    drop(status);
                    last_progress = None;
                    state.publish(app, "downloading", None, None);
                    return;
                }
                download::Progress::Chunk { length, total } => {
                    status.downloaded += length as u64;
                    status.total = total;
                }
            }
            let now = Instant::now();
            if last_progress
                .is_none_or(|previous| now.duration_since(previous) >= Duration::from_millis(500))
            {
                let _ = app.emit("achbit:product-update", status.clone());
                last_progress = Some(now);
            }
        },
    )
    .await
    .map_err(|error| update_error("Download update", error))?;
    let bytes = Arc::new(bytes);
    state.publish(app, "waiting", None, None);
    let mut confirmed = false;
    loop {
        if !state.automatic.load(Ordering::SeqCst)
            && !state.install_requested.load(Ordering::SeqCst)
        {
            state.wake.notified().await;
            continue;
        }
        let _owner = match state.installation.update_owner() {
            Ok(owner) => owner,
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                state.publish(app, "waiting", Some("clients"), None);
                tokio::time::sleep(Duration::from_secs(10)).await;
                continue;
            }
            Err(error) => return Err(error.to_string()),
        };
        let nonce = state.sequence.fetch_add(1, Ordering::SeqCst) + 1;
        let manual = state.install_requested.swap(false, Ordering::SeqCst);
        #[cfg(any(windows, target_os = "macos"))]
        let (pet_hold, pet_draft) = crate::desktop_pet::quick::hold_for_update(app, manual).await?;
        #[cfg(not(any(windows, target_os = "macos")))]
        let pet_draft = false;
        if pet_draft && !manual {
            state.publish(app, "waiting", Some("interface"), None);
            let _ = tokio::time::timeout(Duration::from_secs(10), state.wake.notified()).await;
            continue;
        }
        let (send, receive) = oneshot::channel();
        *state
            .preparation
            .lock()
            .map_err(|_| "Update preparation lock poisoned")? = Some((nonce, send));
        app.emit(
            "achbit:update-prepare",
            json!({ "nonce": nonce, "manual": manual, "petDraft": pet_draft, "busy": if manual && !confirmed {
                let host = local_host(app)?.ok_or("Local update Host is unavailable")?;
                tauri::async_runtime::spawn_blocking(move || host.request("status", None, false, false))
                    .await.map_err(|error| error.to_string())??["active"].as_bool().ok_or("Invalid Host update activity")?
            } else { false } }),
        )
        .map_err(|error| error.to_string())?;
        let reply = if manual {
            receive.await.ok()
        } else {
            tokio::time::timeout(Duration::from_secs(5), receive)
                .await
                .ok()
                .and_then(Result::ok)
        };
        state
            .preparation
            .lock()
            .map_err(|_| "Update preparation lock poisoned")?
            .take();
        if let Some(Some(mut preparation)) = reply {
            confirmed |= preparation.confirmed;
            preparation.confirmed = confirmed;
            if !manual && !state.automatic.load(Ordering::SeqCst) {
                let _ = app.emit("achbit:update-resume", ());
                continue;
            }
            state.publish(app, "preparing", None, None);
            let handle = app.clone();
            let update = update.clone();
            let bytes = bytes.clone();
            match tauri::async_runtime::spawn_blocking(move || {
                install(&handle, &update, &bytes, preparation, manual)
            })
            .await
            .map_err(|error| error.to_string())??
            {
                InstallOutcome::Installed => app.restart(),
                InstallOutcome::Blocked(reason) => {
                    if manual {
                        state.install_requested.store(true, Ordering::SeqCst);
                    }
                    state.publish(app, "waiting", Some(&reason), None);
                }
            }
        } else {
            confirmed = false;
            state.publish(app, "waiting", Some("interface"), None);
        }
        #[cfg(any(windows, target_os = "macos"))]
        drop(pet_hold);
        let _ = app.emit("achbit:update-resume", ());
        let _ = tokio::time::timeout(Duration::from_secs(10), state.wake.notified()).await;
    }
}

fn save_restart(restart: &Restart) -> Result<(), String> {
    let mut file = tempfile::NamedTempFile::new_in(&runtime_locations().user.data_dir)
        .map_err(|error| error.to_string())?;
    serde_json::to_writer(&mut file, restart).map_err(|error| error.to_string())?;
    file.flush()
        .and_then(|_| file.as_file().sync_all())
        .map_err(|error| error.to_string())?;
    file.persist(restart_path())
        .map_err(|error| error.to_string())?;
    Ok(())
}

enum InstallOutcome {
    Installed,
    Blocked(String),
}

fn install(
    app: &AppHandle,
    update: &Update,
    bytes: &[u8],
    preparation: Preparation,
    manual: bool,
) -> Result<InstallOutcome, String> {
    let state = app.state::<ProductUpdates>();
    let Some(host) = local_host(app)? else {
        return Ok(InstallOutcome::Blocked("clients".into()));
    };
    let reply = host.request("prepare", None, manual, preparation.confirmed)?;
    if reply["prepared"] != true {
        let reason = reply["reason"]
            .as_str()
            .ok_or("Host update reason is missing")?;
        return Ok(InstallOutcome::Blocked(reason.into()));
    }
    let token = Some(
        reply["token"]
            .as_u64()
            .ok_or("Host update token is missing")?,
    );
    let mut committed = false;
    let mut can_restart = true;
    let mut restart = Restart {
        version: update.version.clone(),
        show_release_highlights: Some(
            update
                .raw_json
                .pointer("/announcement/type")
                .and_then(|kind| kind.as_str())
                == Some("whats-new"),
        ),
        storage: preparation.storage,
        error: None,
    };
    let result = (|| -> Result<InstallOutcome, String> {
        state
            .installation
            .release()
            .map_err(|error| error.to_string())?;
        let mut exclusive = if manual {
            None
        } else {
            Some(match state.installation.exclusive() {
                Ok(exclusive) => exclusive,
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    return Ok(InstallOutcome::Blocked("clients".into()));
                }
                Err(error) => return Err(error.to_string()),
            })
        };
        save_restart(&restart)?;
        committed = true;
        let receipt: HostShutdownReceipt =
            serde_json::from_value(host.request("commit", token, manual, false)?)
                .map_err(|error| error.to_string())?;
        wait_for_process_exit(host.identity.pid, Duration::from_secs(30))
            .map_err(|error| error.to_string())?;
        if !receipt.confirms_shutdown_of(&host.identity) {
            return Err("Host cleanup did not complete".into());
        }
        app.state::<HostProcessGroup>().detach();
        if manual {
            let deadline = Instant::now() + Duration::from_secs(30);
            loop {
                match state.installation.exclusive() {
                    Ok(lease) => {
                        exclusive = Some(lease);
                        break;
                    }
                    Err(error)
                        if error.kind() == std::io::ErrorKind::WouldBlock
                            && Instant::now() < deadline =>
                    {
                        std::thread::sleep(Duration::from_millis(100))
                    }
                    Err(error) => {
                        return Err(format!(
                            "Another running Achbit installation client has not exited: {error}"
                        ))
                    }
                }
            }
        }
        let _exclusive = exclusive;
        if let Some(browser) = app.try_state::<super::native_browser::NativeBrowser>() {
            browser.stop();
        }
        state.publish(app, "installing", None, None);
        #[cfg(target_os = "macos")]
        let replacement = macos::install(
            state
                .installation
                .root()
                .ok_or("Installation directory is unavailable")?,
            bytes,
        )
        .map_err(|failure| (failure.message, failure.can_restart));
        #[cfg(not(target_os = "macos"))]
        let replacement = update
            .install(bytes)
            .map_err(|error| (error.to_string(), true));
        if let Err((error, restart_allowed)) = replacement {
            can_restart = restart_allowed;
            return Err(error);
        }
        Ok(InstallOutcome::Installed)
    })();
    if !committed {
        let outcome = recover_preparation(
            result,
            || {
                state
                    .installation
                    .resume()
                    .map_err(|error| error.to_string())
            },
            || host.request("abort", token, false, false).map(|_| ()),
        );
        if outcome.is_err() {
            let _ = app.emit("achbit:update-resume", ());
        }
        return outcome;
    } else if let Err(error) = &result {
        restart.error = Some(error.clone());
        let mut failure = error.clone();
        if let Err(save_error) = save_restart(&restart) {
            failure.push_str(&format!(
                "; cannot save update recovery state: {save_error}"
            ));
            can_restart = false;
        }
        if can_restart {
            state.publish(app, "error", None, Some(failure));
            // The replacement either left the App untouched or restored it successfully.
            app.restart();
        }
        // Keep the recovery error visible; do not start another automatic update against
        // an installation that requires manual recovery. Keep the GUI open for the error.
        state.enabled.store(false, Ordering::SeqCst);
        if let Err(lease_error) = state.installation.resume() {
            failure.push_str(&format!(
                "; cannot resume installation lease: {lease_error}"
            ));
        }
        state.publish(app, "error", None, Some(failure.clone()));
        let _ = app.emit("achbit:update-resume", ());
        return Err(failure);
    }
    result
}

/// Resume the installation lease and release the Host preparation independently.
fn recover_preparation(
    result: Result<InstallOutcome, String>,
    resume: impl FnOnce() -> Result<(), String>,
    abort: impl FnOnce() -> Result<(), String>,
) -> Result<InstallOutcome, String> {
    let lease = resume();
    let host = abort();
    if lease.is_ok() && host.is_ok() {
        return result;
    }
    let mut reason = match result {
        Err(error) => error,
        Ok(InstallOutcome::Blocked(reason)) => format!("Update preparation blocked: {reason}"),
        Ok(InstallOutcome::Installed) => "Update preparation cleanup failed".into(),
    };
    if let Err(error) = lease {
        reason.push_str(&format!("; cannot resume installation lease: {error}"));
    }
    if let Err(error) = host {
        reason.push_str(&format!("; cannot abort Host update preparation: {error}"));
    }
    Err(reason)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_one_window_claims_a_successful_matching_release_including_legacy_receipts() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("restart.json");
        for flag in [None, Some(true), Some(false)] {
            let mut receipt = json!({"version": "0.8.1", "storage": {}, "error": null});
            if let Some(value) = flag {
                receipt["show_release_highlights"] = json!(value);
            }
            std::fs::write(&path, receipt.to_string()).unwrap();
            let barrier = std::sync::Barrier::new(2);
            let claims = std::thread::scope(|scope| {
                let first = scope.spawn(|| {
                    barrier.wait();
                    consume_restart(&path, "0.8.1").unwrap()
                });
                barrier.wait();
                let second = consume_restart(&path, "0.8.1").unwrap();
                [first.join().unwrap(), second]
            });
            let versions: Vec<_> = claims.into_iter().flatten().collect();
            if flag == Some(false) {
                assert!(versions.is_empty());
            } else {
                assert_eq!(versions, ["0.8.1"]);
            }
            assert_eq!(consume_restart(&path, "0.8.1").unwrap(), None);
        }
        for (version, error) in [("0.8.0", None), ("0.8.1", Some("install failed"))] {
            let receipt = json!({"version": version, "storage": {}, "error": error});
            std::fs::write(&path, receipt.to_string()).unwrap();
            assert_eq!(consume_restart(&path, "0.8.1").unwrap(), None);
        }
        std::fs::write(&path, "invalid restart receipt").unwrap();
        assert!(consume_restart(&path, "0.8.1").is_err());
        assert!(path.is_file());
    }

    #[test]
    fn failed_update_preparation_attempts_both_recoveries_and_preserves_the_cause() {
        let mut aborted = false;
        let result = recover_preparation(
            Err("write restart snapshot: disk full".into()),
            || Err("lease busy".into()),
            || {
                aborted = true;
                Err("Host unavailable".into())
            },
        );
        assert!(aborted);
        assert_eq!(result.err().unwrap(), "write restart snapshot: disk full; cannot resume installation lease: lease busy; cannot abort Host update preparation: Host unavailable");
        assert!(
            matches!(recover_preparation(Ok(InstallOutcome::Blocked("clients".into())), || Ok(()), || Ok(())), Ok(InstallOutcome::Blocked(reason)) if reason == "clients")
        );
    }

    #[test]
    fn update_failure_preserves_the_cause_without_exposing_private_urls() {
        #[derive(Debug)]
        struct FailedRequest(std::io::Error);
        impl std::fmt::Display for FailedRequest {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("request failed for https://test-user:password@assets.test/private?signature=secret")
            }
        }
        impl std::error::Error for FailedRequest {
            fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
                Some(&self.0)
            }
        }

        for stage in ["Check for updates", "Download update"] {
            let cause = FailedRequest(std::io::Error::new(
                std::io::ErrorKind::ConnectionRefused,
                "proxy connection refused",
            ));
            let message = update_error(stage, std::io::Error::other(cause).into());
            assert!(message.contains(stage) && message.contains("proxy connection refused"));
            for secret in ["test-user", "password", "/private", "signature", "secret"] {
                assert!(!message.contains(secret), "{message}");
            }
        }
    }

    #[test]
    fn preparation_replies_are_bound_to_one_attempt_and_consumed_once() {
        for confirmed in [false, true] {
            let (send, mut receive) = oneshot::channel();
            let mut pending = Some((7, send));
            assert!(resolve_preparation(&mut pending, 6, None).is_err());
            assert!(matches!(
                receive.try_recv(),
                Err(oneshot::error::TryRecvError::Empty)
            ));
            resolve_preparation(
                &mut pending,
                7,
                Some(Preparation {
                    storage: BTreeMap::new(),
                    confirmed,
                }),
            )
            .unwrap();
            assert_eq!(receive.try_recv().unwrap().unwrap().confirmed, confirmed);
            assert!(pending.is_none());
            assert!(resolve_preparation(&mut pending, 7, None).is_err());
        }
    }

    #[test]
    fn declined_and_expired_preparations_do_not_accept_late_replies() {
        let (send, mut receive) = oneshot::channel();
        let mut pending = Some((8, send));
        resolve_preparation(&mut pending, 8, None).unwrap();
        assert!(receive.try_recv().unwrap().is_none());
        assert!(resolve_preparation(&mut pending, 8, None).is_err());

        let (send, receive) = oneshot::channel();
        let mut pending = Some((9, send));
        drop(receive);
        assert!(resolve_preparation(&mut pending, 9, None).is_err());
        assert!(pending.is_none());
    }
}
