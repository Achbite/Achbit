use crate::prelude::*;
use crate::read_optional_json_file;
use std::collections::HashSet;

pub(crate) const DEFAULT_PROFILES: &str =
    include_str!("../../../config/defaults/llm-profiles.json");

#[cfg(test)]
pub(crate) fn fixture_profiles() -> Value {
    json!({"profiles":[{
        "id":"model:fixture", "name":"Fixture model", "connectionId":"connection:fixture",
        "kind":"responses", "providerFlavor":"openai", "model":"fixture-model",
        "contextWindowTokens":128000, "maxOutputTokens":16000, "enabled":true
    }], "defaultProfileId":"model:fixture", "connections":[{
        "id":"connection:fixture", "name":"Fixture connection", "adapterId":"custom",
        "billingMode":"metered", "baseUrl":"https://example.test/v1", "credentialKind":"apiKey"
    }]})
}

#[derive(Debug)]
pub(crate) enum LlmProfileStore {
    Ready(Value),
    InvalidDefault { value: Value, message: String },
    Unavailable(String),
}

impl LlmProfileStore {
    pub(crate) fn load_with_secrets(path: &FsPath, secrets_path: &FsPath) -> Self {
        let mut value = match read_optional_json_file(path) {
            Ok(Some(value)) => value,
            Ok(None) => match serde_json::from_str(DEFAULT_PROFILES) {
                Ok(value) => value,
                Err(error) => {
                    return Self::Unavailable(format!(
                        "Cannot parse built-in LLM defaults: {error}"
                    ))
                }
            },
            Err(error) => return Self::Unavailable(error),
        };
        if let Err(error) =
            crate::model_connections::separate_connection_fields(&mut value, secrets_path)
                .and_then(|()| validate_profile_document(&value))
        {
            return Self::Unavailable(format!("{}: {error}", path.display()));
        }
        match validate_default_profile(&value) {
            Ok(()) => Self::Ready(value),
            Err(error) => Self::InvalidDefault {
                value,
                message: format!("{}: {error}", path.display()),
            },
        }
    }

    pub(crate) fn usable(&self) -> Result<&Value, String> {
        match self {
            Self::Ready(value) => Ok(value),
            Self::InvalidDefault { message, .. } | Self::Unavailable(message) => {
                Err(message.clone())
            }
        }
    }

    pub(crate) fn select_default(
        &mut self,
        path: &PathBuf,
        profile_id: &str,
    ) -> Result<(), String> {
        let current = match self {
            Self::Ready(value) | Self::InvalidDefault { value, .. } => value,
            Self::Unavailable(error) => return Err(error.clone()),
        };
        if !current["profiles"]
            .as_array()
            .expect("validated profile list")
            .iter()
            .any(|profile| {
                profile["id"].as_str() == Some(profile_id)
                    && profile["enabled"].as_bool() == Some(true)
            })
        {
            return Err(format!("Missing or disabled model profile: {profile_id}"));
        }
        if current["defaultProfileId"].as_str() == Some(profile_id) {
            return Ok(());
        }
        let mut next = current.clone();
        next["defaultProfileId"] = json!(profile_id);
        crate::atomic_write_json(path, &next)?;
        *self = Self::Ready(next);
        Ok(())
    }

    pub(crate) fn settings_response(&self, path: &FsPath) -> Json<crate::ApiResponse> {
        let with_path = |value: &Value| {
            let mut value = value.clone();
            value["storePath"] = json!(path.to_string_lossy());
            value
        };
        match self {
            Self::Ready(value) => crate::ApiResponse::ok(with_path(value)),
            Self::InvalidDefault { value, message } => crate::ApiResponse::error_with_data(
                "invalid_llm_profile_store_schema",
                message,
                with_path(value),
            ),
            Self::Unavailable(message) => {
                crate::ApiResponse::error("invalid_llm_profile_store_schema", message)
            }
        }
    }
}

