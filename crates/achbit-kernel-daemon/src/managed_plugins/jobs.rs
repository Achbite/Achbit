//! Host-owned acquisition runs outside the runtime transition. Only a short
//! compare-and-publish step can change the selected implementation.
mod agent;
use super::{
    access, catalog, new_ref, now, owner, respond,
    store::{self, Installed, Job, Operation, Plan, Records},
    target, Action, NativePlugin,
};
use crate::{local_agent_api::LocalAgentRuntime, ApiResponse, GuiState, ReadyState};
use achbit_kernel_runtime::executors::KernelCancellationToken;
pub(crate) use agent::{
    can_offer_enable, can_offer_install, enable_existing, install_missing, offer_generation,
};
use axum::Json;
use serde::Deserialize;
use serde_json::json;
use std::{
    collections::BTreeMap,
    fs,
    path::Path,
    sync::{
        atomic::{AtomicUsize, Ordering},
        Mutex,
    },
};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Confirmation {
    plan_id: String,
    request_id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Lookup {
    operation_id: String,
}

static ACTIVE: AtomicUsize = AtomicUsize::new(0);
pub(crate) fn busy() -> bool {
    ACTIVE.load(Ordering::SeqCst) > 0
}
type Transfer = (String, tokio::sync::watch::Sender<()>);
static DOWNLOAD: std::sync::Mutex<BTreeMap<NativePlugin, Transfer>> =
    std::sync::Mutex::new(BTreeMap::new());

struct Activity;

impl Activity {
    fn begin() -> Self {
        ACTIVE.fetch_add(1, Ordering::SeqCst);
        Self
    }
}

impl Drop for Activity {
    fn drop(&mut self) {
        ACTIVE.fetch_sub(1, Ordering::SeqCst);
    }
}

pub(crate) async fn operation(
    ReadyState(_): ReadyState,
    Json(query): Json<Lookup>,
) -> Json<ApiResponse> {
    respond("plugin_operation_unknown", move || {
        let plugin = owner(&query.operation_id, "op")?;
        let mut records = store::read(&store::root(plugin)?)?;
        Ok(json!(records.operation(&query.operation_id)?))
    })
    .await
}

pub(crate) async fn cancel(
    ReadyState(_): ReadyState,
    Json(query): Json<Lookup>,
) -> Json<ApiResponse> {
    respond("plugin_cancel_failed", move || {
        let plugin = owner(&query.operation_id, "op")?;
        store::write(&store::root(plugin)?, |records| {
            let op = records.operation(&query.operation_id)?;
            if op.active() && op.stage != "committing" {
                if let Some((id, signal)) = DOWNLOAD.lock().map_err(|e| e.to_string())?.get(&plugin)
                {
                    if id == &query.operation_id {
                        signal.send_replace(());
                    }
                }
                op.status = "cancelled".into();
                op.stage = "cancelled".into();
            }
            Ok(json!(op))
        })
    })
    .await
}

fn validate(plugin: NativePlugin, plan: &Plan, records: &Records) -> Result<(), String> {
    if plan.target != target()?
        || plan.revision != access::revision(plugin, &records.registry)?
        || plan.expires < now()
    {
        return Err(
            "Plan expired, or target, registration or preferences changed. Review a new plan."
                .into(),
        );
    }
    Ok(())
}

fn accept(
    plugin: NativePlugin,
    root: &Path,
    request: Confirmation,
) -> Result<(Operation, Option<Plan>), String> {
    if request.request_id.is_empty()
        || request.request_id.len() > 128
        || request.request_id.chars().any(char::is_control)
    {
        return Err("Invalid installation request ID".into());
    }
    store::write(root, |records| {
        if let Some(job) = records
            .jobs
            .iter()
            .find(|j| j.request == request.request_id)
        {
            if job.plan != request.plan_id {
                return Err("Request ID belongs to another plan".into());
            }
            return Ok((job.operation.clone(), None));
        }
        let index = records
            .plans
            .iter()
            .position(|p| p.id == request.plan_id)
            .ok_or("Unknown or consumed installation plan")?;
        let plan = records.plans.remove(index);
        let operation = enqueue(plugin, records, &plan, request.request_id)?;
        Ok((operation, Some(plan)))
    })
}

fn enqueue(
    plugin: NativePlugin,
    records: &mut Records,
    plan: &Plan,
    request: String,
) -> Result<Operation, String> {
    if records.jobs.iter().any(|job| job.operation.active()) {
        return Err("Another native plugin operation is in progress".into());
    }
    validate(plugin, plan, records)?;
    let operation = Operation {
        operation_id: new_ref(plugin, "op")?,
        action: plan.action,
        status: "pending".into(),
        stage: "queued".into(),
        error: None,
        recovered_enabled: None,
    };
    if records.jobs.len() >= 128 {
        records.jobs.remove(0);
    }
    records.jobs.push(Job {
        request,
        plan: plan.id.clone(),
        operation: operation.clone(),
    });
    Ok(operation)
}

pub(crate) async fn apply(
    ReadyState(state): ReadyState,
    Json(request): Json<Confirmation>,
) -> Json<ApiResponse> {
    respond("plugin_apply_failed", move || {
        let activity = Activity::begin();
        let lease = crate::host_lifecycle::attach_installation()?;
        let plugin = owner(&request.plan_id, "plan")?;
        let root = store::root(plugin)?;
        let (operation, plan) = accept(plugin, &root, request)?;
        if let Some(plan) = plan {
            let id = operation.operation_id.clone();
            tokio::task::spawn_blocking(move || {
                let (_lease, _activity) = (lease, activity);
                let worker = Worker {
                    runtime: &state.local_agent,
                    gui: &state.gui,
                    origin: Origin::Management,
                };
                let _ = worker.execute(plugin, &root, &id, plan);
            });
        }
        Ok(json!(operation))
    })
    .await
}

enum Origin<'a> {
    Management,
    Agent {
        token: &'a KernelCancellationToken,
        generation: u64,
    },
}

