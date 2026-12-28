//! Only Host-known, signed native implementations may replace a bundled plugin.
//! v1 inventory, manifests, and ordinary path commands keep their original shape.
mod access;
mod document_guide;
mod preinstall;
pub(crate) use document_guide::{bundled_guide, has_bundled_guide};
mod catalog;
pub(crate) use catalog::local_preinstall_only;
mod jobs;
mod leases;
pub(crate) mod market_search;
pub(crate) use leases::ReaderLease;
mod status_projection;
mod store;

use crate::{ApiResponse, ReadyState};
pub(crate) use access::{
    enabled, guard_preferences, launch_guard, preference_snapshot, preferences,
    publish_preferences, selection, verify_execution, Selection,
};
use achbit_host_connection::plugin_artifact::NativePlugin;
use axum::Json;
use catalog::Release;
pub(crate) use jobs::{
    apply, busy, can_offer_enable, can_offer_install, cancel, enable_existing, install_missing,
    offer_generation, operation,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use store::{Plan, Registry};

/// A short name is no longer a unique management target after opting in.
pub(crate) fn requires_qualified_id(target: &str) -> bool {
    NativePlugin::ALL
        .into_iter()
        .find(|plugin| plugin.slug() == target || plugin.id() == target)
        .is_some_and(|plugin| {
            !plugin.bundled()
                || store::root(plugin)
                    .and_then(|root| store::registry(&root))
                    .map(|reg| reg.current.is_some() || reg.removed)
                    .unwrap_or(true)
        })
}

pub(crate) fn startup(data: &Path) {
    for plugin in NativePlugin::ALL {
        if let Err(e) = store::recover(plugin, &data.join(plugin.descriptor().storage)) {
            eprintln!("Plugin registry recovery failed: {}: {e}", plugin.name());
        }
    }
}

// Old application versions already persist unqualified PDF plans and job IDs.
// New registrations are routed by an explicit ID namespace. Only the exact
// record in that registration's database can authorize the operation.
fn new_ref(plugin: NativePlugin, kind: &str) -> Result<String, String> {
    match plugin {
        NativePlugin::Pdf => crate::new_runtime_ref(kind),
        _ => crate::new_runtime_ref(&format!("{}-{kind}", plugin.slug())),
    }
}
fn owner(reference: &str, kind: &str) -> Result<NativePlugin, String> {
    let (prefix, id) = reference
        .split_once(':')
        .ok_or("Missing native reference namespace")?;
    if !store::instance_id(id) {
        return Err("Invalid native reference".into());
    }
    if prefix == kind {
        return Ok(NativePlugin::Pdf);
    }
    NativePlugin::ALL
        .into_iter()
        .find(|p| *p != NativePlugin::Pdf && prefix == format!("{}-{kind}", p.slug()))
        .ok_or_else(|| "Unknown native registration".into())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Action {
    Install,
    Update,
    Rollback,
    Remove,
    Repair,
    Enable,
    Disable,
    Restore,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Request {
    action: Action,
    registration_id: Option<String>,
    target: String,
    revision: u64,
    version: Option<String>,
    offline: Option<PathBuf>,
}

fn now() -> u64 {
    (crate::now_millis() / 1000) as u64
}

fn target() -> Result<String, String> {
    let dirs = achbit_host_connection::UserDirectories::resolve().map_err(|e| e.to_string())?;
    let mut hash = Sha256::new();
    for path in [
        dirs.data_dir,
        dirs.config_dir,
        std::env::current_exe().map_err(|e| e.to_string())?,
    ] {
        hash.update(path.as_os_str().as_encoded_bytes());
        hash.update([0]);
    }
    hash.update(env!("CARGO_PKG_VERSION"));
    // A pending restore must not remove the only reader when the distribution
    // changes at the same path and application version.
    for plugin in NativePlugin::ALL {
        if !plugin.bundled() {
            hash.update(format!("external-{}", plugin.slug()));
        }
    }
    let hostname = std::env::var("HOSTNAME")
        .or_else(|_| std::env::var("COMPUTERNAME"))
        .unwrap_or_else(|_| "Host".into());
    Ok(format!(
        "{}-{}",
        hostname,
        &format!("{:x}", hash.finalize())[..16]
    ))
}

async fn respond(
    error: &'static str,
    f: impl FnOnce() -> Result<Value, String> + Send + 'static,
) -> Json<ApiResponse> {
    match tokio::task::spawn_blocking(f).await {
        Ok(Ok(data)) => ApiResponse::ok(data),
        Ok(Err(e)) => ApiResponse::error(error, e),
        Err(e) => ApiResponse::error(error, e.to_string()),
    }
}

fn status_entry(plugin: NativePlugin) -> Result<Value, String> {
    let root = store::root(plugin)?;
    let records = store::read(&root)?;
    let reg = &records.registry;
    let bundled_version = preinstall::release(plugin)
        .ok()
        .flatten()
        .map(|r| r.version.as_str());
    let bundled_error = if plugin.bundled() {
        preinstall::status(plugin).err()
    } else {
        None
    };
    let error = reg
        .current
        .as_ref()
        .and_then(|item| status_projection::check(plugin, &root, item).err());
    let state = if error.is_some() {
        "damaged"
    } else if reg.current.is_some() {
        "installed"
    } else if reg.removed || !plugin.bundled() {
        "removed"
    } else {
        "bundled"
    };
    Ok(
        json!({"state":state,"bundledAvailable":plugin.bundled(),"registrationId":plugin.registration_id(),
        "enabled":access::enabled(plugin)?,
        "runtimeError":crate::local_agent_cli::NativeExecutable::check_runtime(plugin).err(),
        "bundledVersion":bundled_version,"removedByUser":reg.removed,"bundledError":bundled_error,
        "effectiveVersion":effective_version(plugin,reg),
        "version":reg.current.as_ref().map(|item| &item.release.version),
        "previousVersion":reg.previous.as_ref().map(|item| &item.release.version),
        "revision":access::revision(plugin,reg)?,"error":error,
        "operation":records.jobs.last().map(|job| &job.operation)}),
    )
}

pub(crate) async fn status(ReadyState(_): ReadyState) -> Json<ApiResponse> {
    respond("plugin_status_failed", || {
        let mut plugins=json!({});
        for plugin in NativePlugin::ALL {
            plugins[plugin.registration_id()]=status_entry(plugin).unwrap_or_else(|error|
                json!({"registrationId":plugin.registration_id(),"state":"damaged","bundledAvailable":plugin.bundled(),
                       "revision":null,"enabled":false,"version":null,"previousVersion":null,"operation":null,"error":error}));
        }
        let mut pdf=plugins[NativePlugin::Pdf.registration_id()].clone();
        let operation=pdf.as_object_mut().and_then(|v|v.remove("operation"));
        Ok(json!({"schemaVersion":2,"target":target()?,"platform":catalog::target(),
            "marketConfigured":catalog::configured(),"plugins":plugins,"pdf":pdf,
            "arxiv":plugins[NativePlugin::Arxiv.registration_id()],"operation":operation}))
    })
    .await
}

fn notify(gui: &std::sync::Mutex<crate::GuiState>) {
    if let Ok(gui) = gui.lock() {
        gui.settings_changes.send_replace(());
    }
}

fn watching_catalog<T>(state: &crate::AppState, run: impl FnOnce() -> T) -> T {
    let before = catalog::changes();
    let answer = run();
    if catalog::changes() != before {
        notify(&state.gui);
    }
    answer
}

fn market_versions(catalog: &catalog::Catalog, plugin: NativePlugin) -> Vec<Value> {
    catalog
        .releases(plugin)
        .iter()
        .map(|r| json!({"version":r.version,"sha256":r.sha256,"bytes":r.size}))
        .collect()
}

pub(crate) async fn market(ReadyState(state): ReadyState) -> Json<ApiResponse> {
    respond("plugin_market_failed", move || {
        let catalog = watching_catalog(&state, catalog::fetch)?;
        let mut plugins=json!({});
        for plugin in NativePlugin::ALL {
            let versions = market_versions(&catalog, plugin);
            plugins[plugin.registration_id()]=json!({"versions":versions});
        }
        Ok(json!({"target":target()?,"versions":plugins[NativePlugin::Pdf.registration_id()]["versions"],"plugins":plugins}))
    })
    .await
}

fn effective_version(plugin: NativePlugin, reg: &Registry) -> Option<&str> {
    if reg.removed {
        return None;
    }
    reg.current
        .as_ref()
        .map(|item| item.release.version.as_str())
        .or_else(|| {
            preinstall::release(plugin)
                .ok()
                .flatten()
                .map(|r| r.version.as_str())
        })
}
fn version_parts(version: &str) -> Result<[u64; 3], String> {
    let parts = version
        .split('.')
        .map(|part| {
            part.parse::<u64>()
                .map_err(|_| "Invalid version".to_owned())
        })
        .collect::<Result<Vec<_>, _>>()?;
    parts
        .try_into()
        .map_err(|_| "Expected major.minor.patch".to_owned())
}

fn candidate(
    plugin: NativePlugin,
    request: &Request,
    reg: &Registry,
) -> Result<Option<Release>, String> {
    use Action::*;
    let installed = reg.current.as_ref().map(|v| &v.release);
    let current = match (installed, reg.removed) {
        (None, false) if matches!(request.action, Install | Update | Repair) => {
            preinstall::release(plugin)?
        }
        _ => installed,
    };
    if matches!(request.action, Install | Update | Repair)
        || (request.action == Enable && current.is_some())
    {
        crate::local_agent_cli::NativeExecutable::check_runtime(plugin)?;
    }
    let requested = request.version.as_deref();
    if !matches!(request.action, Install | Update | Repair) && request.offline.is_some() {
        return Err("This operation does not import an archive".into());
    }
    let release = match request.action {
        Install if current.is_some() => {
            return Err("Already installed. Use update or repair.".into())
        }
        Update | Repair if current.is_none() => {
            return Err(format!("Install {} first", plugin.name()))
        }
        Install | Update | Repair => {
            let version = if request.action == Repair {
                current.map(|r| r.version.as_str())
            } else {
                requested
            };
            let selected = if let Some(path) = &request.offline {
                if !path.is_absolute() {
                    return Err("Expected an absolute archive path on the executing Host".into());
                }
                catalog::inspect_offline(plugin, path)?
            } else {
                catalog::fetch()?
                    .releases(plugin)
                    .iter()
                    .find(|r| version.is_none_or(|v| r.version == v))
                    .cloned()
                    .ok_or_else(|| {
                        format!("No compatible {} release on this Host", plugin.name())
                    })?
            };
            if let Some(old) = current {
                if request.action == Update
                    && version_parts(&selected.version)? <= version_parts(&old.version)?
                {
                    return Err(
                        "Updates require a newer version. Use rollback for the previous version."
                            .into(),
                    );
                }
                if request.action == Repair && old.sha256 != selected.sha256 {
                    return Err("Repair requires the identical signed release".into());
                }
            }
            Some(selected)
        }
        Rollback => {
            let item = reg
                .previous
                .as_ref()
                .ok_or("No previous installed version")?;
            access::validate(plugin, &store::root(plugin)?, item, true)?;
            catalog::check_release(plugin, &item.release)?;
            Some(item.release.clone())
        }
        Restore if !plugin.bundled() => {
            return Err(format!(
                "This Host does not bundle {}. Install a trusted copy instead.",
                plugin.name()
            ))
        }
        Remove | Enable | Disable if !plugin.bundled() && current.is_none() => {
            return Err(format!("Install {} first", plugin.name()))
        }
        Remove if current.is_none() => {
            return Err(
                "The bundled plugin can be disabled. No independent copy is installed.".into(),
            )
        }
        Restore if !reg.removed && current.is_none() => {
            return Err("Already using the bundled plugin".into())
        }
        Enable | Disable if reg.removed => {
            return Err(format!("Install or restore {} first", plugin.name()))
        }
        Enable if access::enabled(plugin)? => return Err("Already enabled".into()),
        Disable if !access::enabled(plugin)? => return Err("Already disabled".into()),
        _ => None,
    };
    if requested.is_some_and(|v| release.as_ref().is_none_or(|r| r.version != v)) {
        return Err("The chosen version changed. Review the plan.".into());
    }
    Ok(release)
}

pub(crate) async fn plan(
    ReadyState(state): ReadyState,
    Json(request): Json<Request>,
) -> Json<ApiResponse> {
    respond("plugin_plan_failed", move || {
        watching_catalog(&state, || prepare_plan(request))
    })
    .await
}

fn prepare_plan(request: Request) -> Result<Value, String> {
    let plugin = match request.registration_id.as_deref() {
        None => NativePlugin::Pdf,
        Some(id) => {
            NativePlugin::from_registration(id).ok_or("Unknown native plugin registration")?
        }
    };
    let root = store::root(plugin)?;
    let reg = store::registry(&root)?;
    if request.target != target()? || request.revision != access::revision(plugin, &reg)? {
        return Err("The executing Host or its settings changed. Refresh before planning.".into());
    }
    if request
        .offline
        .as_ref()
        .is_some_and(|p| p.as_os_str().len() > 32768)
    {
        return Err("The offline package path is too long".into());
    }
    let release = candidate(plugin, &request, &reg)?;
    if request.action == Action::Restore
        || (request.action == Action::Enable && reg.current.is_none())
    {
        preinstall::validate(plugin, true)?;
    }
    let needs_copy = matches!(
        request.action,
        Action::Install | Action::Repair | Action::Update
    );
    let installed_bytes = release
        .as_ref()
        .filter(|_| needs_copy)
        .map_or(0, |r| r.executable_size);
    let transfer = release
        .as_ref()
        .filter(|_| needs_copy && request.offline.is_none())
        .map_or(0, |r| r.size);
    let plan = Plan {
        id: new_ref(plugin, "plan")?,
        target: request.target,
        revision: request.revision,
        action: request.action,
        offline: request.offline,
        release,
        expires: now() + 900,
    };
    store::write(&root, |records| {
        if access::revision(plugin, &records.registry)? != plan.revision {
            return Err("Stale plan".into());
        }
        records.plans.retain(|p| p.expires >= now());
        if records.plans.len() >= 64 {
            records.plans.remove(0);
        }
        let release = plan.release.as_ref();
        let response = json!({
            "planId": plan.id, "action": plan.action, "target": plan.target,
            "revision": plan.revision, "registrationId": plugin.registration_id(),
            "effectiveVersion":effective_version(plugin,&reg),
            "currentVersion": reg.current.as_ref().map(|item| &item.release.version),
            "version": release.map(|r| &r.version), "sha256": release.map(|r| &r.sha256),
            "bytes": transfer, "newProgramBytes": installed_bytes,
            "enabled": access::enabled(plugin)?, "expires": plan.expires,
            "effect": plugin.descriptor().effect, "platform":catalog::target()
        });
        records.plans.push(plan);
        Ok(response)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn legacy_plan_and_operation_ids_cannot_address_another_registry() {
        for kind in ["plan", "op"] {
            let legacy = crate::new_runtime_ref(kind).unwrap();
            assert_eq!(owner(&legacy, kind).unwrap(), NativePlugin::Pdf);
            for plugin in NativePlugin::ALL {
                let id = new_ref(plugin, kind).unwrap();
                assert_eq!(owner(&id, kind).unwrap(), plugin);
                assert!(owner(&id, "other").is_err());
                assert!(owner(&format!("other-{id}"), kind).is_err());
            }
        }
    }
}