pub(crate) fn local_secret_ref_key(secret_ref: &str) -> Option<&str> {
    if secret_ref.trim() != secret_ref {
        return None;
    }
    let key = secret_ref.strip_prefix("local-secret:")?;
    (!key.is_empty() && key.trim() == key).then_some(key)
}

pub(crate) fn llm_profile_value_is_enabled(profile: &Value) -> bool {
    validate_llm_profile(profile).is_ok()
        && profile.get("enabled").and_then(Value::as_bool) == Some(true)
}

pub(crate) fn validate_llm_profile(profile: &Value) -> Result<(), String> {
    const FIELDS: &[&str] = &[
        "id",
        "name",
        "connectionId",
        "kind",
        "providerFlavor",
        "model",
        "contextWindowTokens",
        "maxOutputTokens",
        "temperature",
        "reasoningEffort",
        "thinking",
        "hostedWebSearch",
        "enabled",
        "imageInput",
        "fileInputMediaTypes",
    ];
    let profile = profile
        .as_object()
        .ok_or("Profile must be a JSON object.")?;
    if let Some(field) = profile
        .keys()
        .find(|field| !FIELDS.contains(&field.as_str()))
    {
        return Err(format!("Unknown field {field}."));
    }
    let text = |field: &str| {
        profile
            .get(field)
            .and_then(Value::as_str)
            .is_some_and(|value| !value.is_empty() && value.trim() == value)
    };
    for field in ["id", "name", "model", "connectionId"] {
        if !text(field) {
            return Err(format!(
                "{field} must be a nonempty string without surrounding whitespace."
            ));
        }
    }
    if !profile.get("enabled").is_some_and(Value::is_boolean) {
        return Err("enabled must be a boolean.".into());
    }
    if profile
        .get("imageInput")
        .is_some_and(|value| !value.is_boolean())
    {
        return Err("imageInput must be a boolean.".into());
    }
    if !matches!(
        profile.get("kind").and_then(Value::as_str),
        Some("openaiCompatible" | "responses" | "anthropic" | "ollama")
    ) {
        return Err("kind must be openaiCompatible, responses, anthropic or ollama.".into());
    }
    resolve_file_input_media_types(
        profile["kind"].as_str().unwrap(),
        profile.get("fileInputMediaTypes"),
    )?;
    if !matches!(
        profile.get("providerFlavor").and_then(Value::as_str),
        Some("openai" | "deepseek" | "zhipu" | "moonshot")
    ) {
        return Err("providerFlavor must be openai, deepseek, zhipu or moonshot.".into());
    }
    for field in ["contextWindowTokens", "maxOutputTokens"] {
        if profile.get(field).is_some_and(|value| {
            !value
                .as_u64()
                .is_some_and(|number| number > 0 && number <= 1_000_000_000)
        }) {
            return Err(format!(
                "{field} must be an integer between 1 and 1000000000."
            ));
        }
    }
    if profile
        .get("temperature")
        .is_some_and(|value| !value.as_f64().is_some_and(f64::is_finite))
    {
        return Err("temperature must be finite.".into());
    }
    if profile.get("reasoningEffort").is_some_and(|value| {
        !matches!(
            value.as_str(),
            Some("low" | "medium" | "high" | "xhigh" | "max")
        )
    }) {
        return Err("reasoningEffort must be low, medium, high, xhigh or max.".into());
    }
    if profile
        .get("thinking")
        .is_some_and(|value| !matches!(value.as_str(), Some("enabled" | "disabled")))
    {
        return Err("thinking must be enabled or disabled.".into());
    }
    if profile.get("hostedWebSearch").is_some_and(|value| {
        value.as_str() != Some("web_search")
            || profile.get("kind").and_then(Value::as_str) != Some("responses")
    }) {
        return Err("hostedWebSearch supports only web_search on responses profiles.".into());
    }
    if let (Some(context), Some(output)) = (
        profile.get("contextWindowTokens").and_then(Value::as_u64),
        profile.get("maxOutputTokens").and_then(Value::as_u64),
    ) {
        if output >= context {
            return Err("maxOutputTokens must be less than contextWindowTokens.".into());
        }
    }
    Ok(())
}

