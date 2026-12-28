use crate::prelude::*;
use crate::*;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct ModelConnection {
    pub id: String,
    pub name: String,
    pub adapter_id: String,
    pub billing_mode: String,
    pub base_url: String,
    pub credential_kind: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub credential_ref: Option<String>,
}

impl ModelConnection {
    pub(crate) fn validate(&self) -> Result<(), String> {
        for value in [&self.id, &self.name, &self.adapter_id] {
            if value.is_empty() || value.trim() != value {
                return Err("Connection ID and name cannot be empty.".into());
            }
        }
        if !matches!(self.billing_mode.as_str(), "metered" | "subscription")
            || !matches!(self.credential_kind.as_str(), "apiKey" | "oauth" | "none")
        {
            return Err("Invalid billing or authentication type for connection.".into());
        }
        let url = reqwest::Url::parse(&self.base_url).map_err(|e| e.to_string())?;
        if !matches!(url.scheme(), "http" | "https") || url.host_str().is_none() {
            return Err("Connection URL must use HTTP or HTTPS.".into());
        }
        if self
            .credential_ref
            .as_deref()
            .is_some_and(|r| local_secret_ref_key(r).is_none())
        {
            return Err("Invalid connection credential reference.".into());
        }
        let adapters = adapter_descriptors();
        let descriptor = adapters
            .as_array()
            .unwrap()
            .iter()
            .find(|a| a["id"] == self.adapter_id)
            .ok_or("Service extension is not registered.")?;
        if !descriptor["billingModes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|mode| mode == &self.billing_mode)
            || !descriptor["authMethods"]
                .as_array()
                .unwrap()
                .iter()
                .any(|method| match self.credential_kind.as_str() {
                    "oauth" => method == "browser" || method == "deviceCode",
                    kind => method == kind,
                })
        {
            return Err(
                "Authentication or billing method differs from the service extension.".into(),
            );
        }
        if self.adapter_id == "openai-codex"
            && self.base_url != descriptor["defaultBaseUrl"].as_str().unwrap()
        {
            return Err(
                "Subscription connections must use the service authorization endpoint.".into(),
            );
        }
        Ok(())
    }
}

/// Split the current profile document once, preserving every model and credential identity.
/// Connections are never inferred by grouping URLs or account names.
pub(crate) fn separate_connection_fields(
    document: &mut Value,
    secrets_path: &FsPath,
) -> Result<(), String> {
    if document.get("connections").is_some() {
        return Ok(());
    }
    let previous_secrets = credential_vault::keys(secrets_path)?;
    let profiles = document
        .get_mut("profiles")
        .and_then(Value::as_array_mut)
        .ok_or("profiles must be an array.")?;
    let mut connections = Vec::new();
    for profile in profiles {
        let p = profile
            .as_object_mut()
            .ok_or("Model settings must be an object.")?;
        let id = p
            .get("id")
            .and_then(Value::as_str)
            .ok_or("Missing model ID.")?
            .to_owned();
        let kind = p
            .get("kind")
            .and_then(Value::as_str)
            .ok_or("Missing model protocol.")?;
        let flavor = p
            .get("providerFlavor")
            .and_then(Value::as_str)
            .unwrap_or("openai");
        let adapter = if kind == "ollama" {
            "ollama"
        } else if kind == "anthropic" && flavor == "openai" {
            "custom"
        } else {
            flavor
        }
        .to_owned();
        let default_url = match (kind, flavor) {
            ("ollama", _) => "http://127.0.0.1:11434",
            ("anthropic", "deepseek") => "https://api.deepseek.com/anthropic",
            ("anthropic", _) => "https://api.anthropic.com",
            (_, "deepseek") => "https://api.deepseek.com",
            (_, "zhipu") => "https://open.bigmodel.cn/api/paas/v4",
            (_, "moonshot") => "https://api.moonshot.ai/v1",
            _ => "https://api.openai.com/v1",
        };
        let connection_id = format!("connection:{id}");
        let connection = ModelConnection {
            id: connection_id.clone(),
            name: p
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or(&id)
                .to_owned(),
            adapter_id: adapter,
            billing_mode: "metered".into(),
            base_url: p
                .get("baseUrl")
                .and_then(Value::as_str)
                .unwrap_or(default_url)
                .to_owned(),
            credential_kind: if kind == "ollama" { "none" } else { "apiKey" }.into(),
            credential_ref: p
                .get("secretRef")
                .and_then(Value::as_str)
                .map(str::to_owned)
                .or_else(|| {
                    previous_secrets
                        .contains(&id)
                        .then(|| format!("local-secret:{id}"))
                }),
        };
        p.remove("baseUrl");
        p.remove("secretRef");
        p.insert("connectionId".into(), json!(connection_id));
        connections.push(serde_json::to_value(connection).map_err(|e| e.to_string())?);
    }
    document["connections"] = json!(connections);
    Ok(())
}

pub(crate) fn document(gui: &GuiState) -> Result<Value, String> {
    stored_document(gui).cloned()
}

fn stored_document(gui: &GuiState) -> Result<&Value, String> {
    match &gui.llm_profiles {
        LlmProfileStore::Ready(value) | LlmProfileStore::InvalidDefault { value, .. } => Ok(value),
        LlmProfileStore::Unavailable(error) => Err(error.clone()),
    }
}

pub(crate) fn connections(gui: &GuiState) -> Result<Vec<ModelConnection>, String> {
    Vec::deserialize(&stored_document(gui)?["connections"]).map_err(|e| e.to_string())
}

pub(crate) fn connection(gui: &GuiState, id: &str) -> Result<ModelConnection, String> {
    connection_in(stored_document(gui)?, id)
}

fn connection_in(document: &Value, id: &str) -> Result<ModelConnection, String> {
    let entry = document["connections"]
        .as_array()
        .ok_or("connections must be an array.")?
        .iter()
        .find(|entry| entry["id"] == id)
        .ok_or_else(|| format!("Connection not found: {id}"))?;
    ModelConnection::deserialize(entry).map_err(|e| e.to_string())
}

pub(crate) fn read_secret(
    gui: &GuiState,
    connection: &ModelConnection,
) -> Result<Option<String>, String> {
    match connection.credential_ref.as_deref() {
        Some(reference) => {
            let key = local_secret_ref_key(reference).ok_or("Invalid credential reference.")?;
            credential_vault::read(&gui.paths, key)
        }
        None => Ok(None),
    }
}

/// Model writes take the GUI lock, then the configuration's model lock,
/// then (for a combined save) the ordinary user settings lock.
pub(crate) fn begin_profile_edit(
    gui: &GuiState,
    changing_credentials: bool,
) -> Result<credential_vault::ModelStoreLock, String> {
    let paths = &gui.paths;
    let lock = credential_vault::lock_model_store(paths)?;
    credential_vault::install_pending_profile(paths)?;
    // A directory blocks profile delivery. A credential edit still commits
    // its redo record when no competing file exists. Profile-only saves must
    // always verify a readable snapshot, even for an unchanged default.
    if changing_credentials && paths.llm_profiles_path.is_dir() {
        return Ok(lock);
    }
    let value = persisted_document(paths)?;
    if &value != stored_document(gui)? {
        return Err("Model configuration changed. Restart this Host before saving.".into());
    }
    Ok(lock)
}

fn persisted_document(paths: &HostPaths) -> Result<Value, String> {
    match LlmProfileStore::load_with_secrets(&paths.llm_profiles_path, &paths.llm_secrets_path) {
        LlmProfileStore::Ready(value) | LlmProfileStore::InvalidDefault { value, .. } => Ok(value),
        LlmProfileStore::Unavailable(message) => Err(message),
    }
}

pub(crate) fn verify_refresh_connection(
    _writer: &credential_vault::ModelStoreLock,
    paths: &HostPaths,
    bound: &ModelConnection,
) -> Result<(), String> {
    credential_vault::install_pending_profile(paths)?;
    let current = connection_in(&persisted_document(paths)?, &bound.id)?;
    if current.credential_ref != bound.credential_ref
        || current.adapter_id != bound.adapter_id
        || current.credential_kind != bound.credential_kind
        || current.billing_mode != bound.billing_mode
        || current.base_url != bound.base_url
    {
        return Err("Connection credentials changed. Start a new turn.".into());
    }
    Ok(())
}

pub(crate) fn store(
    gui: &mut GuiState,
    next: Value,
    changes: Option<credential_vault::Changes>,
) -> Result<(), String> {
    let changes = changes.unwrap_or_default();
    let writer = begin_profile_edit(gui, !changes.is_empty())?;
    store_locked(&writer, gui, next, changes, None).map_err(String::from)
}

pub(crate) fn store_locked(
    _writer: &credential_vault::ModelStoreLock,
    gui: &mut GuiState,
    next: Value,
    mut changes: credential_vault::Changes,
    destination: Option<credential_vault::Storage>,
) -> Result<(), credential_vault::UpdateError> {
    validate_llm_profile_store(&next)?;
    validate_window_edits(stored_document(gui)?, &next)?;
    // A different Host can give web search a reference after this GUI was
    // opened. Keep the settings snapshot pinned until the vault commits.
    let _settings = if changes.values().any(Option::is_none) {
        let path = &gui.paths.settings_path;
        let (guard, settings) = crate::managed_plugins::guard_preferences(path)?;
        let shared = search_secret(&settings);
        changes.retain(|key, value| value.is_some() || Some(key.as_str()) != shared);
        Some(guard)
    } else {
        None
    };
    let replaced: Vec<_> = changes
        .iter()
        .map(|(key, value)| (key.clone(), value.is_none()))
        .collect();
    let result = credential_vault::update(&gui.paths, &next, changes, destination);
    if matches!(result, Err(credential_vault::UpdateError::BeforeCommit(_))) {
        return result;
    }
    for (key, removed) in replaced {
        gui.rejected_subscriptions.remove(&key);
        if removed {
            gui.subscription_logins.remove(&key);
        }
    }
    gui.llm_profiles = LlmProfileStore::Ready(next);
    result
}

const DEEPSEEK_MODELS: [(&str, &str, &str); 2] = [
    ("DeepSeek Flash", "deepseek-flash", "max"),
    ("DeepSeek V4 Pro", "deepseek-v4-pro", "high"),
];
const DEEPSEEK_CONTEXT: u64 = 1_000_000;

struct ModelCatalog {
    adapters: Value,
    windows: HashMap<String, HashMap<String, u64>>,
}

static CATALOG: std::sync::LazyLock<ModelCatalog> = std::sync::LazyLock::new(build_catalog);

pub(crate) fn adapter_descriptors() -> &'static Value {
    &CATALOG.adapters
}

