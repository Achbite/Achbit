//! Capacity is consumed only by claimed jobs. The worker listens for committed
//! changes and child exits; no periodic scan is needed while idle.
use super::{executable, launch, Kind, Run};
use crate::{collaboration as store, HostState};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::time::Duration;
use tokio::sync::watch;
use tokio::task::{JoinHandle, JoinSet};

pub(crate) struct Workers {
    stop: watch::Sender<bool>,
    join: JoinHandle<()>,
}
impl Workers {
    pub(crate) async fn shutdown(self) {
        self.stop.send_replace(true);
        if let Err(e) = self.join.await {
            eprintln!("external_agent_worker_join: {e}");
        }
    }
}
pub(crate) fn start_workers(state: &HostState, data: &Path) -> Workers {
    let (catalog, session, settings) = {
        let gui = state.gui.lock().expect("GUI state");
        (
            gui.paths.catalog_store_path.clone(),
            gui.paths.session_store_path.clone(),
            gui.paths.settings_path.clone(),
        )
    };
    let home = data.to_path_buf();
    let (stop, mut shutdown) = watch::channel(false);
    let join = tokio::spawn(async move {
        let mut changes = store::subscribe_changes();
        let mut running = JoinSet::new();
        let mut recovered = false;
        loop {
            if *shutdown.borrow() {
                break;
            }
            let mut retry = false;
            if !recovered {
                let catalog = catalog.clone();
                let session = session.clone();
                match tokio::task::spawn_blocking(move || {
                    store::recover_external(&catalog, &session)
                })
                .await
                {
                    Ok(Ok(())) => recovered = true,
                    result => {
                        eprintln!("external_agent_recovery_failed: {result:?}");
                        retry = true;
                    }
                }
            }
            while recovered && running.len() < 4 && !*shutdown.borrow() {
                let claim_catalog = catalog.clone();
                let claim_session = session.clone();
                match tokio::task::spawn_blocking(move || {
                    store::claimed_external(&claim_catalog, &claim_session)
                })
                .await
                {
                    Ok(Ok(Some(job))) => {
                        running.spawn(run_job(
                            catalog.clone(),
                            session.clone(),
                            settings.clone(),
                            home.clone(),
                            job,
                            shutdown.clone(),
                        ));
                    }
                    Ok(Ok(None)) => break,
                    result => {
                        eprintln!("external_agent_claim_failed: {result:?}");
                        retry = true;
                        break;
                    }
                }
            }
            let catalog = catalog.clone();
            let deadline =
                match tokio::task::spawn_blocking(move || store::next_duty_delay(&catalog)).await {
                    Ok(Ok(delay)) => delay,
                    e => {
                        eprintln!("external_agent_duty_schedule_failed: {e:?}");
                        retry = true;
                        None
                    }
                };
            tokio::select! {
                _=async {match deadline {Some(d)=>tokio::time::sleep(d).await, None=>std::future::pending().await}}, if running.len()<4=>{},
                _=shutdown.changed()=>{},
                _=changes.changed()=>{},
                r=running.join_next(),if !running.is_empty()=>{if let Some(Err(e))=r{eprintln!("external_agent_task_join: {e}");}},
                _=tokio::time::sleep(Duration::from_secs(3)),if retry=>{},
            }
        }
        while let Some(r) = running.join_next().await {
            if let Err(e) = r {
                eprintln!("external_agent_shutdown: {e}");
            }
        }
    });
    Workers { stop, join }
}

pub(crate) fn account_home_path(user_data_dir: &Path, registration_id: &str) -> PathBuf {
    user_data_dir
        .join("external-agents")
        .join(format!("{:x}", Sha256::digest(registration_id.as_bytes())))
}
pub(super) fn registration_home(data_root: &Path, id: &str) -> Result<PathBuf, String> {
    let path = account_home_path(data_root, id);
    let root = path.parent().ok_or("external_agent_account_home_invalid")?;
    std::fs::create_dir_all(&path).map_err(|e| e.to_string())?;
    let root = root.canonicalize().map_err(|e| e.to_string())?;
    let current = path.canonicalize().map_err(|e| e.to_string())?;
    if current.parent() != Some(root.as_path())
        || std::fs::symlink_metadata(&path)
            .map_err(|e| e.to_string())?
            .is_symlink()
    {
        return Err("external_agent_account_home_invalid".into());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&current, std::fs::Permissions::from_mode(0o700))
            .map_err(|e| e.to_string())?;
    }
    Ok(current)
}

