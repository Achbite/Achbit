//! The executor supplies the Host identity and generation bound to an approval.
//! No URL, package, version, management request or caller-provided plan crosses it.
use super::{
    access, catalog, enqueue, new_ref, now, store, target, Action, Activity, GuiState,
    KernelCancellationToken, LocalAgentRuntime, Mutex, NativePlugin, Origin, Path, Plan, Worker,
};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use store::Registry;

pub(crate) fn can_offer_install(plugin: NativePlugin) -> bool {
    !plugin.bundled()
        && catalog::can_install_from_market()
        && inspect(plugin, Action::Install, false).is_ok()
}

pub(crate) fn can_offer_enable(plugin: NativePlugin) -> bool {
    matches!(access::enabled(plugin), Ok(false)) && inspect(plugin, Action::Enable, false).is_ok()
}

// Search checks the whole file before offering permission. Preparing an unrelated
// tool view only needs the cheap registration and receipt checks above.
pub(crate) fn offer_generation(plugin: NativePlugin) -> Result<u64, String> {
    let action = if access::enabled(plugin)? {
        Action::Install
    } else {
        Action::Enable
    };
    if action == Action::Install && !catalog::installation_possible(plugin)? {
        return Err("No compatible release in the current verified marketplace index.".into());
    }
    let reg = inspect(plugin, action, true)?;
    generation(plugin, &reg)
}

fn fingerprint(
    plugin: NativePlugin,
    reg: &Registry,
    revision: u64,
    settings: &Value,
) -> Result<u64, String> {
    let mut sources = json!({});
    crate::local_agent_plugins::refresh_registration_settings(&mut sources, settings);
    let selected = reg
        .current
        .as_ref()
        .map(|item| (&item.instance, &item.release.sha256));
    let bytes = serde_json::to_vec(&(
        plugin.registration_id(),
        revision,
        selected,
        sources,
        &settings["agent.permissions.networkRead"],
        &settings["agent.permissions.external"],
    ))
    .map_err(|e| e.to_string())?;
    Ok(u64::from_le_bytes(
        Sha256::digest(bytes)[..8].try_into().unwrap(),
    ))
}

fn generation(plugin: NativePlugin, reg: &Registry) -> Result<u64, String> {
    let settings = access::preferences(&access::settings_file()?)?;
    fingerprint(plugin, reg, access::revision(plugin, reg)?, &settings)
}

pub(super) fn verify_generation(
    plugin: NativePlugin,
    reg: &Registry,
    expected: u64,
) -> Result<(), String> {
    if generation(plugin, reg)? != expected {
        return Err("Plugin sources or preferences changed since discovery. Search again.".into());
    }
    Ok(())
}

fn inspect(plugin: NativePlugin, action: Action, full: bool) -> Result<Registry, String> {
    let root = store::root(plugin)?;
    store::objects(plugin, &root)?;
    let records = store::read(&root)?;
    if records.jobs.iter().any(|job| job.operation.active()) {
        return Err("Another native plugin operation is in progress".into());
    }
    check(plugin, &root, action, &records.registry, full)?;
    Ok(records.registry)
}

fn allowed(action: Action, reg: &Registry, bundled: bool, enabled: bool) -> bool {
    if reg.removed {
        return false;
    }
    match action {
        Action::Install => {
            enabled
                && !bundled
                && reg.current.is_none()
                && reg.previous.is_none()
                && reg.generation == 0
        }
        Action::Enable => !enabled && (bundled || reg.current.is_some()),
        _ => false,
    }
}

pub(super) fn check(
    plugin: NativePlugin,
    root: &Path,
    action: Action,
    reg: &Registry,
    full: bool,
) -> Result<(), String> {
    if !allowed(action, reg, plugin.bundled(), access::enabled(plugin)?) {
        return Err("Plugin availability changed. Search again before requesting setup.".into());
    }
    if action == Action::Install || reg.current.is_some() {
        crate::local_agent_cli::NativeExecutable::check_runtime(plugin)?;
    }
    if action == Action::Install && !catalog::can_install_from_market() {
        return Err("This Host has no trusted signed plugin marketplace.".into());
    }
    if let Some(item) = &reg.current {
        access::validate(plugin, root, item, full)?;
    } else if action == Action::Enable {
        super::super::preinstall::validate(plugin, full)?;
    }
    Ok(())
}

pub(crate) fn install_missing(
    plugin: NativePlugin,
    runtime: &LocalAgentRuntime,
    gui: &Mutex<GuiState>,
    cancelled: &KernelCancellationToken,
    expected_generation: u64,
) -> Result<Value, String> {
    execute(
        plugin,
        runtime,
        gui,
        cancelled,
        expected_generation,
        Action::Install,
    )
}