/// Proxies can reuse a model ID with a different limit. Resolve the endpoint
/// once here for both runtime bindings and the settings shown for a connection.
pub(crate) fn direct_context_windows(
    adapter: &str,
    base_url: &str,
) -> Option<&'static HashMap<String, u64>> {
    let url = base_url.trim_end_matches('/');
    let descriptor = adapter_descriptors()
        .as_array()?
        .iter()
        .find(|entry| entry["id"] == adapter)?;
    let deepseek_alias = adapter == "deepseek"
        && matches!(
            url,
            "https://api.deepseek.com/v1" | "https://api.deepseek.com/anthropic"
        );
    if descriptor["defaultBaseUrl"] != url && !deepseek_alias {
        return None;
    }
    CATALOG.windows.get(adapter)
}

pub(crate) fn checked_direct_window(
    adapter: &str,
    url: &str,
    model: &str,
    configured: u64,
    max_output: u64,
) -> Result<Option<u64>, String> {
    let direct =
        direct_context_windows(adapter, url).and_then(|windows| windows.get(model).copied());
    if max_output >= configured.min(direct.unwrap_or(configured)) {
        return Err(
            "LLM profile maxOutputTokens must be less than the effective contextWindowTokens."
                .into(),
        );
    }
    Ok(direct)
}

// Both documents have passed structural validation. Unrelated edits must remain
// possible when a saved profile predates a stricter direct route limit.
fn validate_window_edits(current: &Value, next: &Value) -> Result<(), String> {
    fn by_id(items: &Value) -> HashMap<&str, &Value> {
        items
            .as_array()
            .unwrap()
            .iter()
            .map(|item| (item["id"].as_str().unwrap(), item))
            .collect()
    }
    let previous = by_id(&current["profiles"]);
    let old_routes = by_id(&current["connections"]);
    let routes = by_id(&next["connections"]);
    for profile in next["profiles"].as_array().unwrap() {
        let id = profile["id"].as_str().unwrap();
        let route_id = profile["connectionId"].as_str().unwrap();
        let route = routes[route_id];
        let same_profile = previous.get(id).is_some_and(|old| {
            [
                "connectionId",
                "model",
                "contextWindowTokens",
                "maxOutputTokens",
            ]
            .iter()
            .all(|&key| old[key] == profile[key])
        });
        if same_profile
            && old_routes.get(route_id).is_some_and(|old| {
                old["adapterId"] == route["adapterId"] && old["baseUrl"] == route["baseUrl"]
            })
        {
            continue;
        }
        if let (Some(window), Some(output)) = (
            profile["contextWindowTokens"].as_u64(),
            profile["maxOutputTokens"].as_u64(),
        ) {
            checked_direct_window(
                route["adapterId"].as_str().unwrap(),
                route["baseUrl"].as_str().unwrap(),
                profile["model"].as_str().unwrap(),
                window,
                output,
            )
            .map_err(|reason| format!("{id}: {reason}"))?;
        }
    }
    Ok(())
}

