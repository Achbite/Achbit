#[cfg(test)]
mod model_defaults_tests;
mod response_style;
pub(crate) use response_style::response_style;

use crate::prelude::*;
use crate::*;

pub(crate) async fn workspace_sandbox_setup(ReadyState(state): ReadyState) -> Json<ApiResponse> {
    #[cfg(windows)]
    {
        let result = tokio::task::spawn_blocking(
            achbit_kernel_runtime::workspace_sandbox::windows::request_setup,
        )
        .await;
        achbit_kernel_runtime::workspace_sandbox::invalidate_probe();
        match result {
            Ok(Ok(())) => {}
            Ok(Err(error)) => return ApiResponse::error("workspace_sandbox_setup_failed", error),
            Err(error) => {
                return ApiResponse::error("workspace_sandbox_setup_failed", error.to_string())
            }
        }
        let revision = state.gui.lock().expect("gui state lock").user_settings
            ["agent.environmentRevision"]
            .as_u64()
            .unwrap_or(0)
            + 1;
        user_settings_patch(
            ReadyState(state),
            Json(json!({"patches":{"agent.environmentRevision": revision}})),
        )
        .await
    }
    #[cfg(not(windows))]
    {
        let _ = state;
        ApiResponse::error(
            "workspace_sandbox_setup_not_applicable",
            "Windows sandbox initialization is available on Windows hosts.",
        )
    }
}

fn setting_activates_at_next_run(key: &str) -> bool {
    // agent.subagents.* are new-conversation defaults, not pending changes to existing runs.
    if key == "plugins.services" || crate::local_agent_plugins::REGISTRATION_KEYS.contains(&key) {
        return false;
    }
    key.starts_with("skills.")
        || key.starts_with("mcp.")
        || key.starts_with("plugins.")
        || key.starts_with("agent.web.search.")
        || key.starts_with("agent.documents.")
        || key == "agent.systemPrompt"
        || key.starts_with(response_style::PREFIX)
        || key.starts_with("agent.approvalReview.")
        || key.starts_with("agent.contextManagement.")
        || key.starts_with("agent.permissions.")
        || key.starts_with("agent.windows.")
        || key == "agent.environmentRevision"
        || key == "agent.projectEnvironments"
}

pub(crate) async fn user_settings_get(ReadyState(state): ReadyState) -> Json<ApiResponse> {
    let _transition = match state.local_agent.runtime_transition() {
        Ok(guard) => guard,
        Err(error) => return ApiResponse::error("runtime_transition_lock_failed", error),
    };
    let runtime_settings = match state.local_agent.active_runtime_settings() {
        Ok(settings) => settings,
        Err(error) => {
            return ApiResponse::error("active_runtime_settings_unavailable", error);
        }
    };
    let (settings, store_path) = {
        let gui = state.gui.lock().expect("gui state lock");
        let current = match crate::managed_plugins::preferences(&gui.paths.settings_path) {
            Ok(settings) => settings,
            // A failed save must leave the last published view readable. Mutations
            // and execution still require a fresh, successful read of the file.
            Err(message) => {
                eprintln!("User settings unavailable, showing last published settings: {message}");
                gui.user_settings.clone()
            }
        };
        (current, gui.paths.settings_path.clone())
    };
    // Environment probes can launch a login shell. Keep the runtime transition
    // stable without holding the catalog's GUI lock while those probes finish.
    let mut environment = match crate::session_environment::prepare(&settings, None, false) {
        Ok(value) => value,
        Err(message) => return ApiResponse::error("session_environment_invalid", message),
    };
    if crate::session_environment::selectable_windows_sandbox() {
        environment["windowsSandboxSelectable"] = Value::Bool(true);
    }
    ApiResponse::ok(json!({
        "environment": environment,
        "settings": settings,
        "runtimeSettings": runtime_settings,
        "storePath": store_path.to_string_lossy()
    }))
}