pub(crate) fn validate_file_input_media_types(
    kind: &str,
    media_types: &[String],
) -> Result<(), String> {
    if !media_types.is_empty() && kind != "openaiCompatible" {
        return Err("fileInputMediaTypes is only supported for Chat Compatible models.".into());
    }
    let mut seen = HashSet::new();
    if media_types
        .iter()
        .any(|media| media != "application/pdf" || !seen.insert(media))
    {
        return Err("fileInputMediaTypes supports only application/pdf without duplicates.".into());
    }
    Ok(())
}

pub(crate) fn resolve_file_input_media_types(
    kind: &str,
    value: Option<&Value>,
) -> Result<Vec<String>, String> {
    let media_types: Vec<String> = match value {
        None => Vec::new(),
        Some(value) => serde_json::from_value(value.clone())
            .map_err(|_| "fileInputMediaTypes must be an array of strings.".to_string())?,
    };
    validate_file_input_media_types(kind, &media_types)?;
    Ok(media_types)
}

pub(crate) fn validate_profile_document(config: &Value) -> Result<(), String> {
    let config = config
        .as_object()
        .ok_or("The LLM profile file must be a JSON object.")?;
    if config.len() != 3
        || config.keys().any(|field| {
            !matches!(
                field.as_str(),
                "profiles" | "defaultProfileId" | "connections"
            )
        })
    {
        return Err(
            "LLM configuration requires profiles, connections and defaultProfileId.".into(),
        );
    }
    let profiles = config
        .get("profiles")
        .and_then(Value::as_array)
        .ok_or("profiles must be an array.")?;
    let connections: Vec<crate::model_connections::ModelConnection> = serde_json::from_value(
        config
            .get("connections")
            .cloned()
            .ok_or("connections is required.")?,
    )
    .map_err(|error| error.to_string())?;
    let mut connection_ids = HashSet::new();
    for connection in &connections {
        connection.validate()?;
        if !connection_ids.insert(connection.id.as_str()) {
            return Err("Duplicate connection ID.".into());
        }
    }
    let mut ids = HashSet::with_capacity(profiles.len());
    for (index, profile) in profiles.iter().enumerate() {
        validate_llm_profile(profile).map_err(|error| format!("profiles[{index}].{error}"))?;
        if !connection_ids.contains(profile["connectionId"].as_str().unwrap()) {
            return Err(format!(
                "profiles[{index}] references a missing connection."
            ));
        }
        let id = profile["id"].as_str().expect("validated profile id");
        if !ids.insert(id) {
            return Err(format!("Duplicate profiles[{index}].id: {id}"));
        }
    }
    if !matches!(config.get("defaultProfileId"), Some(Value::Null))
        && !config
            .get("defaultProfileId")
            .and_then(Value::as_str)
            .is_some_and(|id| !id.is_empty() && id.trim() == id)
    {
        return Err(
            "defaultProfileId must be null or a nonempty string without surrounding whitespace."
                .into(),
        );
    }
    Ok(())
}

fn validate_default_profile(config: &Value) -> Result<(), String> {
    if let Some(id) = config["defaultProfileId"].as_str() {
        if !config["profiles"]
            .as_array()
            .expect("validated profile list")
            .iter()
            .any(|profile| profile["id"].as_str() == Some(id))
        {
            return Err(format!(
                "defaultProfileId references a missing profile: {id}"
            ));
        }
    }
    Ok(())
}

pub(crate) fn validate_llm_profile_store(config: &Value) -> Result<(), String> {
    validate_profile_document(config)?;
    validate_default_profile(config)
}