struct Worker<'a> {
    runtime: &'a LocalAgentRuntime,
    gui: &'a Mutex<GuiState>,
    origin: Origin<'a>,
}

impl Worker<'_> {
    fn cancelled(&self) -> bool {
        matches!(self.origin, Origin::Agent { token, .. } if token.is_cancelled())
    }

    fn execute(
        &self,
        plugin: NativePlugin,
        root: &Path,
        id: &str,
        mut plan: Plan,
    ) -> Result<Option<String>, String> {
        let result = run(plugin, root, self, id, &mut plan);
        if let Err(error) = &result {
            if let Err(persist) = store::write(root, |records| {
                let op = records.operation(id)?;
                if op.active() {
                    if self.cancelled() && op.stage != "committing" {
                        op.status = "cancelled".into();
                        op.stage = "cancelled".into();
                    } else {
                        op.finish(Some(error.clone()));
                    }
                }
                Ok(())
            }) {
                eprintln!("Plugin operation failed: {error}. Recording failed: {persist}");
            }
        }
        super::notify(self.gui);
        result.map(|()| plan.release.map(|release| release.version))
    }
}

fn start_commit(root: &Path, id: &str, worker: &Worker<'_>) -> Result<(), String> {
    store::write(root, |records| {
        let op = records.operation(id)?;
        if !op.active() || worker.cancelled() {
            return Err("Operation cancelled".into());
        }
        op.stage = "committing".into();
        Ok(())
    })
}

fn prepare(
    plugin: NativePlugin,
    root: &Path,
    plan: &mut Plan,
    cancelled: &mut tokio::sync::watch::Receiver<()>,
) -> Result<(Installed, tempfile::TempDir), String> {
    crate::local_agent_cli::NativeExecutable::check_runtime(plugin)?;
    let parent = store::objects(plugin, root)?;
    fs::create_dir_all(&parent).map_err(|e| e.to_string())?;
    let staging = tempfile::Builder::new()
        .prefix("stage-")
        .tempdir_in(parent)
        .map_err(|e| e.to_string())?;
    let (release, executable) = if let Some(zip) = &plan.offline {
        let release = plan.release.as_ref().ok_or("Missing release")?;
        let path = catalog::prepare_offline(plugin, zip, release, staging.path())?;
        (release.clone(), path)
    } else {
        catalog::prepare(plugin, plan.release.as_ref(), staging.path(), cancelled)?
    };
    plan.release = Some(release.clone());
    let instance = crate::new_runtime_ref("instance")?
        .trim_start_matches("instance:")
        .to_owned();
    let installed = Installed { release, instance };
    let directory = access::executable(plugin, root, &installed)?
        .parent()
        .unwrap()
        .to_owned();
    if executable
        != staging.path().join(format!(
            "{}{}",
            plugin.entry(),
            std::env::consts::EXE_SUFFIX
        ))
    {
        return Err("Unexpected native executable name".into());
    }
    crate::atomic_write_json(
        &staging.path().join("release.json"),
        &json!(installed.release),
    )?;
    if directory.try_exists().map_err(|e| e.to_string())? {
        return Err("native plugin instance already exists".into());
    }
    Ok((installed, staging))
}

fn set_enabled(
    plugin: NativePlugin,
    worker: &Worker<'_>,
    guard: std::sync::MutexGuard<'_, ()>,
    enabled: bool,
    revision: u64,
) -> Result<(), String> {
    let settings = {
        let gui = worker.gui.lock().map_err(|e| e.to_string())?;
        access::preferences(&gui.paths.settings_path)?
    };
    let mut ids = access::disabled(&settings)?;
    ids.retain(|item| item != plugin.uri());
    if !enabled {
        ids.push(plugin.uri().into())
    }
    let patch = json!({"patches":{"plugins.disabled":json!(ids).to_string()},"expectedDisabledPlugins":settings["plugins.disabled"],"expectedReaderRevision":revision,"expectedRegistrationId":plugin.registration_id()});
    let response = crate::settings_api::publish_settings(
        worker.gui,
        worker.runtime,
        guard,
        patch,
        None,
        || crate::session_service::resolve_node().map_err(|e| e.message),
    )
    .0;
    if !response.ok {
        return Err(response
            .message
            .unwrap_or_else(|| "Unable to save plugin preferences".into()));
    }
    Ok(())
}