/// Subscribe before ready so a concurrent management operation cannot be missed.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SettingsEventsQuery {
    client_id: Option<String>,
}
pub(crate) async fn user_settings_events(
    ReadyState(state): ReadyState,
    Query(query): Query<SettingsEventsQuery>,
) -> Response {
    use axum::response::{sse::Event, Sse};
    let mut changes = state
        .gui
        .lock()
        .expect("gui state lock")
        .settings_changes
        .subscribe();
    let lease = if let Some(client_id) = query.client_id {
        if client_id.is_empty() || client_id.len() > 128 {
            return ApiResponse::error("plugin_client_invalid", "Invalid client ID")
                .into_response();
        }
        let mut gui = state.gui.lock().expect("gui state lock");
        if gui.ui_plugin_clients.contains_key(&client_id) {
            return ApiResponse::error("plugin_client_duplicate", "Client already connected")
                .into_response();
        }
        gui.ui_plugin_clients.insert(client_id.clone(), None);
        Some(crate::plugin_management::UiRuntimeLease {
            gui: state.gui.clone(),
            client_id,
        })
    } else {
        None
    };
    let stream = async_stream::stream! {
        let _lease = lease;
        let shutdown = crate::wait_for_host_shutdown();
        tokio::pin!(shutdown);
        yield Ok::<_, std::convert::Infallible>(Event::default().event("ready").data("{}"));
        loop {
            let changed = tokio::select! { biased; _ = &mut shutdown => break, changed = changes.changed() => changed };
            if changed.is_err() { break; }
            yield Ok(Event::default().event("change").data("{}"));
        }
    };
    Sse::new(stream)
        .keep_alive(axum::response::sse::KeepAlive::default())
        .into_response()
}

pub(crate) async fn user_settings_patch(
    ReadyState(state): ReadyState,
    Json(body): Json<Value>,
) -> Json<ApiResponse> {
    match tokio::task::spawn_blocking(move || apply_user_settings_patch(state, body)).await {
        Ok(response) => response,
        Err(error) => ApiResponse::error("user_settings_update_failed", error.to_string()),
    }
}

fn apply_user_settings_patch(state: AppState, body: Value) -> Json<ApiResponse> {
    let transition = match state.local_agent.runtime_transition() {
        Ok(transition) => transition,
        Err(error) => return ApiResponse::error("runtime_transition_lock_failed", error),
    };
    apply_user_settings_patch_locked(&state, transition, body, None)
}

/// Transfer the installation guard to the settings owner through publication.
pub(crate) fn apply_user_settings_patch_locked(
    state: &AppState,
    transition: std::sync::MutexGuard<'_, ()>,
    body: Value,
    service_id: Option<&str>,
) -> Json<ApiResponse> {
    publish_settings(
        &state.gui,
        &state.local_agent,
        transition,
        body,
        service_id,
        || crate::session_service::resolve_node().map_err(|e| e.message),
    )
}