/// Expand an explicit per-model edit against the current store, preserving other models.
pub(crate) fn expand_profile_edit(store: &LlmProfileStore, body: Value) -> Result<Value, String> {
    let operations = ["profiles", "profile", "removeProfileId"]
        .iter()
        .filter(|field| body.get(**field).is_some())
        .count();
    if operations != 1 {
        return Err("Choose one operation per update: replace the model list, save a model or remove a model.".into());
    }
    if body.get("profiles").is_some() {
        return Ok(body);
    }
    let current = match store {
        LlmProfileStore::Ready(value) | LlmProfileStore::InvalidDefault { value, .. } => {
            Some(value)
        }
        LlmProfileStore::Unavailable(_) => None,
    };
    let mut profiles = current
        .and_then(|value| value["profiles"].as_array())
        .cloned()
        .unwrap_or_default();
    if let Some(profile) = body.get("profile") {
        validate_llm_profile(profile)?;
        if let Some(existing) = profiles.iter_mut().find(|item| item["id"] == profile["id"]) {
            *existing = profile.clone();
        } else {
            profiles.push(profile.clone());
        }
    } else {
        let id = body["removeProfileId"]
            .as_str()
            .ok_or("removeProfileId must be a model ID.")?;
        let Some(index) = profiles
            .iter()
            .position(|profile| profile["id"].as_str() == Some(id))
        else {
            return Err(format!("Model profile not found: {id}"));
        };
        profiles.remove(index);
    }
    let mut default = body
        .get("defaultProfileId")
        .cloned()
        .or_else(|| current.map(|value| value["defaultProfileId"].clone()))
        .unwrap_or_else(|| {
            if body["profile"]["enabled"].as_bool() == Some(true) {
                body["profile"]["id"].clone()
            } else {
                Value::Null
            }
        });
    if body.get("removeProfileId").is_some_and(|id| id == &default) {
        default = Value::Null;
    }
    let expanded = json!({"profiles": profiles, "defaultProfileId": default});
    Ok(expanded)
}

#[cfg(test)]
mod tests {
    use super::*;

    struct ConfigRoot(PathBuf);

    impl ConfigRoot {
        fn new() -> Self {
            let mut entropy = [0_u8; 8];
            getrandom::fill(&mut entropy).unwrap();
            let path = std::env::temp_dir().join(format!(
                "achbit-llm-config-{:016x}",
                u64::from_ne_bytes(entropy)
            ));
            fs::create_dir_all(path.join("config/user/local/settings")).unwrap();
            Self(path)
        }

        fn profile_path(&self) -> PathBuf {
            crate::HostPaths::at(&self.0).llm_profiles_path
        }
    }

    impl Drop for ConfigRoot {
        fn drop(&mut self) {
            fs::remove_dir_all(&self.0).unwrap();
        }
    }

    #[test]
    fn last_selected_model_is_persisted_without_changing_profile_contents() {
        let root = ConfigRoot::new();
        let profiles = json!([
            {"id":"my-model-b", "name":"B", "kind":"responses", "providerFlavor":"openai", "model":"b-model", "enabled":true, "connectionId":"connection:shared"},
            {"id":"custom-c", "name":"C", "kind":"anthropic", "providerFlavor":"openai", "model":"c-model", "enabled":true, "connectionId":"connection:shared"}
        ]);
        let original = json!({"profiles":profiles, "defaultProfileId":"my-model-b", "connections":[{
            "id":"connection:shared","name":"API","adapterId":"custom","billingMode":"metered","baseUrl":"https://example.test","credentialKind":"apiKey"
        }]});
        fs::write(root.profile_path(), serde_json::to_vec(&original).unwrap()).unwrap();
        for id in ["custom-c", "my-model-b"] {
            let mut store = LlmProfileStore::load_with_secrets(
                &root.profile_path(),
                &root.0.join("secrets.json"),
            );
            store.select_default(&root.profile_path(), id).unwrap();
            let reloaded = LlmProfileStore::load_with_secrets(
                &root.profile_path(),
                &root.0.join("secrets.json"),
            );
            assert_eq!(reloaded.usable().unwrap()["defaultProfileId"], id);
            assert_eq!(reloaded.usable().unwrap()["profiles"], profiles);
        }
        let before = fs::read(root.profile_path()).unwrap();
        let mut store =
            LlmProfileStore::load_with_secrets(&root.profile_path(), &root.0.join("secrets.json"));
        assert!(store
            .select_default(&root.profile_path(), "unknown")
            .is_err());
        assert_eq!(fs::read(root.profile_path()).unwrap(), before);
    }