fn initial_history_source(job: &store::ExternalJob) -> serde_json::Value {
    let headless = job.transport == "antigravity-headless";
    let driver = if headless { "antigravity" } else { &job.kind };
    let reason = if job.kind == "custom" && !headless {
        "unsupported"
    } else {
        "pending"
    };
    serde_json::json!({ "kind": "unavailable", "driver": driver, "reason": reason })
}

async fn run_job(
    catalog: PathBuf,
    session: PathBuf,
    settings: PathBuf,
    data: PathBuf,
    job: store::ExternalJob,
    mut shutdown: watch::Receiver<bool>,
) {
    let (cancel, rx) = watch::channel(false);
    let mut changes = store::subscribe_changes();
    let mut released = true;
    let (stop_reason, result) = {
        let execute = async {
            let kind = Kind::parse(&job.kind)?;
            if kind == Kind::Custom
                && !matches!(
                    job.transport.as_str(),
                    "oneshot-stdio" | "antigravity-headless"
                )
            {
                return Err("external_agent_transport_invalid".into());
            }
            if job.owner_session.is_some() {
                let catalog = catalog.clone();
                let session = session.clone();
                let job = job.clone();
                tokio::task::spawn_blocking(move || {
                    store::activity::bind_history(
                        &catalog,
                        &session,
                        &job,
                        &initial_history_source(&job),
                    )
                })
                .await
                .map_err(|error| error.to_string())??;
            }
            // Reject unsupported native transports before preparing or copying
            // anything from an account. History and the failed receipt still
            // belong to the selected attempt, without creating vendor work.
            #[cfg(windows)]
            super::windows_launch::require_dispatch_support(kind, &job.transport)?;
            let program = executable(kind, &job.executable)?;
            // Standalone legacy members have no owner Session. Their vendor state
            // is attempt-local and disappears when the process is reaped.
            let ephemeral;
            // Keep the order's identity for history, but never resume a previous review.
            let home = if let Some(owner) = job
                .owner_session
                .as_ref()
                .filter(|_| !job.independent_report)
            {
                let runtime = catalog
                    .parent()
                    .ok_or("external_agent_runtime_directory_invalid")?;
                super::session_home::private_home(runtime, owner, &job.member_id, &job.storage_key)
                    .map_err(|e| e.to_string())?
            } else {
                ephemeral = tempfile::Builder::new()
                    .prefix("achbit-external-")
                    .tempdir()
                    .map_err(|e| e.to_string())?;
                ephemeral.path().to_owned()
            };
            if !job.vendor_execution {
                let account = registration_home(&data, &job.storage_key)?;
                super::session_home::provision(kind, &account, &home).map_err(|e| e.to_string())?;
            }
            launch(
                kind,
                &program,
                &job.workspace,
                Some(Run {
                    job: &job,
                    home,
                    catalog: &catalog,
                    session: &session,
                    settings: &settings,
                    cancel: rx,
                }),
                &mut released,
            )
            .await?
            .as_str()
            .map(str::to_owned)
            .ok_or_else(|| "external_agent_missing_result".into())
        };
        tokio::pin!(execute);
        let is_cancelled = || {
            let catalog = catalog.clone();
            let job = job.clone();
            tokio::task::spawn_blocking(move || store::external_cancelled(&catalog, &job))
        };
        let mut stop_reason = None;
        let result = loop {
            let state = is_cancelled().await;
            if *shutdown.borrow() || matches!(state, Ok(Ok(true))) {
                stop_reason = Some("cancelled");
                cancel.send_replace(true);
            } else if !matches!(state, Ok(Ok(false))) {
                stop_reason = Some("failed");
                cancel.send_replace(true);
            }
            tokio::select! {
                result=&mut execute=>break result,
                _=shutdown.changed(),if stop_reason.is_none()=>{},
                _=changes.changed(),if stop_reason.is_none()=>{},
            }
        };
        (stop_reason, result)
    };
    let (status, text) = match (stop_reason, result) {
        (Some(reason), Err(message)) => (reason, message),
        (Some(reason), Ok(_)) => (reason, "external_agent_cancelled".into()),
        (None, Ok(text)) => ("succeeded", text),
        (None, Err(e)) if e == "external_agent_cancelled" => ("cancelled", e),
        (None, Err(e)) => ("failed", e),
    };
    // Execution has ended. Keep its observed outcome and release receipt while this Host
    // can still write it; an interrupted Host is handled by the existing startup recovery.
    let mut delay = Duration::from_millis(300);
    let mut previous_error = None;
    loop {
        let catalog = catalog.clone();
        let session = session.clone();
        let job = job.clone();
        let text = text.clone();
        let error = match tokio::task::spawn_blocking(move || {
            store::finish_external_with_release(&catalog, &session, &job, status, &text, released)
        })
        .await
        {
            Ok(Ok(())) => return,
            Ok(Err(error)) => error,
            Err(error) => error.to_string(),
        };
        if previous_error.as_ref() != Some(&error) {
            eprintln!("external_agent_settlement_failed: {error}");
            previous_error = Some(error);
        }
        if *shutdown.borrow() {
            return;
        }
        tokio::select! {
            _ = tokio::time::sleep(delay) => {}
            changed = shutdown.changed() => { if changed.is_err() { return; } }
        }
        delay = (delay * 2).min(Duration::from_secs(5));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::collaboration::tests::Store;
    use rusqlite::Connection;
    use serde_json::json;

    #[tokio::test]
    async fn transient_sqlite_settlement_failure_preserves_the_original_worker_outcome() {
        let st = Store::new();
        let root = tempfile::tempdir().unwrap();
        let executable_path = root.path().join("fixture-driver.exe");
        std::fs::write(&executable_path, b"fixture installation").unwrap();
        st.run_command(json!({"action":"registry.save","expectedRevision":0,"entity":{
            "id":"fixture","kind":"custom","name":"Fixture","transport":"oneshot-stdio","executable":executable_path,"enabled":true
        }}), false);
        st.save("alice", "native", None, Some("a"));
        st.save("worker", "fixture", Some("alice"), None);
        let task = st.run_command(
            json!({"action":"task.create","projectId":"p","requestId":"dispatch",
            "memberId":"worker","sessionId":"a","title":"Fixture work"}),
            true,
        );
        let job = store::claimed_external(&st.c, &st.s).unwrap().unwrap();
        std::fs::remove_file(&executable_path).unwrap();
        let expected = executable(Kind::Custom, &job.executable).unwrap_err();
        let db = Connection::open(&st.c).unwrap();
        db.execute_batch(
            "CREATE TRIGGER reject_fixture_settlement BEFORE UPDATE OF data ON collab_attempts
            WHEN NEW.data->>'$.externalProcessRelease'='released'
            BEGIN SELECT RAISE(ABORT,'fixture-settlement-write-unavailable'); END;",
        )
        .unwrap();
        let read = || {
            st.run_command(json!({"action":"attempt.read","projectId":"p","attemptId":job.attempt_id,"taskId":task["id"]}), false)["attempt"].clone()
        };
        let (_stop, shutdown) = watch::channel(false);
        let worker = tokio::spawn(run_job(
            st.c.clone(),
            st.s.clone(),
            root.path().join("settings"),
            root.path().to_owned(),
            job.clone(),
            shutdown,
        ));
        tokio::time::sleep(Duration::from_millis(1250)).await;
        assert_eq!(read()["status"], "running");
        db.execute_batch("DROP TRIGGER reject_fixture_settlement")
            .unwrap();
        tokio::time::timeout(Duration::from_secs(10), worker)
            .await
            .unwrap()
            .unwrap();
        let settled = read();
        assert_eq!(
            settled["status"], "failed",
            "the worker must retain its outcome until the database accepts it"
        );
        assert_eq!(settled["result"], expected);
        assert_eq!(settled["externalProcessRelease"], "released");
        store::finish_external_with_release(&st.c, &st.s, &job, "failed", &expected, true).unwrap();
        store::finish_external_with_release(&st.c, &st.s, &job, "succeeded", "stale result", true)
            .unwrap();
        assert_eq!(read()["result"], expected);
        let mail = st.run_command(
            json!({"action":"message.recv","projectId":"p","sessionId":"a"}),
            true,
        );
        assert_eq!(mail["deliveries"].as_array().unwrap().len(), 1);
    }
}