pub(crate) fn publish_settings(
    gui_state: &Mutex<GuiState>,
    runtime: &crate::local_agent_api::LocalAgentRuntime,
    transition: std::sync::MutexGuard<'_, ()>,
    body: Value,
    service_id: Option<&str>,
    node: fn() -> Result<PathBuf, String>,
) -> Json<ApiResponse> {
    // The transition guard serializes this Host. Other writers can change
    // the file between GUI refreshes, so derive single-item edits from the
    // same snapshot that publication compares under the settings lock.
    let settings_path = gui_state
        .lock()
        .expect("gui state lock")
        .paths
        .settings_path
        .clone();
    let (previous_raw, previous) = match crate::managed_plugins::preference_snapshot(&settings_path)
    {
        Ok(settings) => settings,
        Err(message) => return ApiResponse::error("write_settings_failed", message),
    };
    let mcp_patch;
    let patches = if let Some(change) = body.get("mcpServerChange") {
        if body.get("patches").is_some() {
            return ApiResponse::error("invalid_user_settings", "Send the MCP change separately.");
        }
        mcp_patch = match crate::local_agent_mcp::change_server(&previous, change) {
            Ok(servers) => json!({"mcp.servers": servers}),
            Err(error) => return ApiResponse::error(error.code, error.message),
        };
        &mcp_patch
    } else {
        &body["patches"]
    };
    let Some(patch_object) = patches.as_object() else {
        return ApiResponse::error(
            "invalid_user_settings",
            "Settings patch must be a JSON object.",
        );
    };
    if let Err(message) = crate::session_environment::project_environment_setting(patches) {
        return ApiResponse::error("invalid_agent_runtime_settings", message);
    }
    let next_settings = {
        if let Some(expected) = body.get("expectedPluginSources") {
            let Some(sources) = expected.as_object() else {
                return ApiResponse::error(
                    "invalid_user_settings",
                    "Expected plugin sources must be an object.",
                );
            };
            if sources
                .iter()
                .any(|(key, value)| !patch_object.contains_key(key) || &previous[key] != value)
            {
                return ApiResponse::error(
                    "plugin_sources_changed",
                    "Plugin sources changed. Refresh before saving.",
                );
            }
        }
        // The editor replaces the whole map. Compare its raw snapshot (including
        // legacy objects) under the same transition guard that publishes the write.
        if let Some(expected) = body.get("expectedProjectEnvironments") {
            let key = "agent.projectEnvironments";
            if !patch_object.contains_key(key) {
                return ApiResponse::error(
                    "invalid_user_settings",
                    "Expected project environments require a project environments patch.",
                );
            }
            let matches = if expected.is_null() {
                previous_raw.get(key).is_none()
            } else {
                previous.get(key) == Some(expected)
            };
            if !matches {
                return ApiResponse::error(
                    "project_environments_changed",
                    "Project settings changed. Review them before saving.",
                );
            }
        }
        let mut next = previous;
        merge_object(&mut next, patches);
        next
    };
    if let Err(message) = validate_agent_runtime_settings(&next_settings) {
        return ApiResponse::error("invalid_agent_runtime_settings", message);
    }
    let service_sources = if patch_object.contains_key("plugins.services") {
        match crate::service_plugins::sources(&next_settings) {
            Ok(sources) => Some(sources),
            Err(error) => return ApiResponse::error("invalid_service_plugins", error),
        }
    } else {
        None
    };
    if next_settings["agent.subagents.enabled"].as_bool() == Some(true)
        && [
            "agent.subagents.enabled",
            "agent.subagents.profileId",
            "agent.subagents.reasoningEffort",
        ]
        .iter()
        .any(|key| patch_object.contains_key(*key))
    {
        let profile_id = next_settings["agent.subagents.profileId"]
            .as_str()
            .unwrap_or("");
        let effort = next_settings["agent.subagents.reasoningEffort"]
            .as_str()
            .filter(|value| !value.is_empty());
        // An empty profile follows the owning Session's bound Run at delegation time.
        if !profile_id.is_empty() {
            let gui = gui_state.lock().expect("gui state lock");
            if let Err(message) =
                crate::local_agent_provider_runtime::ProviderRuntimeRegistry::prepare(
                    &gui,
                    Some(profile_id),
                    effort,
                )
            {
                return ApiResponse::error("subagent_profile_unavailable", message);
            }
        }
    }
    let changed_keys = patch_object.keys().cloned().collect::<Vec<_>>();
    let has_next_run_activation = changed_keys
        .iter()
        .any(|key| setting_activates_at_next_run(key));
    let immediate_patch = Value::Object(
        patch_object
            .iter()
            .filter(|(key, _)| !setting_activates_at_next_run(key))
            .map(|(key, value)| (key.clone(), value.clone()))
            .collect(),
    );
    let (starts, failure, target) = {
        let mut gui = match gui_state.lock() {
            Ok(gui) => gui,
            Err(_) => {
                return ApiResponse::error(
                    "settings_publication_lock_failed",
                    "Settings state lock is poisoned.",
                )
            }
        };
        let data = gui.paths.directories.data_dir.clone();
        let mut stopped = crate::service_plugins::StoppedServices::default();
        let publish = (|| {
            if let Some(sources) = &service_sources {
                gui.service_plugins
                    .prepare(sources, &mut stopped)
                    .map_err(|error| ("service_plugin_stop_failed", error))?;
            }
            runtime
                .publish_runtime_settings(&immediate_patch, || {
                    let persist = || {
                        crate::managed_plugins::publish_preferences(
                            &settings_path,
                            &previous_raw,
                            patches,
                            body.get("expectedDisabledPlugins"),
                            body.get("expectedReaderRevision").and_then(Value::as_u64).map(|revision| {
                                let plugin=match body.get("expectedRegistrationId") {
                                    None=>achbit_host_connection::plugin_artifact::NativePlugin::Pdf,
                                    Some(id)=>id.as_str().and_then(achbit_host_connection::plugin_artifact::NativePlugin::from_registration)
                                       .ok_or("Unknown native plugin registration")?,
                                };
                                Ok::<_,String>((plugin,revision))
                            }).transpose()?,
                        )
                    };
                    let denied = |key: &str| patch_object.get(key) == Some(&json!("deny"));
                    let network = denied("agent.permissions.networkRead");
                    let external = denied("agent.permissions.external");
                    if network || external {
                        crate::collaboration::network::publish_global_deny(
                            &gui.paths.catalog_store_path,
                            &gui.paths.session_store_path,
                            network,
                            external,
                            persist,
                        )
                    } else {
                        persist()
                    }
                })
                .map_err(|error| ("write_settings_failed", error))
        })();
        match publish {
            Err(failure) => {
                refresh_disabled_plugins(&mut gui);
                (
                    gui.service_plugins.restore(stopped, &data, node),
                    Some(failure),
                    None,
                )
            }
            Ok(()) => {
                gui.user_settings = next_settings.clone();
                gui.settings_changes.send_replace(());
                if patch_object.contains_key("agent.permissions.networkRead") {
                    crate::collaboration::notify_changes();
                }
                let starts = service_sources
                    .as_ref()
                    .map(|sources| gui.service_plugins.activate_with_node(sources, &data, node))
                    .unwrap_or_default();
                let target = service_id.and_then(|id| gui.service_plugins.activation(id));
                (starts, None, target)
            }
        }
    };
    // The registry and settings are coherent. Only this request waits for the
    // supervised processes. A later disable can cancel an unfinished handshake.
    drop(transition);
    if let Some((code, mut error)) = failure {
        for restart in starts.wait() {
            error.push_str(&format!("; restore {restart}"));
        }
        return ApiResponse::error(code, error);
    }
    // A repeated enable joins only the requested supervisor, even if it was
    // launched by an earlier request or by Host startup.
    if let Some(activation) = &target {
        activation.wait();
    } else {
        starts.wait();
    }
    // A saved registration keeps its failed startup visible in service status.
    // Another settings transaction may have committed while we waited.
    let mut data = json!({
        "changedKeys": changed_keys,
        "activation": if has_next_run_activation { "nextRun" } else if changed_keys.iter().any(|key| crate::local_agent_plugins::REGISTRATION_KEYS.contains(&key.as_str())) { "nextRequest" } else { "immediate" }
    });
    data["settings"] = if service_sources.is_some() {
        let gui = gui_state.lock().expect("gui state lock");
        if let Some(id) = service_id {
            data["application"] = match target {
                Some(activation) => {
                    gui.service_plugins
                        .receipt(id, &activation, &gui.paths.directories.data_dir)
                }
                None => json!({"status":"failed","error":"Service activation missing"}),
            };
        }
        gui.user_settings.clone()
    } else {
        next_settings
    };
    ApiResponse::ok(data)
}