    #[test]
    fn saving_one_model_preserves_other_models_and_the_saved_default() {
        let a = json!({"id":"user-a", "name":"A", "kind":"responses", "providerFlavor":"openai", "model":"a", "enabled":true, "connectionId":"connection:a"});
        let b = json!({"id":"user-b", "name":"B", "kind":"anthropic", "providerFlavor":"openai", "model":"b", "enabled":true, "connectionId":"connection:b"});
        let original = json!({"profiles":[a,b], "defaultProfileId":"user-b"});
        let store = LlmProfileStore::Ready(original.clone());
        let mut edited = a.clone();
        edited["name"] = json!("Saved A");
        let expanded = expand_profile_edit(&store, json!({"profile":edited})).unwrap();
        assert_eq!(expanded["profiles"], json!([edited, b]));
        assert_eq!(expanded["defaultProfileId"], "user-b");
        assert_eq!(store.usable().unwrap(), &original);
        assert!(expand_profile_edit(&store, json!({"removeProfileId":"missing"})).is_err());
        let removed = expand_profile_edit(&store, json!({"removeProfileId":"user-a"})).unwrap();
        assert_eq!(
            removed,
            json!({"profiles":[b], "defaultProfileId":"user-b"})
        );
        let removed_default =
            expand_profile_edit(&store, json!({"removeProfileId":"user-b"})).unwrap();
        assert!(removed_default["defaultProfileId"].is_null());
        assert_eq!(removed_default["profiles"], json!([a]));
    }

    #[test]
    fn packaged_defaults_are_valid_and_are_the_missing_file_defaults() {
        let root = ConfigRoot::new();
        let defaults: Value = serde_json::from_str(DEFAULT_PROFILES).unwrap();
        validate_llm_profile_store(&defaults).unwrap();
        assert_eq!(
            defaults,
            json!({"profiles":[], "connections":[], "defaultProfileId":null})
        );
        let gui = crate::GuiState::open_at(&root.0).unwrap();
        assert_eq!(gui.llm_profiles.usable().unwrap(), &defaults);
        assert!(!root.profile_path().exists());
        assert!(!gui.paths.llm_secrets_path.exists());
        assert!(!crate::model_connections::adapter_descriptors()
            .as_array()
            .unwrap()
            .is_empty());
        let mut invalid = fixture_profiles();
        invalid["profiles"][0]["maxOutputTokens"] = json!("invalid");
        assert!(validate_llm_profile_store(&invalid)
            .unwrap_err()
            .contains("profiles[0].maxOutputTokens"));
        let mut missing_flavor = fixture_profiles();
        missing_flavor["profiles"][0]
            .as_object_mut()
            .unwrap()
            .remove("providerFlavor");
        assert!(validate_llm_profile_store(&missing_flavor)
            .unwrap_err()
            .contains("profiles[0].providerFlavor"));
    }