fn build_catalog() -> ModelCatalog {
    let model = |name: &str, id: &str, kind: &str, flavor: &str, context: u64, output: u64| {
        json!({
            "name": name, "model": id, "kind": kind, "providerFlavor": flavor,
            "contextWindowTokens": context, "maxOutputTokens": output,
            "enabled": true,
            "imageInput": matches!(id, "gpt-6-astra" | "deepseek-flash")
        })
    };
    let astra = ("GPT-6.3 Astra", "gpt-6.3-astra");
    let openai_catalog = [
        astra,
        ("GPT-6.2 Astra", "gpt-6.2-astra"),
        ("GPT-6.2 Sol", "gpt-6.2-sol"),
        ("GPT-6.1 Terra", "gpt-6.1-terra"),
        ("GPT-6 Luna", "gpt-6-luna"),
        ("GPT-6 Astra", "gpt-6-astra"),
        ("GPT-6.1 Sol", "gpt-6.1-sol"),
    ];
    let openai_preset = |name, id, effort, codex| {
        // Codex exposes a configurable maximum distinct from the public API window.
        let window = if codex { 872_000 } else { 1_050_000 };
        let mut preset = model(name, id, "responses", "openai", window, 128_000);
        preset["imageInput"] = json!(true);
        preset["thinking"] = json!("enabled");
        preset["reasoningEffort"] = json!(effort);
        preset
    };
    let openai_models = |codex: bool| {
        openai_catalog
            .iter()
            .map(|&(name, id)| {
                let effort = if codex && matches!(id, "gpt-6.2-astra" | "gpt-6.2-sol") {
                    "low"
                } else {
                    "medium"
                };
                let mut preset = openai_preset(name, id, effort, codex);
                preset["hostedWebSearch"] = json!("web_search");
                preset
            })
            .collect::<Vec<_>>()
    };
    let custom_astra = openai_preset(astra.0, astra.1, "medium", false);
    let deepseek_models = DEEPSEEK_MODELS.map(|(name, id, effort)| {
        let mut preset = model(name, id, "responses", "deepseek", DEEPSEEK_CONTEXT, 384_000);
        preset["thinking"] = json!("enabled");
        preset["reasoningEffort"] = json!(effort);
        preset
    });
    let glm_models = |coding: bool| {
        [
            ("GLM 5.4", "glm-5.4"),
            ("GLM 5.3", "glm-5.3"),
            ("GLM 5.3 Flash", "glm-5.3-flash"),
            ("GLM 5.3 FlashX", "glm-5.3-flashx"),
        ]
        .into_iter()
        .filter(|(_, id)| !coding || *id != "glm-5.3-flashx")
        .map(|(name, id)| {
            let mut preset = model(name, id, "openaiCompatible", "zhipu", 1_000_000, 131_072);
            preset["imageInput"] = json!(id != "glm-5.3");
            preset["thinking"] = json!("enabled");
            preset["reasoningEffort"] = json!("max");
            preset
        })
        .collect::<Vec<_>>()
    };
    let kimi_api_models = [
        ("Kimi K3.1 Pro", "kimi-k3.1-pro"),
        ("Kimi K3.1 Pro Highspeed", "kimi-k3.1-pro-highspeed"),
        ("Kimi K3", "kimi-k3"),
    ]
    .map(|(name, id)| {
        let mut preset = model(name, id, "openaiCompatible", "moonshot", 1_048_576, 32_768);
        preset["imageInput"] = json!(true);
        preset["thinking"] = json!("enabled");
        preset["reasoningEffort"] = json!("max");
        preset
    });
    let kimi_models: Vec<Value> = [
        ("Kimi K3.1 Pro", "k3.1-pro", 1_048_576, Some("high")),
        (
            "Kimi K3.1 Pro Highspeed",
            "k3.1-pro-highspeed",
            1_048_576,
            Some("high"),
        ),
        ("Kimi K3", "k3", 1_048_576, Some("high")),
        ("Kimi K3 · 256K", "k3-256k", 262_144, Some("high")),
        (
            "Kimi K2.8 Preview",
            "kimi-for-coding",
            1_048_576,
            Some("max"),
        ),
        (
            "Kimi K2.7 Code Highspeed",
            "kimi-for-coding-highspeed",
            262_144,
            None,
        ),
    ]
    .into_iter()
    .map(|(name, id, context, effort)| {
        // 32K is an editable output budget, not a published server maximum.
        let mut preset = model(name, id, "responses", "moonshot", context, 32_768);
        preset["imageInput"] = json!(true);
        preset["thinking"] = json!("enabled");
        if let Some(effort) = effort {
            preset["reasoningEffort"] = json!(effort);
        }
        preset
    })
    .collect();
    let minimax_models: Vec<Value> = ["MiniMax-M4", "MiniMax-M3.1-Flash", "MiniMax-M3"]
        .into_iter()
        .map(|id| {
            let mut preset = model(id, id, "anthropic", "openai", 1_000_000, 32_768);
            preset["imageInput"] = json!(true);
            preset["thinking"] = json!("enabled");
            if id != "MiniMax-M3" {
                preset["reasoningEffort"] = json!("max");
            }
            preset
        })
        .collect();
    let mut adapters = json!([
        {"id":"openai","name":"OpenAI","billingModes":["metered"],"authMethods":["apiKey"],"protocols":["responses","openaiCompatible"],"defaultBaseUrl":"https://api.openai.com/v1","models":openai_models(false),"pricing":true,"quota":false,"source":"builtin"},
        {"id":"openai-codex","name":"OpenAI · Codex","billingModes":["subscription"],"authMethods":["browser","deviceCode"],"protocols":["responses"],"defaultBaseUrl":"https://chatgpt.com/backend-api/codex","models":openai_models(true),"pricing":false,"quota":true,"source":"builtin"},
        {"id":"deepseek","name":"DeepSeek","billingModes":["metered"],"authMethods":["apiKey"],"protocols":["responses","openaiCompatible","anthropic"],"defaultBaseUrl":"https://api.deepseek.com","models":deepseek_models,"pricing":true,"quota":false,"source":"builtin"},
        {"id":"zhipu","name":"GLM API","billingModes":["metered"],"authMethods":["apiKey"],"protocols":["openaiCompatible"],"defaultBaseUrl":"https://open.bigmodel.cn/api/paas/v4","models":glm_models(false),"pricing":false,"quota":false,"source":"builtin"},
        {"id":"moonshot","name":"Kimi · Global","billingModes":["metered"],"authMethods":["apiKey"],"protocols":["openaiCompatible"],"defaultBaseUrl":"https://api.moonshot.ai/v1","models":kimi_api_models,"pricing":false,"quota":false,"source":"builtin"},
        {"id":"moonshot-cn","name":"Kimi · CN","billingModes":["metered"],"authMethods":["apiKey"],"protocols":["openaiCompatible"],"defaultBaseUrl":"https://api.moonshot.cn/v1","models":kimi_api_models,"pricing":false,"quota":false,"source":"builtin"},
        {"id":"custom","name":"Custom API","billingModes":["metered"],"authMethods":["apiKey"],"protocols":["responses","openaiCompatible","anthropic"],"defaultBaseUrl":"https://api.openai.com/v1","models":[custom_astra],"pricing":false,"quota":false,"source":"builtin"},
        {"id":"ollama","name":"Ollama","billingModes":["metered"],"authMethods":["none"],"protocols":["ollama"],"defaultBaseUrl":"http://127.0.0.1:11434","models":[],"pricing":false,"quota":false,"source":"builtin"}
    ]);
    // Separate entries keep plan-specific keys and endpoints distinct from metered APIs.
    // Template budgets are editable starting values, not a claim about account limits.
    for (id, name, billing, url, protocol, flavor, model_id) in [
        (
            "anthropic",
            "Anthropic · Claude",
            "metered",
            "https://api.anthropic.com",
            "anthropic",
            "openai",
            "",
        ),
        (
            "gemini",
            "Google · Gemini",
            "metered",
            "https://generativelanguage.googleapis.com/v1beta/openai",
            "openaiCompatible",
            "openai",
            "gemini-3.8-flash",
        ),
        (
            "zai",
            "Z.ai API",
            "metered",
            "https://api.z.ai/api/paas/v4",
            "openaiCompatible",
            "zhipu",
            "glm-5.3",
        ),
        (
            "glm-coding",
            "GLM Coding Plan · CN",
            "subscription",
            "https://open.bigmodel.cn/api/coding/paas/v4",
            "openaiCompatible",
            "zhipu",
            "glm-5.3",
        ),
        (
            "zai-coding",
            "Z.ai Coding Plan · Global",
            "subscription",
            "https://api.z.ai/api/coding/paas/v4",
            "openaiCompatible",
            "zhipu",
            "glm-5.3",
        ),
        (
            "kimi-coding",
            "Kimi Code · CN",
            "subscription",
            "https://api.kimi.com/coding/v1",
            "openaiCompatible",
            "moonshot",
            "kimi-for-coding",
        ),
        (
            "kimi-coding-global",
            "Kimi Code · Global",
            "subscription",
            "https://api.kimi.ai/coding/v1",
            "openaiCompatible",
            "moonshot",
            "kimi-for-coding",
        ),
        (
            "minimax",
            "MiniMax API · Global",
            "metered",
            "https://api.minimax.io/anthropic",
            "anthropic",
            "openai",
            "MiniMax-M3.1-Flash",
        ),
        (
            "minimax-cn",
            "MiniMax API · CN",
            "metered",
            "https://api.minimax.cn/anthropic",
            "anthropic",
            "openai",
            "MiniMax-M3.1-Flash",
        ),
        (
            "minimax-coding",
            "MiniMax Coding Plan · Global",
            "subscription",
            "https://api.minimax.io/anthropic",
            "anthropic",
            "openai",
            "MiniMax-M3.1-Flash",
        ),
        (
            "minimax-coding-cn",
            "MiniMax Token Plan · CN",
            "subscription",
            "https://api.minimax.cn/anthropic",
            "anthropic",
            "openai",
            "MiniMax-M3.1-Flash",
        ),
        (
            "dashscope",
            "Alibaba Cloud · DashScope",
            "metered",
            "https://dashscope.aliyuncs.com/compatible-mode/v1",
            "openaiCompatible",
            "openai",
            "qwen3.7-plus",
        ),
        (
            "dashscope-coding",
            "Alibaba Cloud · Coding Plan",
            "subscription",
            "https://coding.dashscope.aliyuncs.com/v1",
            "openaiCompatible",
            "openai",
            "qwen3.7-plus",
        ),
        (
            "dashscope-token",
            "Alibaba Cloud · Token Plan",
            "subscription",
            "https://token-plan.cn-beijing.maas.aliyuncs.com/compatible-mode/v1",
            "openaiCompatible",
            "openai",
            "",
        ),
        (
            "volcengine",
            "Volcengine · Ark API",
            "metered",
            "https://ark.cn-beijing.volces.com/api/v3",
            "openaiCompatible",
            "openai",
            "",
        ),
        (
            "volcengine-coding",
            "Volcengine · Coding Plan",
            "subscription",
            "https://ark.cn-beijing.volces.com/api/coding/v3",
            "openaiCompatible",
            "openai",
            "",
        ),
        (
            "openrouter",
            "OpenRouter",
            "metered",
            "https://openrouter.ai/api/v1",
            "openaiCompatible",
            "openai",
            "",
        ),
        (
            "xai",
            "xAI · Grok",
            "metered",
            "https://api.x.ai/v1",
            "openaiCompatible",
            "openai",
            "",
        ),
        (
            "mistral",
            "Mistral AI",
            "metered",
            "https://api.mistral.ai/v1",
            "openaiCompatible",
            "openai",
            "",
        ),
        (
            "groq",
            "Groq",
            "metered",
            "https://api.groq.com/openai/v1",
            "openaiCompatible",
            "openai",
            "",
        ),
        (
            "siliconflow",
            "SiliconFlow",
            "metered",
            "https://api.siliconflow.cn/v1",
            "openaiCompatible",
            "openai",
            "",
        ),
    ] {
        let models = match id {
            "anthropic" => [
                ("Claude Opus 5.5", "claude-opus-5-5", "medium"),
                ("Claude Fable 5.2", "claude-fable-5-2", "high"),
                ("Claude Sonnet 5.5", "claude-sonnet-5-5", "high"),
                ("Claude Haiku 5.5", "claude-haiku-5-5", "medium"),
            ]
            .into_iter()
            .map(|(name, id, effort)| {
                let mut preset = model(name, id, protocol, flavor, 1_000_000, 128_000);
                preset["imageInput"] = json!(true);
                preset["thinking"] = json!("enabled");
                preset["reasoningEffort"] = json!(effort);
                preset
            })
            .collect(),
            "gemini" => [
                ("Gemini 4 Neon", "gemini-4-neon", "high"),
                ("Gemini 4 Carbon", "gemini-4-carbon", "medium"),
                ("Gemini 4 Argon", "gemini-4-argon", "medium"),
                ("Gemini 4 Hydrogen", "gemini-4-hydrogen", "high"),
            ]
            .into_iter()
            .map(|(name, id, effort)| {
                let mut preset = model(name, id, protocol, flavor, 1_048_576, 65_536);
                preset["reasoningEffort"] = json!(effort);
                preset["imageInput"] = json!(true);
                preset["thinking"] = json!("enabled");
                preset
            })
            .chain([model(
                // 3.8 publishes an input limit. Keep the output inside it conservatively.
                model_id, model_id, protocol, flavor, 1_048_576, 16_000,
            )])
            .collect(),
            "zai" => glm_models(false),
            "glm-coding" | "zai-coding" => glm_models(true),
            "kimi-coding" | "kimi-coding-global" => kimi_models.clone(),
            "minimax" | "minimax-cn" | "minimax-coding" | "minimax-coding-cn" => {
                minimax_models.clone()
            }
            "dashscope" => {
                // 131,072 is supported with thinking both enabled and disabled.
                let mut qwen = model(
                    "Qwen4-Max",
                    "qwen4-max",
                    protocol,
                    flavor,
                    1_000_000,
                    131_072,
                );
                qwen["imageInput"] = json!(true);
                qwen["thinking"] = json!("enabled");
                qwen["reasoningEffort"] = json!("high");
                let mut flash = model(
                    "Qwen3.8-Flash",
                    "qwen3.8-flash",
                    protocol,
                    flavor,
                    1_000_000,
                    16_000,
                );
                flash["imageInput"] = json!(true);
                flash["thinking"] = json!("enabled");
                vec![
                    qwen,
                    flash,
                    model(model_id, model_id, protocol, flavor, 1_000_000, 16_000),
                ]
            }
            _ if model_id.is_empty() => Vec::new(),
            _ => vec![model(
                model_id, model_id, protocol, flavor, 1_000_000, 16_000,
            )],
        };
        let protocols = if matches!(id, "kimi-coding" | "kimi-coding-global") {
            vec!["responses", "openaiCompatible", "anthropic"]
        } else {
            vec![protocol]
        };
        adapters.as_array_mut().unwrap().push(json!({
            "id":id, "name":name, "billingModes":[billing], "authMethods":["apiKey"],
            "protocols":protocols, "defaultBaseUrl":url, "models":models,
            "pricing":false, "quota":false, "source":"builtin"
        }));
    }
    // Keep route metadata out of the presets copied into saved profiles.
    let mut windows = HashMap::new();
    for adapter in adapters.as_array_mut().unwrap() {
        let id = adapter["id"].as_str().unwrap().to_owned();
        let mut capacities = HashMap::new();
        for preset in adapter["models"].as_array_mut().unwrap() {
            let capacity = preset["contextWindowTokens"].as_u64().unwrap();
            capacities.insert(preset["model"].as_str().unwrap().to_owned(), capacity);
            preset["contextWindowTokens"] = json!(capacity.min(512_000));
        }
        if id != "custom" && !capacities.is_empty() {
            windows.insert(id, capacities);
        }
    }
    ModelCatalog { adapters, windows }
}

