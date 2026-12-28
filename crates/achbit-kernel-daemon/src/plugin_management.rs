//! Shared GUI/CLI management over the existing installation, settings and runtime owners.
use crate::prelude::*;
use crate::{ApiResponse, AppState, ReadyState};
use achbit_host_connection::plugin_artifact::{inspect_plugin, registered_ui_manifest_id};

const SOURCES: &[(&str, &str)] = &[
    ("cli", "plugins.sources"),
    ("service", "plugins.services"),
    ("ui", "workbench.uiPlugins"),
    ("guidance", "skills.mounts"),
];

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct InspectRequest {
    path: String,
}

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "camelCase", deny_unknown_fields)]
pub(crate) enum ManageRequest {
    Enable { target: String },
    Disable { target: String },
    Remove { target: String },
    Update { target: String, path: String },
}

pub(crate) async fn inspect(
    ReadyState(_state): ReadyState,
    Json(request): Json<InspectRequest>,
) -> Json<ApiResponse> {
    match tokio::task::spawn_blocking(move || inspect_plugin(&request.path)).await {
        Ok(Ok(value)) => ApiResponse::ok(value),
        Ok(Err(error)) => ApiResponse::error("plugin_inspect_failed", error),
        Err(error) => ApiResponse::error("plugin_inspect_failed", error.to_string()),
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct UiRuntimeEntry {
    path: String,
    status: UiRuntimeStatus,
    error: Option<String>,
}
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
enum UiRuntimeStatus {
    Disabled,
    Loading,
    Active,
    Error,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct UiRuntimeReport {
    client_id: String,
    plugins: Vec<UiRuntimeEntry>,
}

pub(crate) async fn report_ui(
    ReadyState(state): ReadyState,
    Json(report): Json<UiRuntimeReport>,
) -> Json<ApiResponse> {
    let mut gui = state.gui.lock().expect("gui state lock");
    let Some(entries) = gui.ui_plugin_clients.get_mut(&report.client_id) else {
        return ApiResponse::error(
            "plugin_client_disconnected",
            "The reporting window has no live settings connection.",
        );
    };
    *entries = Some(report.plugins);
    ApiResponse::ok(json!({"accepted":true}))
}

/// The stream, rather than a timestamp or polling loop, owns the client projection.
pub(crate) struct UiRuntimeLease {
    pub(crate) gui: Arc<Mutex<crate::state::GuiState>>,
    pub(crate) client_id: String,
}
impl Drop for UiRuntimeLease {
    fn drop(&mut self) {
        if let Ok(mut gui) = self.gui.lock() {
            gui.ui_plugin_clients.remove(&self.client_id);
        }
    }
}

/// Saved registration plus independently observed runtime state. UI execution belongs to its window.
pub(crate) fn application(state: &AppState, plugin: &Value, enabled: bool) -> Value {
    if plugin["kind"] == "ui" {
        let gui = state.gui.lock().expect("gui state lock");
        let clients: Vec<_> = gui.ui_plugin_clients.iter().map(|(client_id, entries)| {
            match entries.as_ref().and_then(|entries| entries.iter().find(|entry| plugin["path"] == entry.path)) {
                Some(entry) => json!({"clientId":client_id,"status":entry.status,"error":entry.error}),
                None => json!({"clientId":client_id,"status":if entries.is_some() && !enabled { "disabled" } else { "pending" },"error":null}),
            }
        }).collect();
        let failed = clients.iter().find(|client| client["status"] == "error");
        let status = if failed.is_some() {
            "failed"
        } else if !clients.is_empty() && clients.iter().all(|client| client["status"] == "active") {
            "active"
        } else if !clients.is_empty() && clients.iter().all(|client| client["status"] == "disabled")
        {
            "disabled"
        } else {
            "client-pending"
        };
        return json!({"status":status,"scope":"windowModule","error":failed.map(|client| client["error"].clone()),"clients":clients});
    }
    if !enabled {
        return json!({"status":"disabled","withdrawsAt":"nextRequest"});
    }
    match plugin["kind"].as_str() {
        Some("service") => {
            let gui = state.gui.lock().expect("gui state lock");
            let Some(id) = plugin["id"].as_str() else {
                return json!({"status":"failed","error":"Missing service ID"});
            };
            let data = &gui.paths.directories.data_dir;
            let Some(path) = plugin["path"].as_str() else {
                return json!({"status":"failed","error":"Missing service path"});
            };
            let mut service = gui.service_plugins.application(id, FsPath::new(path), data);
            service["logPath"] = json!(data.join("service-plugins").join(id).join("runtime.log"));
            service
        }
        _ => json!({"status":"available","activatesAt":"nextRequest",
            "nextStep":"Discover with plugin.search and activate the returned URI in this run. Installed does not mean selected for the task."}),
    }
}

/// The display/manifest ID can repeat across kinds and Skill mounts. Keep the
/// settings owner's registration ID available for unambiguous management.
pub(crate) fn registration_id(kind: &str, source: &Value, plugin: &Value) -> String {
    let id = source["id"]
        .as_str()
        .or_else(|| plugin["id"].as_str())
        .or_else(|| source["path"].as_str())
        .expect("registered path");
    format!("{kind}:{id}")
}

fn inspected_application(state: &AppState, plugin: &Value, enabled: bool) -> Value {
    match plugin.get("error") {
        Some(error) => json!({"status":"failed","error":error}),
        None => application(state, plugin, enabled),
    }
}

pub(crate) fn inspect_registration(kind: &str, source: &Value) -> Value {
    let path = source["path"]
        .as_str()
        .expect("validated registration path");
    let inspected = if kind == "guidance" && FsPath::new(path).is_dir() {
        crate::local_agent_plugins::inspect_skill_mount(source)
    } else {
        inspect_plugin(path)
    };
    let error = match inspected {
        Ok(plugin) if plugin["kind"] != kind => format!(
            "Registered {kind} plugin contains a {} artifact",
            plugin["kind"]
        ),
        Ok(plugin) if kind == "cli" && plugin["id"] != source["id"] => {
            "Tool plugin id changed; remove it and import again".into()
        }
        Ok(plugin) if kind == "service" && plugin["id"] != source["id"] => {
            "Service plugin id changed; remove it and import again".into()
        }
        Ok(mut plugin) => {
            plugin["path"] = source["path"].clone();
            return plugin;
        }
        Err(error) => error,
    };
    let id = if kind == "ui" {
        json!(registered_ui_manifest_id(FsPath::new(path)))
    } else {
        source["id"].clone()
    };
    json!({"kind":kind,"id":id,"path":path,"error":error})
}

fn registrations(settings: &Value) -> Result<Vec<(String, Value)>, String> {
    let mut items = Vec::new();
    for (kind, key) in SOURCES {
        for source in crate::plugin_installation::source_list(settings, key)? {
            let mut metadata = inspect_registration(kind, &source);
            metadata["registrationId"] = json!(registration_id(kind, &source, &metadata));
            metadata["enabled"] = source["enabled"].clone();
            items.push(((*key).into(), metadata));
        }
    }
    Ok(items)
}

pub(crate) fn inventory_owned(state: &AppState) -> Result<Value, String> {
    let transition = state.local_agent.runtime_transition()?;
    let (settings, packages) = {
        let gui = state.gui.lock().expect("gui state lock");
        (
            crate::managed_plugins::preferences(&gui.paths.settings_path)?,
            gui.paths.directories.data_dir.join("plugins/packages"),
        )
    };
    let mut plugins = Vec::new();
    for (_, mut plugin) in registrations(&settings)? {
        plugin["application"] = inspected_application(state, &plugin, plugin["enabled"] == true);
        plugins.push(plugin);
    }
    drop(transition);
    for plugin in &mut plugins {
        crate::plugin_installation::attach_marketplace(&packages, plugin);
    }
    Ok(json!({"plugins":plugins}))
}

pub(crate) async fn inventory(ReadyState(state): ReadyState) -> Json<ApiResponse> {
    match tokio::task::spawn_blocking(move || inventory_owned(&state)).await {
        Ok(Ok(value)) => ApiResponse::ok(value),
        Ok(Err(error)) => ApiResponse::error("plugin_inventory_failed", error),
        Err(error) => ApiResponse::error("plugin_inventory_failed", error.to_string()),
    }
}

pub(crate) async fn manage(
    ReadyState(state): ReadyState,
    Json(request): Json<ManageRequest>,
) -> Json<ApiResponse> {
    match tokio::task::spawn_blocking(move || manage_owned(&state, request)).await {
        Ok(result) => result,
        Err(error) => ApiResponse::error("plugin_management_failed", error.to_string()),
    }
}

fn manage_owned(state: &AppState, request: ManageRequest) -> Json<ApiResponse> {
    let transition = match state.local_agent.runtime_transition() {
        Ok(guard) => guard,
        Err(error) => return ApiResponse::error("runtime_transition_lock_failed", error),
    };
    let settings = {
        let gui = state.gui.lock().expect("gui state lock");
        match crate::managed_plugins::preferences(&gui.paths.settings_path) {
            Ok(settings) => settings,
            Err(error) => return ApiResponse::error("plugin_inventory_failed", error),
        }
    };
    let target = match &request {
        ManageRequest::Enable { target }
        | ManageRequest::Disable { target }
        | ManageRequest::Remove { target }
        | ManageRequest::Update { target, .. } => target,
    };
    if crate::managed_plugins::requires_qualified_id(target) {
        return ApiResponse::error(
            "plugin_target_invalid",
            "Specify the exact installed path or registrationId. For native plugins use the exact native registrationId from the Host.",
        );
    }
    let entries = match registrations(&settings) {
        Ok(entries) => entries,
        Err(error) => return ApiResponse::error("plugin_inventory_failed", error),
    };
    let qualified = entries
        .iter()
        .any(|(_, plugin)| plugin["registrationId"].as_str() == Some(target));
    let matches: Vec<_> = entries
        .into_iter()
        .filter(|(_, plugin)| {
            if qualified {
                plugin["registrationId"].as_str() == Some(target)
            } else {
                plugin["path"].as_str() == Some(target) || plugin["id"].as_str() == Some(target)
            }
        })
        .collect();
    if matches.len() != 1 {
        return ApiResponse::error(
            "plugin_target_invalid",
            "Choose one registrationId, unique plugin ID or exact installed path from plugins list.",
        );
    }
    let (key, mut plugin) = matches.into_iter().next().unwrap();
    let path = plugin["path"].as_str().expect("registered path").to_owned();
    if let ManageRequest::Update {
        path: candidate, ..
    } = request
    {
        return crate::plugin_installation::install_locked(
            state,
            transition,
            crate::plugin_installation::InstallRequest {
                path: candidate,
                replace_path: Some(path),
            },
            Some((
                &key,
                plugin["registrationId"]
                    .as_str()
                    .expect("installed identity"),
            )),
            None,
        );
    }
    let mut sources = match crate::plugin_installation::source_list(&settings, &key) {
        Ok(sources) => sources,
        Err(error) => return ApiResponse::error("plugin_inventory_failed", error),
    };
    let index = sources
        .iter()
        .position(|source| {
            source["path"] == path
                && registration_id(
                    plugin["kind"].as_str().expect("installed kind"),
                    source,
                    &plugin,
                ) == plugin["registrationId"]
        })
        .expect("registered source");
    let removed = matches!(request, ManageRequest::Remove { .. });
    let enabled = matches!(request, ManageRequest::Enable { .. });
    if removed {
        sources.remove(index);
    } else {
        sources[index]["enabled"] = json!(enabled);
    }
    let mut response = crate::settings_api::apply_user_settings_patch_locked(
        state,
        transition,
        json!({"expectedPluginSources":{(key.as_str()):settings[&key]}, "patches":{(key):serde_json::to_string(&sources).expect("sources serialize")}}),
        if enabled && plugin["kind"] == "service" {
            plugin["id"].as_str()
        } else {
            None
        },
    );
    if response.0.ok {
        plugin["enabled"] = json!(enabled);
        if !removed {
            let packages = state
                .gui
                .lock()
                .expect("gui state lock")
                .paths
                .directories
                .data_dir
                .join("plugins/packages");
            crate::plugin_installation::attach_marketplace(&packages, &mut plugin);
        }
        if let Some(data) = response.0.data.as_mut() {
            data["plugin"] = plugin.clone();
            data["registration"] = if removed {
                json!({"status":"removed","dataPreserved":true})
            } else {
                json!({"status":"saved"})
            };
            if data.get("application").is_none() || plugin.get("error").is_some() {
                data["application"] = if enabled {
                    inspected_application(state, &plugin, true)
                } else {
                    application(state, &plugin, false)
                };
            }
        }
    }
    response
}

#[derive(Deserialize)]
pub(crate) struct DevelopmentQuery {
    resource: Option<String>,
}
pub(crate) async fn capabilities(
    ReadyState(_state): ReadyState,
    Query(query): Query<DevelopmentQuery>,
) -> Json<ApiResponse> {
    let mut document = json!({
        "kinds":[
            {"kind":"cli","manifest":"achbit-tool.json","lifetime":"one process per tool call","activation":"nextRequest, then plugin.activate"},
            {"kind":"service","manifest":"achbit-service.json","lifetime":"Host-owned process","activation":"enable starts; disable/update/remove stops"},
            {"kind":"ui","manifest":"achbit-ui.json","lifetime":"window-owned module and disposers","activation":"connected window applies the installed copy"},
            {"kind":"guidance","manifest":"SKILL.md","lifetime":"task guidance","activation":"nextRequest discovery; plugin.activate returns skillEntryPath for the file reader"}
        ],
        "uiSlots":achbit_host_connection::plugin_artifact::ui_plugin_slots(),
        "guides": {"plugins":include_str!("../../../docs/plugins/README.md"),"ui":include_str!("../../../docs/product/ui-plugins.md")},
        "templates": {
            "cli": {"achbit-tool.json":include_str!("../../../examples/plugins/cli-text/achbit-tool.json"),"main.py":include_str!("../../../examples/plugins/cli-text/main.py")},
            "ui": {"achbit-ui.json":include_str!("../../../examples/plugins/ui-theme/achbit-ui.json"),"index.js":include_str!("../../../examples/plugins/ui-theme/index.js")},
            "service": {"achbit-service.json":include_str!("../../../examples/plugins/local-service/achbit-service.json"),"entry.mjs":include_str!("../../../examples/plugins/local-service/entry.mjs")},
            "guidance": {"SKILL.md":"---\nname: example-guidance\ndescription: Explain when to use this guidance.\n---\n\n# Example guidance\n\nDescribe the supported workflow and link relative resources.\n"}
        }
    });
    if let Some(resource) = query.resource {
        if let Some(value) = document.pointer(&format!("/{resource}")) {
            return ApiResponse::ok(json!({"resource":resource,"content":value}));
        }
        return ApiResponse::error(
            "plugin_resource_unknown",
            "Use plugins capabilities to list development resources.",
        );
    }
    document["guides"] = json!(["plugins", "ui"]);
    document["templates"] = json!(["cli", "service", "ui", "guidance"]);
    ApiResponse::ok(document)
}