pub(crate) fn enable_existing(
    plugin: NativePlugin,
    runtime: &LocalAgentRuntime,
    gui: &Mutex<GuiState>,
    cancelled: &KernelCancellationToken,
    expected_generation: u64,
) -> Result<Value, String> {
    execute(
        plugin,
        runtime,
        gui,
        cancelled,
        expected_generation,
        Action::Enable,
    )
}

fn execute(
    plugin: NativePlugin,
    runtime: &LocalAgentRuntime,
    gui: &Mutex<GuiState>,
    cancelled: &KernelCancellationToken,
    expected_generation: u64,
    action: Action,
) -> Result<Value, String> {
    if cancelled.is_cancelled() {
        return Err("Operation cancelled".into());
    }
    let _activity = Activity::begin();
    let _lease = crate::host_lifecycle::attach_installation()?;
    let reg = inspect(plugin, action, true)?;
    verify_generation(plugin, &reg, expected_generation)?;
    let root = store::root(plugin)?;
    // One approval creates a job directly. No reusable management plan is published.
    let plan = Plan {
        id: new_ref(plugin, "plan")?,
        action,
        target: target()?,
        revision: access::revision(plugin, &reg)?,
        release: None,
        offline: None,
        expires: now() + 900,
    };
    let operation = store::write(&root, |records| {
        enqueue(plugin, records, &plan, new_ref(plugin, "request")?)
    })?;
    let worker = Worker {
        runtime,
        gui,
        origin: Origin::Agent {
            token: cancelled,
            generation: expected_generation,
        },
    };
    let version = match worker.execute(plugin, &root, &operation.operation_id, plan) {
        Ok(version) => version.or_else(|| reg.current.map(|item| item.release.version)),
        Err(error) => {
            // Only a durable terminal receipt can resolve a racing cancellation.
            if cancelled.is_cancelled()
                && store::read(&root).is_ok_and(|mut records| {
                    records
                        .operation(&operation.operation_id)
                        .is_ok_and(|op| op.status == "cancelled")
                })
            {
                return Ok(
                    json!({"status":"cancelled","operationId":operation.operation_id,
                    "registrationId":plugin.registration_id(),"action":action}),
                );
            }
            return Err(error);
        }
    };
    Ok(json!({
        "status":"succeeded","registrationId": plugin.registration_id(), "action": action,
        "version": version, "operationId": operation.operation_id,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use Action::*;

    #[test]
    fn setup_can_only_install_a_missing_plugin_or_reenable_an_existing_one() {
        let mut reg = Registry::default();
        assert!(allowed(Install, &reg, false, true));
        assert!(!allowed(Install, &reg, false, false));
        assert!(!allowed(Install, &reg, true, true));
        assert!(!allowed(Enable, &reg, false, false));
        assert!(allowed(Enable, &reg, true, false));
        assert!(!allowed(Enable, &reg, true, true));
        reg.removed = true;
        assert!(!allowed(Install, &reg, false, true));
        assert!(!allowed(Enable, &reg, true, false));
        reg.removed = false;
        reg.generation = 1;
        assert!(!allowed(Install, &reg, false, true));
        reg.generation = 0;
        reg.current = Some(serde_json::from_value(json!({
            "instance":"a".repeat(32),
            "release":{
                "version":"1.0.0","target":"test","sha256":"0".repeat(64),
                "size":1,"executableSha256":"1".repeat(64),"executableSize":1,"manifest":"fixture"
            }
        })).unwrap());
        assert!(!allowed(Install, &reg, false, true));
        assert!(allowed(Enable, &reg, false, false));
        for action in [Repair, Restore, Disable, Remove, Rollback, Update] {
            assert!(!allowed(action, &reg, false, true));
            assert!(!allowed(action, &reg, false, false));
        }
        reg.previous = reg.current.take();
        assert!(!allowed(Install, &reg, false, true));
        assert!(!allowed(Enable, &reg, false, false));
    }

    #[test]
    fn setup_approval_is_bound_to_registration_preferences_and_available_sources() {
        let reg = Registry::default();
        let before = json!({"plugins.sources":"[]","plugins.disabled":"[]"});
        let key = |plugin, rev, data: &Value| fingerprint(plugin, &reg, rev, data).unwrap();
        let selected = NativePlugin::Arxiv;
        let expected = key(selected, 17, &before);
        assert_ne!(expected, key(NativePlugin::Pdf, 17, &before));
        assert_ne!(expected, key(selected, 18, &before));
        for setting in [
            "plugins.sources",
            "plugins.disabled",
            "skills.mounts",
            "agent.permissions.networkRead",
        ] {
            let mut changed = before.clone();
            changed[setting] = json!("changed");
            assert_ne!(expected, key(selected, 17, &changed));
        }
        let mut unrelated = before;
        unrelated["ui.theme"] = json!("dark");
        assert_eq!(expected, key(selected, 17, &unrelated));
    }
}