// Another writer may have committed a disable while this save was pending.
// Keep discovery in sync with launch checks without publishing the failed patch.
fn refresh_disabled_plugins(gui: &mut GuiState) {
    let Ok(current) = crate::managed_plugins::preferences(&gui.paths.settings_path) else {
        return;
    };
    if gui.user_settings["plugins.disabled"] != current["plugins.disabled"] {
        gui.user_settings["plugins.disabled"] = current["plugins.disabled"].clone();
        gui.settings_changes.send_replace(());
    }
}

/// Publish the complete last-edited root preference from one committed Session projection.
/// The settings documents keep their existing owners; readers see both updates together.
/// On a second-file failure compensate the first and preserve both errors if compensation fails.
pub(crate) fn save_conversation_defaults(
    state: &AppState,
    projection: &Value,
) -> Result<(), String> {
    let model = &projection["modelSettings"];
    crate::local_agent_store::validate_model_settings(model)
        .map_err(|error| format!("{}: {}", error.code, error.message))?;
    let subagents = match projection.get("subagentSettings") {
        Some(value) => value.clone(),
        None => crate::local_agent_api::subagent_defaults(&default_user_settings())
            .map_err(|error| format!("{}: {}", error.code, error.message))?,
    };
    crate::local_agent_store::validate_subagent_settings(&subagents)
        .map_err(|error| format!("{}: {}", error.code, error.message))?;
    let patch = Value::Object(
        subagents
            .as_object()
            .expect("validated settings")
            .iter()
            .map(|(field, value)| (format!("agent.subagents.{field}"), value.clone()))
            .collect(),
    );
    let _transition = state.local_agent.runtime_transition()?;
    let mut gui = state
        .gui
        .lock()
        .map_err(|_| "settings_publication_lock_failed")?;
    let (previous_raw, mut settings) =
        crate::managed_plugins::preference_snapshot(&gui.paths.settings_path)?;
    let previous_profiles = gui.llm_profiles.usable()?;
    let mut profiles = previous_profiles.clone();
    let profile = profiles["profiles"]
        .as_array_mut()
        .expect("validated profiles")
        .iter_mut()
        .find(|item| item["id"] == model["profileId"] && item["enabled"] == true)
        .ok_or_else(|| format!("llm_profile_unavailable: {}", model["profileId"]))?;
    if let Some(effort) = model["reasoningEffortOverride"].as_str() {
        if profile["thinking"] == "disabled" {
            return Err("Reasoning effort is unavailable for this profile".into());
        }
        profile["reasoningEffort"] = json!(effort);
    }
    profiles["defaultProfileId"] = model["profileId"].clone();
    crate::llm_profiles::validate_llm_profile_store(&profiles)?;

    // Compare with the disk snapshot, not the GUI cache. Keep absent defaults
    // absent on disk, but publish the full selection to the running Host.
    let mut changes = patch.clone();
    changes
        .as_object_mut()
        .expect("subagent patch")
        .retain(|key, value| settings.get(key) != Some(value));
    merge_object(&mut settings, &patch);
    validate_agent_runtime_settings(&settings)?;
    if subagents["enabled"] == true {
        if let Some(id) = subagents["profileId"].as_str().filter(|id| !id.is_empty()) {
            crate::local_agent_provider_runtime::ProviderRuntimeRegistry::prepare(
                &gui,
                Some(id),
                subagents["reasoningEffort"]
                    .as_str()
                    .filter(|effort| !effort.is_empty()),
            )
            .map_err(|cause| format!("subagent_profile_unavailable: {cause}"))?;
        }
    }
    if let Err(error) = state.local_agent.publish_runtime_settings(&patch, || {
        persist_conversation_defaults(&gui, previous_profiles, &profiles, &previous_raw, &changes)
    }) {
        refresh_disabled_plugins(&mut gui);
        return Err(error);
    }
    gui.llm_profiles = crate::llm_profiles::LlmProfileStore::Ready(profiles);
    gui.user_settings = settings;
    gui.settings_changes.send_replace(());
    Ok(())
}