pub(crate) fn summary(gui: &GuiState) -> Result<Value, String> {
    let revisions = credential_vault::active_revisions(&gui.paths)?;
    let values = connections(gui)?
        .iter()
        .map(|connection| {
            let mut value = serde_json::to_value(connection).map_err(|e| e.to_string())?;
            if let Some(windows) =
                direct_context_windows(&connection.adapter_id, &connection.base_url)
            {
                value["contextWindows"] = json!(windows);
            }
            let key = connection
                .credential_ref
                .as_deref()
                .and_then(local_secret_ref_key);
            let revision = key.and_then(|key| revisions.get(key));
            let configured = revision.is_some();
            let rejected = key
                .and_then(|key| gui.rejected_subscriptions.get(key))
                .is_some_and(|(id, _)| Some(id) == revision);
            if let Some(binding) =
                model_auth::binding_for_revision(gui, connection, revision.map(String::as_str))
            {
                value["subscriptionBinding"] = json!(binding);
            }
            value["authStatus"] = json!(match connection.credential_kind.as_str() {
                "none" => "ready",
                "oauth" if !configured || rejected => "needsLogin",
                _ if configured => "ready",
                "apiKey"
                    if connection.credential_ref.is_none()
                        && std::env::var("ACHBIT_LLM_API_KEY")
                            .is_ok_and(|key| !key.trim().is_empty()) =>
                    "ready",
                _ => "unconfigured",
            });
            Ok(value)
        })
        .collect::<Result<Vec<_>, String>>()?;
    Ok(json!({"connections": values, "adapters": adapter_descriptors()}))
}