    #[test]
    fn invalid_default_keeps_history_and_editable_profiles_but_blocks_model_use() {
        let root = ConfigRoot::new();
        {
            let mut gui = crate::GuiState::open_at(&root.0).unwrap();
            gui.conversation_catalog
                .write_rows(
                    &gui.paths.catalog_store_path,
                    vec![],
                    None,
                    Some(crate::conversation_catalog::ConversationSessionRecord {
                        id: "session:existing".into(),
                        title: "Existing conversation".into(),
                        title_source: Some(
                            crate::conversation_catalog::ConversationTitleSource::Initial,
                        ),
                        workspace_bindings: vec![],
                        project_id: None,
                        profile_id: None,
                        created_at: "2026-09-14T00:00:00Z".into(),
                        updated_at: "2026-09-14T00:00:00Z".into(),
                    }),
                )
                .unwrap();
        }
        let mut config = fixture_profiles();
        config["defaultProfileId"] = json!("profile:missing");
        let original = serde_json::to_string(&config).unwrap();
        fs::write(root.profile_path(), &original).unwrap();
        let gui = crate::GuiState::open_at(&root.0).unwrap();
        assert!(gui.conversation_catalog_error.is_none());
        assert_eq!(gui.conversation_catalog.sessions[0].id, "session:existing");
        let error = gui.llm_profiles.usable().unwrap_err();
        assert!(error.contains("defaultProfileId"));
        assert!(error.contains("profile:missing"));
        assert!(error.contains(root.profile_path().to_str().unwrap()));
        assert_eq!(crate::resolve_llm_profile(&gui, None).unwrap_err(), error);
        assert_eq!(
            crate::resolve_llm_profile(&gui, config["profiles"][0]["id"].as_str()).unwrap_err(),
            error
        );
        let response = gui
            .llm_profiles
            .settings_response(&gui.paths.llm_profiles_path)
            .0;
        assert!(!response.ok);
        let mut editable = response.data.unwrap();
        editable.as_object_mut().unwrap().remove("storePath");
        assert_eq!(editable, config);
        assert_eq!(fs::read_to_string(root.profile_path()).unwrap(), original);
    }

    #[test]
    fn unreadable_profile_json_does_not_block_host_or_create_replacement_data() {
        let root = ConfigRoot::new();
        let original = "{\"profiles\":[";
        fs::write(root.profile_path(), original).unwrap();
        let gui = crate::GuiState::open_at(&root.0).unwrap();
        let error = gui.llm_profiles.usable().unwrap_err();
        assert!(error.contains("parse "));
        assert!(error.contains(root.profile_path().to_str().unwrap()));
        assert_eq!(crate::resolve_llm_profile(&gui, None).unwrap_err(), error);
        let response = gui
            .llm_profiles
            .settings_response(&gui.paths.llm_profiles_path)
            .0;
        assert!(!response.ok);
        assert!(response.data.is_none());
        assert_eq!(response.message.as_deref(), Some(error.as_str()));
        assert_eq!(fs::read_to_string(root.profile_path()).unwrap(), original);
    }

    #[test]
    fn native_pdf_profile_capability_is_explicit_and_chat_compatible_only() {
        let mut profile = json!({"id":"pdf", "name":"PDF", "kind":"openaiCompatible", "providerFlavor":"openai",
            "model":"custom", "connectionId":"connection:test", "enabled":true});
        validate_llm_profile(&profile).unwrap();
        assert!(resolve_file_input_media_types(
            "openaiCompatible",
            profile.get("fileInputMediaTypes")
        )
        .unwrap()
        .is_empty());
        profile["fileInputMediaTypes"] = json!(["application/pdf"]);
        validate_llm_profile(&profile).unwrap();
        for kind in ["responses", "anthropic", "ollama"] {
            profile["kind"] = json!(kind);
            assert!(validate_llm_profile(&profile)
                .unwrap_err()
                .contains("Chat Compatible"));
        }
        profile["kind"] = json!("openaiCompatible");
        for invalid in [
            json!(null),
            json!("application/pdf"),
            json!(["text/plain"]),
            json!(["application/pdf", "application/pdf"]),
        ] {
            profile["fileInputMediaTypes"] = invalid;
            assert!(validate_llm_profile(&profile).is_err());
        }
    }
}