fn persist_conversation_defaults(
    gui: &GuiState,
    previous_profiles: &Value,
    profiles: &Value,
    previous_raw: &Value,
    changes: &Value,
) -> Result<(), String> {
    let _writer = model_connections::begin_profile_edit(gui, false)?;
    let model_changed = previous_profiles != profiles;
    if model_changed {
        atomic_write_json(&gui.paths.llm_profiles_path, profiles)?;
    }
    if let Err(error) = crate::managed_plugins::publish_preferences(
        &gui.paths.settings_path,
        previous_raw,
        changes,
        None,
        None,
    ) {
        if model_changed {
            rollback_model_defaults(&gui.paths.llm_profiles_path, profiles, previous_profiles)
                .map_err(|rollback| {
                    format!("{error}; model defaults rollback failed: {rollback}")
                })?;
        }
        return Err(error);
    }
    Ok(())
}

fn rollback_model_defaults(path: &FsPath, written: &Value, previous: &Value) -> Result<(), String> {
    if read_optional_json_file(path)?.as_ref() != Some(written) {
        return Err(
            "Model configuration changed during rollback. The newer file is retained.".into(),
        );
    }
    atomic_write_json(path, previous)
}

fn select_default_profile(gui: &mut GuiState, id: &str) -> Result<(), String> {
    let _writer = model_connections::begin_profile_edit(gui, false)?;
    gui.llm_profiles
        .select_default(&gui.paths.llm_profiles_path, id)
}

pub(crate) async fn llm_profiles_get(State(state): State<HostState>) -> Json<ApiResponse> {
    let gui = state.gui.lock().expect("gui state lock");
    gui.llm_profiles
        .settings_response(&gui.paths.llm_profiles_path)
}

pub(crate) async fn llm_profiles_patch(
    ReadyState(state): ReadyState,
    Json(body): Json<Value>,
) -> Json<ApiResponse> {
    let _transition = match state.local_agent.runtime_transition() {
        Ok(value) => value,
        Err(error) => return ApiResponse::error("runtime_transition_lock_failed", error),
    };
    let mut gui = state.gui.lock().expect("gui state lock");
    let result = (|| -> Result<Value, String> {
        let object = body.as_object().ok_or("Model update must be an object.")?;
        if object.keys().any(|key| {
            !matches!(
                key.as_str(),
                "profiles" | "profile" | "removeProfileId" | "defaultProfileId"
            )
        }) {
            return Err("Unknown model update field.".into());
        }
        if object.len() == 1 && object.contains_key("defaultProfileId") {
            select_default_profile(
                &mut gui,
                body["defaultProfileId"].as_str().ok_or("Select a model.")?,
            )?;
        } else {
            let expanded = expand_profile_edit(&gui.llm_profiles, body)?;
            let mut next = crate::model_connections::document(&gui)?;
            next["profiles"] = expanded["profiles"].clone();
            next["defaultProfileId"] = expanded["defaultProfileId"].clone();
            crate::model_connections::store(&mut gui, next, None)?;
        }
        crate::model_connections::document(&gui)
    })();
    match result {
        Ok(value) => ApiResponse::ok(value),
        Err(error) => ApiResponse::error("llm_profile_save_failed", error),
    }
}