pub(crate) async fn get(ReadyState(state): ReadyState) -> Json<ApiResponse> {
    match summary(&state.gui.lock().expect("gui state")) {
        Ok(value) => ApiResponse::ok(value),
        Err(error) => ApiResponse::error("connections_read_failed", error),
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Edit {
    connection: Option<ModelConnection>,
    // Omitted for an explicit CLI upsert. A new form expects the ID to be unused.
    #[serde(default, deserialize_with = "present_value")]
    expected_connection: Option<Value>,
    #[serde(default, deserialize_with = "present_value")]
    api_key: Option<Value>,
    profile: Option<Value>,
    remove_connection_id: Option<String>,
    order: Option<Vec<String>>,
}

fn present_value<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<Value>, D::Error> {
    Value::deserialize(deserializer).map(Some)
}

pub(crate) async fn patch(
    ReadyState(state): ReadyState,
    Json(edit): Json<Edit>,
) -> Json<ApiResponse> {
    let (response, task) = {
        let _transition = match state.local_agent.runtime_transition() {
            Ok(value) => value,
            Err(error) => return ApiResponse::error("runtime_transition_lock_failed", error),
        };
        publish_edit(&state.gui, &state.model_auth, edit)
    };
    if let Some(task) = task {
        let _ = task.await;
    }
    response
}

pub(crate) fn publish_edit(
    gui: &Mutex<GuiState>,
    auth: &model_auth::AuthService,
    edit: Edit,
) -> (Json<ApiResponse>, Option<tokio::task::JoinHandle<()>>) {
    let mut gui = gui.lock().expect("gui state");
    let removing = edit
        .remove_connection_id
        .as_ref()
        .filter(|id| connection(&gui, id).is_ok())
        .cloned();
    let result = apply_edit(&mut gui, edit);
    // Removal can commit before profile installation or the response fails.
    // Detach only the old connection's login, before another edit can reuse its ID.
    let removed = removing.filter(|id| result.is_ok() || connection(&gui, id).is_err());
    let response = match result {
        Ok(()) => match summary(&gui) {
            Ok(value) => ApiResponse::ok(value),
            Err(error) => ApiResponse::error("connection_save_failed", error),
        },
        Err(error) => error,
    };
    // The login callback locks auth flows before GUI state.
    drop(gui);
    let task = removed.and_then(|id| auth.detach_connection(&id));
    (response, task)
}

fn search_secret(settings: &Value) -> Option<&str> {
    let search = settings["agent.web.search.authSecretRef"].as_str()?;
    Some(search.strip_prefix("local-secret:").unwrap_or(search))
}

pub(crate) fn shared_secret(
    gui: &GuiState,
    connections: &[ModelConnection],
    owner: &str,
    key: &str,
) -> bool {
    search_secret(&gui.user_settings) == Some(key)
        || connections.iter().any(|connection| {
            connection.id != owner
                && connection
                    .credential_ref
                    .as_deref()
                    .and_then(local_secret_ref_key)
                    == Some(key)
        })
}

fn apply_edit(gui: &mut GuiState, edit: Edit) -> Result<(), Json<ApiResponse>> {
    let failed = |e| ApiResponse::error("connection_save_failed", e);
    let list = connections(gui).map_err(failed)?;
    if let Some(expected) = &edit.expected_connection {
        let id = edit
            .connection
            .as_ref()
            .map(|c| &c.id)
            .or(edit.remove_connection_id.as_ref())
            .ok_or_else(|| failed("Expected connection requires a save or removal.".into()))?;
        let current = list.iter().find(|c| &c.id == id);
        if json!(current) != *expected {
            return Err(ApiResponse::error(
                "connection_changed",
                "The connection changed. Reload before saving.",
            ));
        }
    }
    write_edit(gui, edit, list).map_err(failed)
}

fn write_edit(
    gui: &mut GuiState,
    edit: Edit,
    mut list: Vec<ModelConnection>,
) -> Result<(), String> {
    if [
        edit.connection.is_some(),
        edit.remove_connection_id.is_some(),
        edit.order.is_some(),
    ]
    .iter()
    .filter(|b| **b)
    .count()
        != 1
    {
        return Err("Only one connection operation is allowed at a time.".into());
    }
    let mut next = document(gui)?;
    let mut changes = credential_vault::Changes::new();
    if let Some(mut item) = edit.connection {
        item.validate()?;
        if let Some(previous) = list.iter().find(|c| c.id == item.id) {
            if previous.adapter_id != item.adapter_id
                || previous.credential_kind != item.credential_kind
            {
                return Err("Create a separate connection for a different service or authentication method.".into());
            }
            item.credential_ref = previous.credential_ref.clone();
        } else {
            item.credential_ref = None;
        }
        if let Some(key) = edit.api_key {
            if item.credential_kind != "apiKey" {
                return Err("This connection does not use an API key.".into());
            }
            let old_key = item
                .credential_ref
                .as_deref()
                .and_then(local_secret_ref_key)
                .map(str::to_owned);
            if let Some(old) = old_key.as_deref() {
                if !shared_secret(gui, &list, &item.id, old) {
                    changes.insert(old.to_owned(), None);
                }
            }
            if key.is_null() {
                item.credential_ref = None;
            } else {
                let key = key
                    .as_str()
                    .filter(|key| !key.trim().is_empty())
                    .ok_or("API key cannot be empty.")?;
                // The opaque reference also pins edit snapshots and background task authorizations.
                let key_id = new_runtime_ref("key")?;
                changes.insert(key_id.clone(), Some(key.to_owned()));
                item.credential_ref = Some(format!("local-secret:{key_id}"));
            }
        }
        if let Some(profile) = edit.profile {
            validate_llm_profile(&profile)?;
            if profile["connectionId"] != item.id {
                return Err("Model connection reference mismatch.".into());
            }
            let profiles = next["profiles"].as_array_mut().unwrap();
            if profiles.iter().any(|p| p["id"] == profile["id"]) {
                return Err("Model ID already exists.".into());
            }
            profiles.push(profile);
        }
        if let Some(current) = list.iter_mut().find(|c| c.id == item.id) {
            *current = item;
        } else {
            list.push(item);
        }
    } else if let Some(id) = edit.remove_connection_id {
        if next["profiles"]
            .as_array()
            .unwrap()
            .iter()
            .any(|p| p["connectionId"] == id)
        {
            return Err("Remove models from this connection first.".into());
        }
        let item = list
            .iter()
            .find(|c| c.id == id)
            .ok_or("Connection not found.")?;
        if let Some(key) = item
            .credential_ref
            .as_deref()
            .and_then(local_secret_ref_key)
        {
            if !shared_secret(gui, &list, &id, key) {
                changes.insert(key.to_owned(), None);
            }
        }
        list.retain(|c| c.id != id);
    } else if let Some(order) = edit.order {
        let mut remaining: HashMap<_, _> = list.into_iter().map(|c| (c.id.clone(), c)).collect();
        list = order
            .iter()
            .map(|id| {
                remaining
                    .remove(id)
                    .ok_or_else(|| "Missing or duplicate IDs in connection order.".into())
            })
            .collect::<Result<_, String>>()?;
        if !remaining.is_empty() {
            return Err("Connection order must include every connection.".into());
        }
    }
    next["connections"] = serde_json::to_value(list).map_err(|e| e.to_string())?;
    store(gui, next, Some(changes))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn single_connection_lookup_uses_validated_entries_even_without_a_default() {
        let root = tempfile::tempdir().unwrap();
        let mut gui = GuiState::open_at(root.path()).unwrap();
        let mut doc = crate::llm_profiles::fixture_profiles();
        let mut other = doc["connections"][0].clone();
        other["id"] = json!("connection:second");
        doc["connections"]
            .as_array_mut()
            .unwrap()
            .push(other.clone());
        doc["defaultProfileId"] = json!("missing");
        gui.llm_profiles = LlmProfileStore::InvalidDefault {
            value: doc,
            message: "missing default".into(),
        };
        assert_eq!(
            serde_json::to_value(connection(&gui, "connection:second").unwrap()).unwrap(),
            other
        );
        assert_eq!(connections(&gui).unwrap().len(), 2);
        assert_eq!(
            connection(&gui, "unknown").unwrap_err(),
            "Connection not found: unknown"
        );
        gui.llm_profiles = LlmProfileStore::Unavailable("unreadable document".into());
        assert_eq!(
            connection(&gui, "unknown").unwrap_err(),
            "unreadable document"
        );
    }

    #[test]
    fn editing_one_connection_keeps_the_shared_model_and_search_tool_credential() {
        let root = tempfile::tempdir().unwrap();
        let mut gui = GuiState::open_at(root.path()).unwrap();
        let mut document = crate::llm_profiles::fixture_profiles();
        let connections = document["connections"].as_array_mut().unwrap();
        let original = "connection:fixture";
        connections[0]["credentialRef"] = json!(format!("local-secret:{original}"));
        let mut other = connections[0].clone();
        other["id"] = json!("connection:other");
        connections.push(other);
        store(
            &mut gui,
            document,
            Some([(original.into(), Some("shared-fixture".into()))].into()),
        )
        .unwrap();
        gui.user_settings["agent.web.search.authSecretRef"] =
            json!(format!("local-secret:{original}"));
        let apply = |gui: &mut GuiState, key: Value| {
            let connection = connection(gui, original).unwrap();
            apply_edit(
                gui,
                serde_json::from_value(json!({"connection":connection, "apiKey":key})).unwrap(),
            )
            .unwrap();
        };
        apply(&mut gui, json!("new-fixture"));
        assert_eq!(
            read_secret(&gui, &connection(&gui, original).unwrap())
                .unwrap()
                .as_deref(),
            Some("new-fixture")
        );
        apply(&mut gui, Value::Null);
        assert_eq!(
            read_secret(&gui, &connection(&gui, original).unwrap()).unwrap(),
            None
        );
        let other = connection(&gui, "connection:other").unwrap();
        assert_eq!(
            read_secret(&gui, &other).unwrap().as_deref(),
            Some("shared-fixture")
        );
        apply_edit(
            &mut gui,
            serde_json::from_value(json!({"removeConnectionId":other.id})).unwrap(),
        )
        .unwrap();
        let (_, tools) = crate::runtime_tool_configuration(&gui).unwrap();
        assert_eq!(tools.values.len(), 1);
        assert_eq!(
            tools.values.get(original).map(String::as_str),
            Some("shared-fixture")
        );
    }

    #[test]
    fn effective_window_checks_edits_and_probe_without_locking_out_old_profiles() {
        let root = tempfile::tempdir().unwrap();
        let mut gui = GuiState::open_at(root.path()).unwrap();
        let mut next = crate::llm_profiles::fixture_profiles();
        let connection = &mut next["connections"][0];
        connection["adapterId"] = json!("openai-codex");
        connection["baseUrl"] = json!("https://chatgpt.com/backend-api/codex");
        connection["credentialKind"] = json!("oauth");
        connection["billingMode"] = json!("subscription");
        let profile = &mut next["profiles"][0];
        profile["model"] = json!("gpt-6.3-astra");
        profile["contextWindowTokens"] = json!(1_000_000);
        profile["maxOutputTokens"] = json!(871_999);
        next["connections"][0]["credentialRef"] = json!("local-secret:fixture");
        let credential = json!({"accessToken":"fixture", "refreshToken":"fixture",
            "expiresAt":0, "accountId":"fixture", "label":"Test"});
        store(
            &mut gui,
            next.clone(),
            Some([("fixture".into(), Some(credential.to_string()))].into()),
        )
        .unwrap();
        let saved = fs::read(&gui.paths.llm_profiles_path).unwrap();
        assert_eq!(
            document(&gui).unwrap()["profiles"][0]["contextWindowTokens"],
            1_000_000
        );

        next["profiles"][0]["maxOutputTokens"] = json!(872_000);
        let invalid =
            |reason: String| assert!(reason.contains("effective contextWindowTokens"), "{reason}");
        invalid(store(&mut gui, next.clone(), None).unwrap_err());
        assert_eq!(fs::read(&gui.paths.llm_profiles_path).unwrap(), saved);
        // Older edits still load. Unrelated fields can be saved without rewriting the budget.
        validate_llm_profile_store(&next).unwrap();
        atomic_write_json(&gui.paths.llm_profiles_path, &next).unwrap();
        drop(gui);
        let mut gui = GuiState::open_at(root.path()).unwrap();
        assert_eq!(document(&gui).unwrap(), next);
        next["profiles"][0]["name"] = json!("Renamed");
        store(&mut gui, next.clone(), None).unwrap();
        use crate::local_agent_provider_runtime::ProviderRuntimeRegistry;
        invalid(
            ProviderRuntimeRegistry::prepare(&gui, None, None)
                .err()
                .expect("probe must reject the old budget"),
        );
        // A previously created member uses its own frozen parameters.
        let member = json!({"profileId":"model:fixture", "model":"gpt-6.3-astra", "parameters":{
            "adapterId":"openai-codex", "kind":"responses", "providerFlavor":"openai",
            "contextWindowTokens":512_000, "maxOutputTokens":128_000, "imageInput":false}});
        let binding =
            ProviderRuntimeRegistry::prepare_agent(&gui, None, None, Some(&member)).unwrap();
        assert_eq!(binding.snapshot().context_target_tokens, Some(512_000));
        assert_eq!(binding.snapshot().max_output_tokens, 128_000);
        next["profiles"][0]["model"] = json!("custom-model");
        store(&mut gui, next.clone(), None).unwrap();
        next["profiles"][0]["model"] = json!("gpt-6.3-astra");
        invalid(store(&mut gui, next.clone(), None).unwrap_err());
        next["profiles"][0]["maxOutputTokens"] = json!(128_000);
        store(&mut gui, next, None).unwrap();
    }

    #[test]
    fn effective_window_rechecks_profiles_when_a_proxy_becomes_a_direct_route() {
        let root = tempfile::tempdir().unwrap();
        let mut gui = GuiState::open_at(root.path()).unwrap();
        let mut next = crate::llm_profiles::fixture_profiles();
        next["connections"][0]["adapterId"] = json!("deepseek");
        next["profiles"][0]["model"] = json!("deepseek-flash");
        next["profiles"][0]["contextWindowTokens"] = json!(1_100_000);
        next["profiles"][0]["maxOutputTokens"] = json!(1_000_000);
        store(&mut gui, next.clone(), None).unwrap();
        assert_eq!(
            resolve_llm_profile(&gui, None)
                .unwrap()
                .context_window_tokens,
            Some(1_100_000)
        );
        next["connections"][0]["baseUrl"] = json!("https://api.deepseek.com/v1/");
        assert!(store(&mut gui, next, None)
            .unwrap_err()
            .contains("effective contextWindowTokens"));
    }

    #[test]
    fn new_presets_respect_shorter_windows_and_billing_routes() {
        for adapter in adapter_descriptors().as_array().unwrap() {
            let route = adapter["id"].as_str().unwrap();
            let url = adapter["defaultBaseUrl"].as_str().unwrap();
            let windows = direct_context_windows(route, url);
            assert!(direct_context_windows(route, "https://proxy.example/v1").is_none());
            for preset in adapter["models"].as_array().unwrap() {
                let id = preset["model"].as_str().unwrap();
                let expected = match id {
                    "k3-256k" | "kimi-for-coding-highspeed" => 262_144,
                    _ => 512_000,
                };
                assert_eq!(preset["contextWindowTokens"], expected, "{id}");
                let capacity = match (route, id) {
                    ("custom", _) => None,
                    ("openai-codex", _) => Some(872_000),
                    ("openai", _) => Some(1_050_000),
                    (_, "k3-256k" | "kimi-for-coding-highspeed") => Some(262_144),
                    (
                        "gemini" | "moonshot" | "moonshot-cn" | "kimi-coding"
                        | "kimi-coding-global",
                        _,
                    ) => Some(1_048_576),
                    _ => Some(1_000_000),
                };
                assert_eq!(
                    windows.and_then(|map| map.get(id).copied()),
                    capacity,
                    "{route}/{id}"
                );
                if id == "glm-5.3-flashx" {
                    assert_eq!(adapter["billingModes"][0], "metered");
                }
            }
            if adapter["id"] == "moonshot-cn" {
                assert_eq!(adapter["defaultBaseUrl"], "https://api.moonshot.cn/v1");
            }
        }
    }

    #[test]
    fn supported_templates_enable_native_search_without_overwriting_saved_choices() {
        let descriptors = adapter_descriptors();
        for adapter in descriptors.as_array().unwrap() {
            for model in adapter["models"].as_array().unwrap() {
                if matches!(adapter["id"].as_str().unwrap(), "openai" | "openai-codex") {
                    assert_eq!(model["hostedWebSearch"], "web_search");
                    assert_eq!(model["kind"], "responses");
                } else {
                    assert!(model.get("hostedWebSearch").is_none());
                }
            }
        }
        let root = std::env::temp_dir().join(
            crate::new_runtime_ref("search-choice-test")
                .unwrap()
                .replace(':', "-"),
        );
        let mut gui = GuiState::open_at(&root).unwrap();
        assert_eq!(document(&gui).unwrap()["profiles"], json!([]));
        let models = descriptors
            .as_array()
            .unwrap()
            .iter()
            .find(|adapter| adapter["id"] == "deepseek")
            .unwrap()["models"]
            .as_array()
            .unwrap();
        let mut template = models
            .iter()
            .find(|model| model["model"] == "deepseek-flash")
            .unwrap()
            .clone();
        assert_eq!(template["model"], "deepseek-flash");
        assert_eq!(template["thinking"], "enabled");
        assert_eq!(template["reasoningEffort"], "max");
        assert_eq!(template["imageInput"], true);
        let pro = models
            .iter()
            .find(|model| model["model"] == "deepseek-v4-pro")
            .unwrap();
        assert_eq!(pro["thinking"], "enabled");
        assert_eq!(pro["reasoningEffort"], "high");
        assert_eq!(pro["imageInput"], false);
        assert_eq!(pro["kind"], "responses");
        assert_eq!(pro["contextWindowTokens"], 512_000);
        assert_eq!(pro["maxOutputTokens"], 384_000);
        template["id"] = json!("model:deepseek-test");
        template["connectionId"] = json!("connection:deepseek-test");
        apply_edit(
            &mut gui,
            serde_json::from_value(json!({"connection":{
            "id":"connection:deepseek-test", "name":"DeepSeek test", "adapterId":"deepseek",
            "billingMode":"metered", "baseUrl":"https://api.deepseek.com", "credentialKind":"apiKey"
        }, "profile":template}))
            .unwrap(),
        )
        .unwrap();
        let initial = document(&gui).unwrap();
        let flash = &initial["profiles"][0];
        assert_eq!(flash["model"], "deepseek-flash");
        assert!(flash.get("hostedWebSearch").is_none());
        assert_eq!(flash["reasoningEffort"], "max");
        assert_eq!(flash["imageInput"], true);
        let edit: Edit = serde_json::from_value(json!({"connection":{
            "id":"search", "name":"Search", "adapterId":"openai", "billingMode":"metered",
            "baseUrl":"https://api.openai.com/v1", "credentialKind":"apiKey"}}))
        .unwrap();
        apply_edit(&mut gui, edit).unwrap();
        let mut saved = document(&gui).unwrap();
        for model in saved["profiles"].as_array_mut().unwrap() {
            model.as_object_mut().unwrap().remove("hostedWebSearch");
        }
        store(&mut gui, saved.clone(), None).unwrap();
        drop(gui);
        let reopened = GuiState::open_at(&root).unwrap();
        assert_eq!(document(&reopened).unwrap()["profiles"], saved["profiles"]);
        drop(reopened);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn plan_keys_and_oauth_are_validated_by_adapter_auth_capabilities() {
        let adapters = adapter_descriptors();
        for adapter in adapters.as_array().unwrap() {
            let mut connection = ModelConnection {
                id: "plan-test".into(),
                name: "Plan".into(),
                adapter_id: adapter["id"].as_str().unwrap().into(),
                billing_mode: adapter["billingModes"][0].as_str().unwrap().into(),
                base_url: adapter["defaultBaseUrl"].as_str().unwrap().into(),
                credential_kind: match adapter["authMethods"][0].as_str().unwrap() {
                    "browser" | "deviceCode" => "oauth",
                    method => method,
                }
                .into(),
                credential_ref: None,
            };
            connection.validate().unwrap();
            let actual_kind = connection.credential_kind.clone();
            for wrong_kind in ["apiKey", "oauth", "none"] {
                if wrong_kind != actual_kind {
                    connection.credential_kind = wrong_kind.into();
                    assert!(
                        connection.validate().is_err(),
                        "{} accepted {}",
                        connection.adapter_id,
                        wrong_kind
                    );
                }
            }
        }
        let find = |id: &str| {
            adapters
                .as_array()
                .unwrap()
                .iter()
                .find(|a| a["id"] == id)
                .unwrap()
        };
        for (api, plan) in [
            ("zhipu", "glm-coding"),
            ("zai", "zai-coding"),
            ("dashscope", "dashscope-coding"),
            ("volcengine", "volcengine-coding"),
        ] {
            assert_ne!(find(api)["defaultBaseUrl"], find(plan)["defaultBaseUrl"]);
            assert_eq!(find(plan)["authMethods"], json!(["apiKey"]));
            assert_eq!(find(plan)["quota"], false);
        }
    }

    #[test]
    fn metered_kimi_presets_keep_the_public_api_ids_and_protocol() {
        let adapters = adapter_descriptors();
        let metered = adapters
            .as_array()
            .unwrap()
            .iter()
            .find(|a| a["id"] == "moonshot")
            .unwrap();
        for id in ["kimi-k3.1-pro", "kimi-k3.1-pro-highspeed", "kimi-k3"] {
            let preset = metered["models"]
                .as_array()
                .unwrap()
                .iter()
                .find(|p| p["model"] == id)
                .unwrap();
            assert_eq!(preset["kind"], "openaiCompatible", "{id}");
            assert_eq!(preset["imageInput"], true, "{id}");
            assert_eq!(preset["contextWindowTokens"], 512_000, "{id}");
            assert_eq!(preset["reasoningEffort"], "max", "{id}");
        }
    }

    #[test]
    fn committed_key_survives_a_failed_profile_install_and_a_later_rename() {
        let root = tempfile::tempdir().unwrap();
        let mut gui = GuiState::open_at(root.path()).unwrap();
        let edit = |body| serde_json::from_value(body).unwrap();
        let mut item = json!({"id":"a","name":"Local","adapterId":"custom","billingMode":"metered",
            "baseUrl":"http://127.0.0.1:1/v1","credentialKind":"apiKey"});
        apply_edit(&mut gui, edit(json!({"connection":item,"apiKey":"first"}))).unwrap();
        let initial = connection(&gui, "a").unwrap();

        // Only block profile installation. The credential index remains writable.
        let path = gui.paths.llm_profiles_path.clone();
        let saved = path.with_extension("saved");
        std::fs::rename(&path, &saved).unwrap();
        std::fs::create_dir(&path).unwrap();
        let failure = apply_edit(
            &mut gui,
            edit(json!({"connection":item,"expectedConnection":initial,"apiKey":"second"})),
        )
        .unwrap_err();
        assert_eq!(failure.error.as_deref(), Some("connection_save_failed"));
        assert!(failure.message.as_deref().is_some_and(|s| !s.is_empty()));
        std::fs::remove_dir(&path).unwrap();
        std::fs::rename(saved, &path).unwrap();

        item["name"] = json!("Renamed");
        let stale = edit(json!({"connection":item,"expectedConnection":initial}));
        assert_eq!(
            apply_edit(&mut gui, stale).unwrap_err().error.as_deref(),
            Some("connection_changed")
        );
        let current = connection(&gui, "a").unwrap();
        assert_ne!(current.credential_ref, initial.credential_ref);
        assert_eq!(
            read_secret(&gui, &current).unwrap().as_deref(),
            Some("second")
        );
        apply_edit(
            &mut gui,
            edit(json!({"connection":item,"expectedConnection":current})),
        )
        .unwrap();
        drop(gui);
        let mut gui = GuiState::open_at(root.path()).unwrap();
        let reopened = connection(&gui, "a").unwrap();
        assert_eq!(reopened.name, "Renamed");
        assert_eq!(reopened.credential_ref, current.credential_ref);
        assert_eq!(
            read_secret(&gui, &reopened).unwrap().as_deref(),
            Some("second")
        );
        apply_edit(
            &mut gui,
            edit(json!({"removeConnectionId":"a","expectedConnection":reopened})),
        )
        .unwrap();
        assert!(credential_vault::keys(&gui.paths.llm_secrets_path)
            .unwrap()
            .is_empty());
    }

    #[test]
    fn shared_config_retirement_keeps_another_hosts_web_search_key() {
        for remove in [false, true] {
            let root = tempfile::tempdir().unwrap();
            let mut gui = GuiState::open_at(root.path()).unwrap();
            let item = json!({"id":"a","name":"Local","adapterId":"custom","billingMode":"metered",
                "baseUrl":"http://127.0.0.1:1/v1","credentialKind":"apiKey"});
            let edit = |body| serde_json::from_value(body).unwrap();
            apply_edit(&mut gui, edit(json!({"connection":item,"apiKey":"shared"}))).unwrap();
            let initial = connection(&gui, "a").unwrap();
            let reference = initial.credential_ref.as_deref().unwrap();
            let key = local_secret_ref_key(reference).unwrap();
            let mut paths = gui.paths.directories.clone();
            paths.data_dir = paths.data_dir.with_file_name("other-data");
            let mut other = GuiState::open_in(&paths).unwrap();
            let path = &other.paths.settings_path;
            let (raw, _) = crate::managed_plugins::preference_snapshot(path).unwrap();
            let patch = json!({"agent.web.search.authSecretRef": if remove {key} else {reference}});
            crate::managed_plugins::publish_preferences(path, &raw, &patch, None, None).unwrap();
            other.user_settings = crate::managed_plugins::preferences(path).unwrap();
            let body = if remove {
                json!({"removeConnectionId":"a","expectedConnection":initial})
            } else {
                json!({"connection":item,"expectedConnection":initial,"apiKey":"second"})
            };
            let (guard, _) = crate::managed_plugins::guard_preferences(path).unwrap();
            assert!(apply_edit(&mut gui, edit(body.clone())).is_err());
            assert_eq!(
                read_secret(&gui, &initial).unwrap().as_deref(),
                Some("shared")
            );
            drop(guard);
            apply_edit(&mut gui, edit(body)).unwrap();
            if remove {
                assert!(connection(&gui, "a").is_err());
            } else {
                assert_eq!(
                    read_secret(&gui, &connection(&gui, "a").unwrap())
                        .unwrap()
                        .as_deref(),
                    Some("second")
                );
            }
            let (_, tools) = crate::runtime_tool_configuration(&other).unwrap();
            assert_eq!(tools.values.get(key).map(String::as_str), Some("shared"));
        }
    }

    #[test]
    fn replacing_only_the_key_invalidates_old_writers_and_retires_the_old_secret() {
        let root = tempfile::tempdir().unwrap();
        let mut gui = GuiState::open_at(root.path()).unwrap();
        let edit = |body| serde_json::from_value(body).unwrap();
        let item = json!({"id":"a","name":"Local","adapterId":"custom","billingMode":"metered",
            "baseUrl":"http://127.0.0.1:1/v1","credentialKind":"apiKey"});
        apply_edit(&mut gui, edit(json!({"connection":item,"apiKey":"first"}))).unwrap();
        let initial = connection(&gui, "a").unwrap();
        apply_edit(
            &mut gui,
            edit(json!({"connection":item,"expectedConnection":initial,"apiKey":"second"})),
        )
        .unwrap();
        for stale in [
            json!({"connection":item,"expectedConnection":initial,"apiKey":"stale"}),
            json!({"removeConnectionId":"a","expectedConnection":initial}),
        ] {
            assert_eq!(
                apply_edit(&mut gui, edit(stale))
                    .unwrap_err()
                    .error
                    .as_deref(),
                Some("connection_changed")
            );
        }
        let current = connection(&gui, "a").unwrap();
        assert_ne!(initial.credential_ref, current.credential_ref);
        assert_eq!(
            read_secret(&gui, &current).unwrap().as_deref(),
            Some("second")
        );
        assert_eq!(
            credential_vault::keys(&gui.paths.llm_secrets_path)
                .unwrap()
                .len(),
            1
        );
        apply_edit(
            &mut gui,
            edit(json!({"connection":item,"expectedConnection":current})),
        )
        .unwrap();
        assert_eq!(
            connection(&gui, "a").unwrap().credential_ref,
            current.credential_ref
        );
    }

    #[test]
    fn stale_edits_only_conflict_with_changes_to_the_same_connection() {
        let root = tempfile::tempdir().unwrap();
        let mut gui = GuiState::open_at(root.path()).unwrap();
        let edit = |body| serde_json::from_value(body).unwrap();
        let original = json!({"id":"a","name":"Local","adapterId":"custom","billingMode":"metered",
            "baseUrl":"http://127.0.0.1:1/v1","credentialKind":"apiKey"});
        let create = || edit(json!({"connection":original,"expectedConnection":null}));
        apply_edit(&mut gui, create()).unwrap();
        let mut other = original.clone();
        other["id"] = json!("b");
        apply_edit(&mut gui, edit(json!({"connection":other}))).unwrap();
        let mut updated = original.clone();
        updated["baseUrl"] = json!("http://127.0.0.1:2/v1");
        apply_edit(
            &mut gui,
            edit(json!({"connection":updated,"expectedConnection":original})),
        )
        .unwrap();

        let stale = || {
            edit(
                json!({"connection":original,"apiKey":"unused-test-value","expectedConnection":original}),
            )
        };
        for request in [
            create(),
            stale(),
            edit(json!({"removeConnectionId":"a","expectedConnection":original})),
        ] {
            assert_eq!(
                apply_edit(&mut gui, request).unwrap_err().error.as_deref(),
                Some("connection_changed")
            );
        }
        assert_eq!(json!(connection(&gui, "a").unwrap()), updated);
        assert_eq!(json!(connection(&gui, "b").unwrap()), other);
        assert!(credential_vault::keys(&gui.paths.llm_secrets_path)
            .unwrap()
            .is_empty());
        apply_edit(
            &mut gui,
            edit(json!({"removeConnectionId":"a","expectedConnection":updated})),
        )
        .unwrap();
        assert!(apply_edit(&mut gui, stale()).is_err());
        assert!(connection(&gui, "a").is_err());
    }

    #[test]
    fn changing_one_connection_keeps_other_credentials_and_models() {
        let root = std::env::temp_dir().join(
            crate::new_runtime_ref("connection-test")
                .unwrap()
                .replace(':', "-"),
        );
        let mut gui = GuiState::open_at(&root).unwrap();
        for id in ["a", "b"] {
            let edit:Edit=serde_json::from_value(json!({"connection":{"id":id,"name":id,"adapterId":"openai","billingMode":"metered","baseUrl":"https://api.openai.com/v1","credentialKind":"apiKey"},"apiKey":format!("key-{id}")})).unwrap();
            apply_edit(&mut gui, edit).unwrap();
        }
        let before = document(&gui).unwrap()["profiles"].clone();
        let mut a = connection(&gui, "a").unwrap();
        a.name = "Renamed".into();
        apply_edit(
            &mut gui,
            serde_json::from_value(json!({"connection":a,"apiKey":"replaced-a"})).unwrap(),
        )
        .unwrap();
        assert_eq!(
            read_secret(&gui, &connection(&gui, "a").unwrap())
                .unwrap()
                .as_deref(),
            Some("replaced-a")
        );
        assert_eq!(
            read_secret(&gui, &connection(&gui, "b").unwrap())
                .unwrap()
                .as_deref(),
            Some("key-b")
        );
        assert_eq!(document(&gui).unwrap()["profiles"], before);
        apply_edit(
            &mut gui,
            serde_json::from_value(json!({"connection":a,"apiKey":null})).unwrap(),
        )
        .unwrap();
        assert!(read_secret(&gui, &connection(&gui, "a").unwrap())
            .unwrap()
            .is_none());
        assert_eq!(
            read_secret(&gui, &connection(&gui, "b").unwrap())
                .unwrap()
                .as_deref(),
            Some("key-b")
        );
        drop(gui);
        fs::remove_dir_all(root).unwrap();
    }
}