fn record_preference(root: &Path, id: &str, recovered: Option<bool>) -> Result<(), String> {
    store::write(root, |records| {
        let op = records.operation(id)?;
        if op.active() {
            op.recovered_enabled = recovered;
            op.finish(None);
            records.registry.revision += 1;
        }
        Ok(())
    })
}

fn run(
    plugin: NativePlugin,
    root: &Path,
    worker: &Worker<'_>,
    id: &str,
    plan: &mut Plan,
) -> Result<(), String> {
    use Action::*;
    let (signal, mut cancelled) = tokio::sync::watch::channel(());
    let _cancel = match worker.origin {
        Origin::Management => None,
        Origin::Agent { token, .. } => {
            let signal = signal.clone();
            Some(token.on_cancel(move || {
                signal.send_replace(());
            }))
        }
    };
    // Register under the same serialized state transition as cancellation.
    store::write(root, |records| {
        let op = records.operation(id)?;
        if !op.active() || worker.cancelled() {
            return Err("Operation cancelled".into());
        }
        DOWNLOAD
            .lock()
            .map_err(|e| e.to_string())?
            .insert(plugin, (id.to_owned(), signal));
        op.status = "running".into();
        op.stage = "preparing".into();
        Ok(())
    })?;
    let prepared = match plan.action {
        Install | Update | Repair => {
            if plan.release.is_none() && matches!(worker.origin, Origin::Management) {
                return Err("Missing release".into());
            }
            Some(prepare(plugin, root, plan, &mut cancelled)?)
        }
        Rollback => {
            let records = store::read(root)?;
            let old = records
                .registry
                .previous
                .as_ref()
                .ok_or("No previous version")?;
            access::validate(plugin, root, old, true)?;
            None
        }
        _ => None,
    };
    let transition = worker.runtime.runtime_transition()?;
    let records = store::read(root)?;
    validate(plugin, plan, &records)?;
    if let Origin::Agent { generation, .. } = worker.origin {
        agent::check(plugin, root, plan.action, &records.registry, false)?;
        agent::verify_generation(plugin, &records.registry, generation)?;
    }
    start_commit(root, id, worker)?;
    if matches!(plan.action, Enable | Disable) {
        set_enabled(
            plugin,
            worker,
            transition,
            plan.action == Enable,
            plan.revision,
        )?;
        if let Err(error) = record_preference(root, id, None) {
            // The configuration write already committed. A receipt failure
            // must not turn it into a failed action or trigger a second write.
            eprintln!("native plugin preference applied. Saving receipt again: {error}");
            if let Err(retry) = record_preference(root, id, Some(plan.action == Enable)) {
                eprintln!("native plugin receipt pending startup recovery: {retry}");
            }
        }
        return Ok(());
    }
    let _launch = access::launch_guard()?;
    if let Some(release) = &plan.release {
        catalog::check_release(plugin, release)?;
    }
    if plan.action == Restore {
        super::preinstall::validate(plugin, true)?;
    }
    let retired = store::write(root, |records| {
        validate(plugin, plan, records)?;
        let reg = &mut records.registry;
        let mut retired: Vec<_> = reg
            .current
            .iter()
            .chain(&reg.previous)
            .map(|item| item.instance.clone())
            .collect();
        match plan.action {
            Install | Update | Repair => {
                let (item, staging) = prepared.ok_or("No prepared release")?;
                let file = access::executable(plugin, root, &item)?;
                fs::rename(staging.path(), file.parent().unwrap()).map_err(|e| e.to_string())?;
                if plan.action != Repair {
                    reg.previous = reg.current.take();
                }
                reg.current = Some(item);
                reg.removed = false;
            }
            Rollback => std::mem::swap(&mut reg.current, &mut reg.previous),
            Restore | Remove => {
                reg.previous = None;
                reg.current = None;
                reg.removed = plan.action == Remove;
            }
            Enable | Disable => unreachable!(),
        }
        if matches!(plan.action, Remove | Repair | Restore) {
            reg.generation += 1;
        }
        reg.revision += 1;
        retired.retain(|id| {
            !reg.current
                .iter()
                .chain(&reg.previous)
                .any(|item| &item.instance == id)
        });
        records.operation(id)?.finish(None);
        Ok(retired)
    })?;
    drop(_launch);
    drop(transition);
    super::leases::retire(plugin, root, retired);
    Ok(())
}