pub(crate) async fn llm_probe(
    ReadyState(state): ReadyState,
    Json(body): Json<Value>,
) -> Json<ApiResponse> {
    let started = now_millis();
    let profile_id = body.get("profileId").and_then(Value::as_str);
    let profile = {
        let gui = state.gui.lock().expect("gui state lock");
        crate::local_agent_provider_runtime::ProviderRuntimeRegistry::prepare(
            &gui, profile_id, None,
        )
        .map(|binding| binding.profile())
    };
    let mut profile = match profile {
        Ok(profile) => profile,
        Err(error) => {
            return ApiResponse::ok(json!({
                "ok": false,
                "provider": "openaiCompatible",
                "error": error
            }))
        }
    };
    if let Err(error) = crate::model_auth::authorize(&state, &mut profile).await {
        return ApiResponse::error("provider_authentication_failed", error);
    }
    let mut usage_call = match state
        .model_usage
        .begin(&profile, &json!({"profileId":profile_id,"purpose":"probe"}))
    {
        Ok(call) => call,
        Err(error) => return ApiResponse::error("usage_record_failed", error),
    };
    match probe_llm_profile_stream(
        &state.local_agent.provider_transport.client,
        &profile,
        &mut usage_call,
    )
    .await
    {
        Ok(output) => ApiResponse::ok(json!({
            "ok": output.response_present,
            "provider": profile.kind,
            "model": profile.model,
            "latencyMs": now_millis().saturating_sub(started),
            "reasoningPresent": output.reasoning_present,
            "responsePresent": output.response_present,
            "nativeCompletion": {
                "providerKind": output.provider_kind,
                "terminalSignal": output.terminal_signal,
                "finishReason": output.finish_reason
            }
        })),
        Err(error) => {
            let mut result = json!({
                "ok": false,
                "provider": profile.kind,
                "model": profile.model,
                "latencyMs": now_millis().saturating_sub(started),
                "error": error.safe_message(),
                "errorCode": error.code
            });
            if let Some(http_status) = error.http_status {
                result["httpStatus"] = json!(http_status);
            }
            ApiResponse::ok(result)
        }
    }
}

const PREVENT_IDLE_SLEEP: &str = "workbench.preventIdleSleep";
const DEFAULT_PREVENT_IDLE_SLEEP: bool = true;

pub(crate) fn prevent_idle_sleep(settings: &Value) -> Result<bool, String> {
    match settings.get(PREVENT_IDLE_SLEEP) {
        None => Ok(DEFAULT_PREVENT_IDLE_SLEEP), // A reset removes the override.
        Some(value) => value
            .as_bool()
            .ok_or_else(|| format!("{PREVENT_IDLE_SLEEP} must be a boolean.")),
    }
}

pub(crate) fn default_user_settings() -> Value {
    let mut settings = json!({
        "workbench.language": "zh-CN",
        (PREVENT_IDLE_SLEEP): DEFAULT_PREVENT_IDLE_SLEEP,
        "workbench.styleTokenOverrides": "{}",
        "workbench.uiPlugins": "[]",
        "agent.systemPrompt": "",
        "agent.approvalReview.profileId": "",
        "agent.approvalReview.reasoningEffort": "",
        "agent.subagents.enabled": false,
        "agent.subagents.profileId": "",
        "agent.subagents.reasoningEffort": "",
        "agent.subagents.maxConcurrent": 4,
        "agent.subagents.maxCallsPerRun": 16,
        "agent.subagents.maxMembersPerSession": 4,
        "agent.subagents.allowMemberAnalysis": true,
        "agent.subagents.allowFullConfiguration": false,
        "agent.subagents.presets": "[]",
        "agent.minimalMode": false,
        "agent.contextManagement.enabled": false,
        "agent.contextManagement.thresholdTokens": 500_000,
        "agent.responseLanguage": "auto",
        "agent.windows.shell": "auto",
        "agent.windows.sandbox": "windows-lpac",
        "agent.windows.gitBashPath": "",
        "agent.environmentRevision": 0,
        "agent.projectEnvironments": "{}",
        "agent.permissions.workspaceMutation": "allow",
        "agent.permissions.engineeringDecisions": "ask",
        "agent.permissions.shell": "ask",
        "agent.permissions.shellAccess": "workspace",
        "agent.permissions.commandRules": "[]",
        "agent.permissions.runtimeReadRoots": [],
        "agent.permissions.networkRead": "allow",
        "agent.permissions.external": "ask",
        "agent.permissions.commandDenylist": crate::command_denylist::DEFAULT_COMMANDS,
        "agent.web.search.endpointTemplate": "",
        "agent.web.search.authHeaderName": "Authorization",
        "agent.web.search.authSecretRef": "",
        "skills.autoLoad": true,
        "skills.mounts": "[]",
        "mcp.autoLoad": false,
        "mcp.servers": "[]",
        "plugins.sources": "[]",
        "plugins.services": "[]",
        "plugins.disabled": "[]",
        "gui.colorTheme": "light",
        "gui.fontFamily": "system",
        "gui.composerPet": "off",
        "gui.composerPetSize": 100,
        "gui.accentColor": "blue",
        "gui.navigationDensity": "comfortable",
        "gui.showContextRail": true,
        "gui.usageWidget.enabled": true,
        "gui.usageWidget.visibility": "summary",
        "gui.usageWidget.currency": "USD",
        "gui.showReasoning": false,
        "gui.completionSound.foreground": false
    });
    response_style::add_defaults(&mut settings);
    settings
}

/// Preserve the saved text verbatim; an unset or blank preference contributes no instruction.
pub(crate) fn user_system_prompt(settings: &Value) -> Result<Option<&str>, String> {
    let Some(value) = settings.get("agent.systemPrompt") else {
        return Ok(None);
    };
    let prompt = value
        .as_str()
        .ok_or_else(|| "agent.systemPrompt must be a string.".to_string())?;
    if prompt.len() > 64 * 1024 {
        return Err("agent.systemPrompt exceeds the 65536-byte limit.".to_string());
    }
    Ok((!prompt.trim().is_empty()).then_some(prompt))
}

pub(crate) fn validate_agent_runtime_settings(settings: &Value) -> Result<(), String> {
    prevent_idle_sleep(settings)?;
    if let Some(presets) = settings.get("agent.subagents.presets") {
        let valid = presets
            .as_str()
            .and_then(|encoded| serde_json::from_str::<Value>(encoded).ok());
        if valid.as_ref().is_none_or(|value| !value.is_array()) {
            return Err("Subagent presets must be a JSON array.".into());
        }
    }
    for key in [
        "agent.subagents.enabled",
        "agent.minimalMode",
        "agent.contextManagement.enabled",
        "agent.subagents.allowMemberAnalysis",
        "agent.subagents.allowFullConfiguration",
    ] {
        if settings.get(key).is_some_and(|value| !value.is_boolean()) {
            return Err(format!("{key} must be a boolean."));
        }
    }
    for key in [
        "agent.subagents.maxConcurrent",
        "agent.contextManagement.thresholdTokens",
        "agent.subagents.maxCallsPerRun",
        "agent.subagents.maxMembersPerSession",
    ] {
        if settings.get(key).is_some_and(|value| {
            value
                .as_u64()
                .is_none_or(|number| number == 0 || number > 9_007_199_254_740_991)
        }) {
            return Err(format!(
                "{key} must be an exactly representable positive integer."
            ));
        }
    }
    if settings
        .get("agent.subagents.profileId")
        .is_some_and(|value| {
            value.as_str().is_none_or(|id| {
                id.trim() != id || id.len() > 128 || id.chars().any(char::is_control)
            })
        })
    {
        return Err("agent.subagents.profileId must be a valid model ID or empty string.".into());
    }
    if settings
        .get("agent.subagents.reasoningEffort")
        .is_some_and(|value| {
            !matches!(
                value.as_str(),
                Some("" | "low" | "medium" | "high" | "xhigh" | "max")
            )
        })
    {
        return Err(
            "Subagent reasoning effort must be low, medium, high, xhigh, max or an empty string."
                .into(),
        );
    }
    if settings
        .get("gui.usageWidget.currency")
        .is_some_and(|value| !matches!(value.as_str(), Some("USD" | "CNY")))
    {
        return Err("gui.usageWidget.currency must be USD or CNY.".into());
    }
    if settings
        .get("agent.approvalReview.profileId")
        .is_some_and(|value| {
            value.as_str().is_none_or(|id| {
                id.trim() != id || id.len() > 128 || id.chars().any(char::is_control)
            })
        })
    {
        return Err(
            "agent.approvalReview.profileId must be a valid model ID or empty string.".into(),
        );
    }
    if settings
        .get("agent.approvalReview.reasoningEffort")
        .is_some_and(|value| {
            !matches!(
                value.as_str(),
                Some("" | "low" | "medium" | "high" | "xhigh" | "max")
            )
        })
    {
        return Err(
            "Approval reasoning effort must be low, medium, high, xhigh, max or an empty string."
                .into(),
        );
    }
    crate::local_agent_kernel::LocalAgentPermissionPolicy::from_settings(settings)
        .map_err(|error| error.message)?;
    crate::session_environment::response_language_setting(settings)?;
    crate::session_environment::validate_settings(settings)?;
    if let Some(object) = settings.as_object() {
        for key in object
            .keys()
            .filter(|key| key.starts_with("agent.permissions."))
        {
            if !matches!(
                key.as_str(),
                "agent.permissions.workspaceMutation"
                    | "agent.permissions.engineeringDecisions"
                    | "agent.permissions.networkRead"
                    | "agent.permissions.external"
                    | "agent.permissions.commandDenylist"
                    | "agent.permissions.shell"
                    | "agent.permissions.shellAccess"
                    | "agent.permissions.commandRules"
                    | "agent.permissions.runtimeReadRoots"
            ) {
                return Err(format!("{key} is not an agent runtime permission setting."));
            }
        }
    }
    user_system_prompt(settings)?;
    response_style(settings)?;
    if let Some(value) = settings.get("agent.permissions.workspaceMutation") {
        if !matches!(value.as_str(), Some("plan" | "review" | "allow")) {
            return Err(
                "agent.permissions.workspaceMutation must be plan, review or allow.".to_string(),
            );
        }
    }
    if let Some(value) = settings.get("agent.permissions.engineeringDecisions") {
        if !matches!(value.as_str(), Some("ask" | "delegate")) {
            return Err(
                "agent.permissions.engineeringDecisions must be ask or delegate.".to_string(),
            );
        }
    }
    for key in [
        "agent.web.search.endpointTemplate",
        "agent.web.search.authHeaderName",
        "agent.web.search.authSecretRef",
    ] {
        if settings.get(key).is_some_and(|value| !value.is_string()) {
            return Err(format!("{key} must be a string."));
        }
    }
    Ok(())
}

#[cfg(test)]
mod context_management_tests {
    use super::*;

    #[test]
    fn idle_sleep_preference_defaults_on_and_applies_immediately() {
        let key = "workbench.preventIdleSleep";
        let mut settings = default_user_settings();
        assert_eq!(settings[key], true);
        assert!(!setting_activates_at_next_run(key));
        settings[key] = json!(false);
        validate_agent_runtime_settings(&settings).unwrap();
        assert!(!prevent_idle_sleep(&settings).unwrap());
        merge_object(&mut settings, &json!({(key): null}));
        assert!(prevent_idle_sleep(&settings).unwrap());
        for invalid in [json!("false"), json!(0), Value::Null] {
            settings[key] = invalid;
            assert!(validate_agent_runtime_settings(&settings).is_err());
        }
    }

    #[test]
    fn automatic_context_defaults_and_next_run_validation() {
        let defaults = default_user_settings();
        for key in [
            "agent.contextManagement.enabled",
            "agent.contextManagement.thresholdTokens",
        ] {
            assert!(setting_activates_at_next_run(key));
        }
        for key in [
            "agent.subagents.enabled",
            "agent.subagents.allowFullConfiguration",
        ] {
            assert!(!setting_activates_at_next_run(key));
        }
        assert_eq!(defaults["agent.contextManagement.enabled"], false);
        assert_eq!(defaults["agent.contextManagement.thresholdTokens"], 500_000);
        validate_agent_runtime_settings(&defaults).unwrap();
        let mut configured = defaults.clone();
        configured["agent.contextManagement.enabled"] = json!(true);
        configured["agent.contextManagement.thresholdTokens"] = json!(250_000);
        validate_agent_runtime_settings(&configured).unwrap();
        for invalid in [json!(0), json!(-1), json!(1.5), json!("500k")] {
            configured["agent.contextManagement.thresholdTokens"] = invalid;
            assert!(validate_agent_runtime_settings(&configured).is_err());
        }
        configured["agent.contextManagement.thresholdTokens"] = json!(500_000);
        configured["agent.contextManagement.enabled"] = json!("true");
        assert!(validate_agent_runtime_settings(&configured).is_err());
        merge_object(
            &mut configured,
            &json!({"agent.contextManagement.enabled": null, "agent.contextManagement.thresholdTokens": null}),
        );
        validate_agent_runtime_settings(&configured).unwrap();
        assert!(configured.get("agent.contextManagement.enabled").is_none());
        assert!(configured
            .get("agent.contextManagement.thresholdTokens")
            .is_none());
    }
}

/// The persisted run receives the same permission defaults as Kernel admission.
pub(crate) fn permission_settings(settings: &Value) -> Value {
    let defaults = default_user_settings();
    Value::Object(
        defaults
            .as_object()
            .expect("settings defaults")
            .iter()
            .filter(|(key, _)| key.starts_with("agent.permissions."))
            .map(|(key, default)| (key.clone(), settings.get(key).unwrap_or(default).clone()))
            .collect(),
    )
}
