use crate::llm_transport::{resolve_llm_profile, ResolvedLlmProfile};
use crate::prelude::*;
use crate::GuiState;
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ProviderRuntimeSnapshot {
    pub(crate) provider_runtime_ref: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) input_token_calibration_key: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) continuation_key: Option<String>,
    pub(crate) profile_id: String,
    pub(crate) model: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) reasoning_effort: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) reasoning_effort_override: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) thinking: Option<String>,
    pub(crate) context_window_tokens: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) context_target_tokens: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) max_input_tokens: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) minimum_output_tokens: Option<u32>,
    pub(crate) max_output_tokens: u32,
    pub(crate) api_surface: &'static str,
    pub(crate) hosted_web_search: &'static str,
    pub(crate) file_input_media_types: Vec<String>,
}

#[derive(Clone)]
pub(crate) struct ProviderRuntimeBinding {
    snapshot: ProviderRuntimeSnapshot,
    profile: ResolvedLlmProfile,
    codex_turn_state: crate::provider_transport::CodexTurnState,
}

impl ProviderRuntimeBinding {
    pub(crate) fn snapshot(&self) -> &ProviderRuntimeSnapshot {
        &self.snapshot
    }

    pub(crate) fn profile(&self) -> ResolvedLlmProfile {
        self.profile.clone()
    }

    pub(crate) fn codex_request_context(
        &self,
        session_id: &str,
    ) -> crate::provider_transport::CodexRequestContext {
        crate::provider_transport::CodexRequestContext {
            session_id: session_id.to_owned(),
            turn_state: self.codex_turn_state.clone(),
        }
    }

    /// A permission review is self-contained. Never reuse main or earlier review affinity.
    pub(crate) fn review_request_context(
        &self,
        session_id: &str,
        request_id: &str,
    ) -> crate::provider_transport::CodexRequestContext {
        crate::provider_transport::CodexRequestContext {
            session_id: format!("{session_id}:review:{request_id}"),
            turn_state: Default::default(),
        }
    }

    pub(crate) fn approval_reviewer(&self, effort: Option<&str>) -> Result<Self, String> {
        let mut binding = self.clone();
        binding.codex_turn_state = Default::default();
        if let Some(effort) = effort {
            binding.profile = with_reasoning_override(binding.profile, Some(effort))?;
            binding.snapshot.reasoning_effort = Some(effort.to_string());
            binding.snapshot.reasoning_effort_override = Some(effort.to_string());
        }
        binding.snapshot.provider_runtime_ref = crate::new_runtime_ref("provider-runtime")?;
        binding.snapshot.hosted_web_search = "none";
        binding.profile.hosted_web_search = None;
        binding.snapshot.input_token_calibration_key =
            Some(input_token_calibration_key(&binding.profile));
        Ok(binding)
    }
}

#[derive(Clone, Default)]
pub(crate) struct ProviderRuntimeRegistry {
    bindings: Arc<Mutex<HashMap<ProviderRunKey, ProviderRuntimeBinding>>>,
}

impl ProviderRuntimeRegistry {
    pub(crate) fn prepare(
        gui: &GuiState,
        profile_id: Option<&str>,
        reasoning_effort_override: Option<&str>,
    ) -> Result<ProviderRuntimeBinding, String> {
        capture_binding(gui, profile_id, reasoning_effort_override, None)
    }

    pub(crate) fn prepare_agent(
        gui: &GuiState,
        profile_id: Option<&str>,
        reasoning_effort_override: Option<&str>,
        model: Option<&Value>,
    ) -> Result<ProviderRuntimeBinding, String> {
        capture_binding(gui, profile_id, reasoning_effort_override, model)
    }

    pub(crate) fn bind(
        &self,
        session_id: &str,
        run_id: &str,
        binding: ProviderRuntimeBinding,
    ) -> Result<(), String> {
        let key = ProviderRunKey::new(session_id, run_id, &binding.snapshot.provider_runtime_ref);
        let mut bindings = self.lock()?;
        if let Some(existing) = bindings.get(&key) {
            if existing.snapshot.provider_runtime_ref != binding.snapshot.provider_runtime_ref
                || existing.snapshot.profile_id != binding.snapshot.profile_id
            {
                return Err("Run already bound to another provider runtime.".to_string());
            }
            return Ok(());
        }
        bindings.insert(key, binding);
        Ok(())
    }

    pub(crate) fn resolve(
        &self,
        session_id: &str,
        run_id: &str,
        provider_runtime_ref: &str,
        profile_id: &str,
        reasoning_effort_override: Option<&str>,
    ) -> Result<ProviderRuntimeBinding, String> {
        if provider_runtime_ref.trim() != provider_runtime_ref
            || provider_runtime_ref.is_empty()
            || profile_id.trim() != profile_id
            || profile_id.is_empty()
        {
            return Err("Invalid provider runtime identity.".to_string());
        }
        let key = ProviderRunKey::new(session_id, run_id, provider_runtime_ref);
        if let Some(binding) = self.lock()?.get(&key).cloned() {
            if binding.snapshot.provider_runtime_ref != provider_runtime_ref
                || binding.snapshot.profile_id != profile_id
                || binding.snapshot.reasoning_effort_override.as_deref()
                    != reasoning_effort_override
            {
                return Err("Provider runtime identity mismatch for this run.".to_string());
            }
            return Ok(binding);
        }

        Err("Provider runtime binding lost. History is available. Start a new run.".to_string())
    }

    pub(crate) fn release(&self, session_id: &str, run_id: &str) -> Result<(), String> {
        self.lock()?
            .retain(|key, _| key.session_id != session_id || key.run_id != run_id);
        Ok(())
    }

    pub(crate) fn clear(&self) -> Result<(), String> {
        self.lock()?.clear();
        Ok(())
    }

    fn lock(
        &self,
    ) -> Result<std::sync::MutexGuard<'_, HashMap<ProviderRunKey, ProviderRuntimeBinding>>, String>
    {
        self.bindings
            .lock()
            .map_err(|_| "Provider runtime registry lock poisoned.".to_string())
    }
}

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
struct ProviderRunKey {
    session_id: String,
    run_id: String,
    provider_runtime_ref: String,
}

impl ProviderRunKey {
    fn new(session_id: &str, run_id: &str, provider_runtime_ref: &str) -> Self {
        Self {
            session_id: session_id.to_string(),
            run_id: run_id.to_string(),
            provider_runtime_ref: provider_runtime_ref.to_string(),
        }
    }
}

fn capture_binding(
    gui: &GuiState,
    requested_profile_id: Option<&str>,
    reasoning_effort_override: Option<&str>,
    agent_model: Option<&Value>,
) -> Result<ProviderRuntimeBinding, String> {
    let profile_id = selected_profile_id(gui, requested_profile_id)?;
    let mut profile = resolve_llm_profile(gui, Some(&profile_id))?;
    if let Some(model) = agent_model {
        if model["profileId"] != profile_id {
            return Err("Subagents must retain their original instance model settings.".into());
        }
        profile.model = model["model"]
            .as_str()
            .ok_or("Missing subagent instance model.")?
            .into();
        profile.thinking = model["thinking"].as_str().map(str::to_owned);
        profile.reasoning_effort = model["reasoningEffort"].as_str().map(str::to_owned);
        apply_instance_parameters(&mut profile, &model["parameters"])?;
    }
    let mut profile = with_reasoning_override(profile, reasoning_effort_override)?;
    let configured_window = profile
        .context_window_tokens
        .filter(|value| *value > 0)
        .ok_or_else(|| "LLM profile requires positive contextWindowTokens.".to_string())?;
    let max_output_tokens = profile
        .max_output_tokens
        .filter(|value| *value > 0)
        .ok_or_else(|| "LLM profile requires positive maxOutputTokens.".to_string())?;
    let window = resolved_context_window(&profile, configured_window, max_output_tokens)?;

    let minimum_output_tokens =
        crate::llm_protocol::minimum_output_tokens(&profile, max_output_tokens);
    if minimum_output_tokens.is_some_and(|minimum| minimum > max_output_tokens) {
        return Err("Manual thinking requires maxOutputTokens above 1024.".into());
    }
    // Usage from the transport and the durable runtime must describe the same window.
    profile.context_window_tokens = Some(window.capacity);
    let snapshot = ProviderRuntimeSnapshot {
        provider_runtime_ref: crate::new_runtime_ref("provider-runtime")?,
        input_token_calibration_key: Some(input_token_calibration_key(&profile)),
        continuation_key: Some(continuation_key(&profile)),
        profile_id,
        model: profile.model.clone(),
        reasoning_effort: profile.reasoning_effort.clone(),
        reasoning_effort_override: reasoning_effort_override.map(str::to_string),
        thinking: profile.thinking.clone(),
        context_window_tokens: window.capacity,
        context_target_tokens: window.target,
        max_input_tokens: window.max_input,
        minimum_output_tokens,
        max_output_tokens,
        file_input_media_types: profile.file_input_media_types.clone(),
        api_surface: match profile.kind.as_str() {
            "openaiCompatible" => "chatCompletions",
            "responses" => "responses",
            "anthropic" => "anthropicMessages",
            "ollama" => "ollamaChat",
            _ => return Err("Cannot map LLM profile kind to a provider API surface.".to_string()),
        },
        hosted_web_search: match profile.hosted_web_search.as_deref() {
            Some("web_search") if profile.provider_flavor.as_deref() == Some("openai") => {
                "web_search"
            }
            // Flash Responses ignores this built-in tool. DeepSeek, GLM and
            // Kimi use the search API selected by the run's Kernel adapter.
            Some("web_search") => "none",
            None => "none",
            Some(_) => return Err("Cannot map LLM profile hostedWebSearch.".to_string()),
        },
    };
    Ok(ProviderRuntimeBinding {
        snapshot,
        profile,
        codex_turn_state: Default::default(),
    })
}

#[derive(Debug, PartialEq)]
struct ContextWindow {
    capacity: u64,
    target: Option<u64>,
    max_input: Option<u64>,
}

fn resolved_context_window(
    profile: &ResolvedLlmProfile,
    configured: u64,
    max_output: u32,
) -> Result<ContextWindow, String> {
    let adapter = profile.connection.adapter_id.as_str();
    let url = profile
        .base_url
        .as_deref()
        .unwrap_or(&profile.connection.base_url);
    let direct = crate::model_connections::checked_direct_window(
        adapter,
        url,
        &profile.model,
        configured,
        u64::from(max_output),
    )?;
    let capacity = direct.unwrap_or(configured);
    // Reducing the output allowance cannot buy more input than a provider accepts.
    let max_input = match (direct, adapter, profile.model.as_str()) {
        (Some(_), "openai", "gpt-6.3-astra" | "gpt-6.2-astra" | "gpt-6.2-sol") => Some(922_000),
        (
            Some(_),
            "dashscope" | "dashscope-coding",
            "qwen4-max" | "qwen3.8-flash" | "qwen3.7-plus",
        ) => Some(if profile.thinking.as_deref() == Some("disabled") {
            991_808
        } else {
            983_616
        }),
        _ => None,
    };
    Ok(ContextWindow {
        capacity,
        target: (configured < capacity).then_some(configured),
        max_input,
    })
}

// The previous format included a request budget. Recreate its key only when
// opening that history so upgrading a minimal session never needs session.read.
#[derive(Debug, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct LegacyModelContext {
    reasoning_effort: Option<String>,
}

impl LegacyModelContext {
    pub(crate) fn key_for(&self, binding: &ProviderRuntimeBinding) -> String {
        let mut identity = continuation_identity(&binding.profile);
        identity["reasoningEffort"] = json!(self.reasoning_effort);
        format!(
            "model-context:{:x}",
            Sha256::digest(identity.to_string().as_bytes())
        )
    }
}

// Native objects belong to a resolved service/account/model, not merely an API surface.
// No credential is serialized into the snapshot. API-key replacement may change
// accounts under the same connection/ref; use its opaque digest only. OAuth uses
// account identity instead of short-lived access/refresh tokens.
fn continuation_identity(profile: &ResolvedLlmProfile) -> Value {
    json!({
        "connectionId": profile.connection.id,
        "adapterId": profile.connection.adapter_id,
        "credentialKind": profile.connection.credential_kind,
        "credentialRef": profile.connection.credential_ref,
        "accountId": profile.account_id,
        "credentialBinding": profile.api_key.as_ref().map(|key| format!("{:x}", Sha256::digest(key.as_bytes()))),
        "baseUrl": profile.base_url.as_deref().unwrap_or(&profile.connection.base_url).trim_end_matches('/'),
        "kind": profile.kind, "providerFlavor": profile.provider_flavor,
        "model": profile.model, "thinking": profile.thinking,
    })
}

fn continuation_key(profile: &ResolvedLlmProfile) -> String {
    format!(
        "model-context-v2:{:x}",
        Sha256::digest(continuation_identity(profile).to_string().as_bytes())
    )
}

// Input accounting identity is independent of execution leases and credentials.
// Hash only the resolved model/service and input-shaping configuration, not the
// editable profile ID: the same profile can point to a different model later.
fn input_token_calibration_key(profile: &ResolvedLlmProfile) -> String {
    let identity = json!({
        "connectionId": profile.connection.id,
        "adapterId": profile.connection.adapter_id,
        "baseUrl": profile.base_url.as_deref().unwrap_or(&profile.connection.base_url),
        "kind": profile.kind,
        "providerFlavor": profile.provider_flavor,
        "model": profile.model,
        "thinking": profile.thinking,
        "reasoningEffort": profile.reasoning_effort,
        "imageInput": profile.image_input,
        "fileInputMediaTypes": profile.file_input_media_types,
        "hostedWebSearch": profile.hosted_web_search,
    });
    format!(
        "input-token-calibration:{:x}",
        Sha256::digest(identity.to_string().as_bytes())
    )
}

fn selected_profile_id(gui: &GuiState, requested: Option<&str>) -> Result<String, String> {
    let configured_profiles = gui.llm_profiles.usable()?;
    let selected = requested.or_else(|| {
        configured_profiles
            .get("defaultProfileId")
            .and_then(Value::as_str)
    });
    let profile_id = selected.ok_or_else(|| "No default LLM profile configured.".to_string())?;
    if profile_id.is_empty() || profile_id.trim() != profile_id {
        return Err("Invalid LLM profile ID.".to_string());
    }
    Ok(profile_id.to_string())
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct InstanceModelParameters {
    adapter_id: String,
    kind: String,
    provider_flavor: Option<String>,
    context_window_tokens: u64,
    max_output_tokens: u32,
    image_input: bool,
    #[serde(default)]
    file_input_media_types: Vec<String>,
    temperature: Option<f64>,
    hosted_web_search: Option<String>,
}

pub(crate) fn validate_instance_parameters(value: &Value) -> Result<(), String> {
    let parameters: InstanceModelParameters =
        serde_json::from_value(value.clone()).map_err(|error| error.to_string())?;
    if parameters.adapter_id.is_empty()
        || !matches!(
            parameters.kind.as_str(),
            "responses" | "openaiCompatible" | "anthropic" | "ollama"
        )
        || parameters.max_output_tokens == 0
        || parameters.context_window_tokens <= u64::from(parameters.max_output_tokens)
        || parameters
            .hosted_web_search
            .as_deref()
            .is_some_and(|value| value != "web_search")
    {
        return Err("Invalid subagent instance model parameters.".into());
    }
    crate::llm_profiles::validate_file_input_media_types(
        &parameters.kind,
        &parameters.file_input_media_types,
    )?;
    Ok(())
}

fn apply_instance_parameters(
    profile: &mut ResolvedLlmProfile,
    value: &Value,
) -> Result<(), String> {
    validate_instance_parameters(value)?;
    let parameters: InstanceModelParameters =
        serde_json::from_value(value.clone()).map_err(|error| error.to_string())?;
    if profile.connection.adapter_id != parameters.adapter_id
        || profile.kind != parameters.kind
        || profile.provider_flavor != parameters.provider_flavor
    {
        return Err(
            "The subagent model service type changed. The original configuration is unavailable."
                .into(),
        );
    }
    profile.context_window_tokens = Some(parameters.context_window_tokens);
    profile.max_output_tokens = Some(parameters.max_output_tokens);
    profile.image_input = parameters.image_input;
    profile.file_input_media_types = parameters.file_input_media_types;
    profile.temperature = parameters.temperature;
    profile.hosted_web_search = parameters.hosted_web_search;
    Ok(())
}

fn with_reasoning_override(
    mut profile: ResolvedLlmProfile,
    effort: Option<&str>,
) -> Result<ResolvedLlmProfile, String> {
    if let Some(effort) = effort {
        if !matches!(effort, "low" | "medium" | "high" | "xhigh" | "max") {
            return Err("Invalid conversation reasoning effort.".to_string());
        }
        if profile.thinking.as_deref() == Some("disabled") {
            return Err("Reasoning effort cannot be overridden when reasoning is disabled in the current profile.".to_string());
        }
        profile.reasoning_effort = Some(effort.to_string());
    }
    Ok(profile)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn changing_reasoning_effort_retains_the_model_context_and_applies_the_new_budget() {
        let root = tempfile::tempdir().unwrap();
        let mut gui = GuiState::open_at(root.path()).unwrap();
        let mut settings = crate::llm_profiles::fixture_profiles();
        settings["profiles"][0]["reasoningEffort"] = json!("medium");
        gui.llm_profiles = crate::llm_profiles::LlmProfileStore::Ready(settings.clone());
        let first = ProviderRuntimeRegistry::prepare(&gui, None, None).unwrap();
        let next = ProviderRuntimeRegistry::prepare(&gui, None, Some("high")).unwrap();
        assert_eq!(first.snapshot().reasoning_effort.as_deref(), Some("medium"));
        assert_eq!(next.snapshot().reasoning_effort.as_deref(), Some("high"));
        assert_ne!(
            first.snapshot().input_token_calibration_key,
            next.snapshot().input_token_calibration_key
        );
        assert_eq!(
            first.snapshot().continuation_key,
            next.snapshot().continuation_key
        );
        let previous = LegacyModelContext {
            reasoning_effort: Some("medium".into()),
        };
        let mut old = next.clone();
        old.profile.api_key = None;
        assert_eq!(
            previous.key_for(&old),
            "model-context:95c1253632767e1838b89b5607240d2938754d75d460a615a0ad836576618340"
        );
        let legacy = previous.key_for(&old);
        old.profile.account_id = Some("a different account".into());
        assert_ne!(legacy, previous.key_for(&old));
        settings["profiles"][0]["reasoningEffort"] = json!("low");
        gui.llm_profiles = crate::llm_profiles::LlmProfileStore::Ready(settings);
        let edited = ProviderRuntimeRegistry::prepare(&gui, None, None).unwrap();
        assert_eq!(edited.snapshot().reasoning_effort.as_deref(), Some("low"));
        assert_eq!(
            first.snapshot().continuation_key,
            edited.snapshot().continuation_key
        );
    }

    #[test]
    fn native_continuation_identity_tracks_service_account_and_model_not_display_or_budget() {
        let base = configured_profile();
        let key = continuation_key(&base);
        let mut renamed = base.clone();
        renamed.connection.name = "Renamed".into();
        renamed.max_output_tokens = Some(256);
        assert_eq!(key, continuation_key(&renamed));
        for change in 0..8 {
            let mut other = base.clone();
            match change {
                0 => other.model = "other-model".into(),
                1 => other.base_url = Some("https://other.example/v1".into()),
                2 => other.connection.id = "other-connection".into(),
                3 => other.account_id = Some("other-account".into()),
                4 => other.kind = "responses".into(),
                5 => other.connection.credential_ref = Some("local-secret:other".into()),
                6 => other.thinking = Some("disabled".into()),
                _ => other.api_key = Some("fixture-secret-only".into()),
            }
            let changed = continuation_key(&other);
            assert_ne!(key, changed);
            assert!(!changed.contains("fixture-secret-only"));
        }
    }

    #[test]
    fn dormant_instance_preserves_its_native_pdf_capability() {
        let mut profile = configured_profile();
        let mut parameters = json!({"adapterId":"openai", "kind":"openaiCompatible", "providerFlavor":"deepseek",
            "contextWindowTokens":4096, "maxOutputTokens":512, "imageInput":false, "fileInputMediaTypes":["application/pdf"]});
        apply_instance_parameters(&mut profile, &parameters).unwrap();
        assert_eq!(profile.file_input_media_types, vec!["application/pdf"]);
        parameters
            .as_object_mut()
            .unwrap()
            .remove("fileInputMediaTypes");
        apply_instance_parameters(&mut profile, &parameters).unwrap();
        assert!(profile.file_input_media_types.is_empty());
        parameters["kind"] = json!("responses");
        parameters["fileInputMediaTypes"] = json!(["application/pdf"]);
        assert!(validate_instance_parameters(&parameters).is_err());
    }

    fn configured_profile() -> ResolvedLlmProfile {
        ResolvedLlmProfile {
            connection: crate::model_connections::ModelConnection {
                id: "connection:test".into(),
                name: "Test".into(),
                adapter_id: "openai".into(),
                billing_mode: "metered".into(),
                base_url: "https://api.openai.com/v1".into(),
                credential_kind: "apiKey".into(),
                credential_ref: None,
            },
            account_id: None,
            image_input: false,
            file_input_media_types: vec![],
            kind: "openaiCompatible".into(),
            provider_flavor: Some("deepseek".into()),
            base_url: None,
            model: "fixture-model".into(),
            context_window_tokens: Some(4096),
            max_output_tokens: Some(512),
            temperature: None,
            reasoning_effort: Some("max".into()),
            thinking: Some("enabled".into()),
            hosted_web_search: None,
            api_key: None,
        }
    }

    #[test]
    fn only_direct_catalog_routes_get_headroom_above_the_management_target() {
        let mut profile = configured_profile();
        let capacity = |profile: &ResolvedLlmProfile| {
            resolved_context_window(profile, 512_000, 384_000)
                .unwrap()
                .capacity
        };
        profile.model = "deepseek-flash".into();
        profile.connection.adapter_id = "deepseek".into();
        profile.connection.base_url = "https://api.deepseek.com/".into();
        assert_eq!(capacity(&profile), 1_000_000);
        profile.model = "deepseek-v4-pro".into();
        assert_eq!(capacity(&profile), 1_000_000);
        profile.base_url = Some("https://example.test/v1".into());
        assert_eq!(capacity(&profile), 512_000);
        profile.base_url = None;
        profile.model = "other".into();
        assert_eq!(capacity(&profile), 512_000);
        profile.connection.adapter_id = "custom".into();
        profile.model = "deepseek-flash".into();
        assert_eq!(capacity(&profile), 512_000);
    }

    #[test]
    fn stored_codex_targets_survive_binding_and_match_the_settings_capacity() {
        use crate::model_connections::{document, store, summary};
        let root = tempfile::tempdir().unwrap();
        let mut gui = GuiState::open_at(root.path()).unwrap();
        let mut settings = crate::llm_profiles::fixture_profiles();
        settings["connections"][0] = json!({
            "id":"connection:fixture", "name":"Codex", "adapterId":"openai-codex",
            "billingMode":"subscription", "baseUrl":"https://chatgpt.com/backend-api/codex",
            "credentialKind":"oauth", "credentialRef":"local-secret:connection:fixture"
        });
        settings["profiles"][0]["model"] = json!("gpt-6.3-astra");
        settings["profiles"][0]["maxOutputTokens"] = json!(128_000);
        let credential = json!({
            "accessToken":"fixture", "refreshToken":"fixture", "expiresAt":0,
            "accountId":"fixture", "label":"Test"
        });
        for configured in [512_000, 1_000_000] {
            settings["profiles"][0]["contextWindowTokens"] = json!(configured);
            let changes = [("connection:fixture".into(), Some(credential.to_string()))].into();
            store(&mut gui, settings.clone(), Some(changes)).unwrap();
            let binding = capture_binding(&gui, None, None, None).unwrap();
            let snapshot = binding.snapshot();
            let connection = &summary(&gui).unwrap()["connections"][0];
            assert_eq!(connection["contextWindows"]["gpt-6.3-astra"], 872_000);
            assert_eq!(binding.profile().context_window_tokens, Some(872_000));
            assert_eq!(snapshot.context_window_tokens, 872_000);
            assert_eq!(
                snapshot.context_target_tokens,
                (configured < 872_000).then_some(configured)
            );
            assert_eq!(snapshot.minimum_output_tokens, Some(128_000));
            assert_eq!(document(&gui).unwrap(), settings);
        }
    }

    #[test]
    fn codex_and_metered_api_use_their_own_windows_for_the_same_model() {
        let mut profile = configured_profile();
        profile.kind = "responses".into();
        profile.model = "gpt-6.3-astra".into();
        profile.provider_flavor = Some("openai".into());
        profile.connection.adapter_id = "openai-codex".into();
        profile.connection.base_url = "https://chatgpt.com/backend-api/codex".into();
        for configured in [256_000, 512_000, 872_000, 1_000_000] {
            let window = resolved_context_window(&profile, configured, 128_000).unwrap();
            assert_eq!(window.capacity, 872_000);
            assert_eq!(window.target, (configured < 872_000).then_some(configured));
            assert_eq!(window.max_input, None);
        }
        assert!(resolved_context_window(&profile, 1_000_000, 872_000).is_err());
        profile.connection.adapter_id = "openai".into();
        profile.connection.base_url = "https://api.openai.com/v1".into();
        let api = resolved_context_window(&profile, 1_000_000, 128_000).unwrap();
        assert_eq!(api.capacity, 1_050_000);
        assert_eq!(api.target, Some(1_000_000));
        assert_eq!(api.max_input, Some(922_000));
        profile.connection.adapter_id = "custom".into();
        let custom = resolved_context_window(&profile, 1_200_000, 128_000).unwrap();
        assert_eq!(custom.capacity, 1_200_000);
        assert_eq!(custom.max_input, None);
        assert_eq!(custom.target, None);
    }

    #[test]
    fn qwen_input_limit_tracks_thinking_only_on_known_routes() {
        let mut profile = configured_profile();
        profile.connection.adapter_id = "dashscope".into();
        profile.connection.base_url = "https://dashscope.aliyuncs.com/compatible-mode/v1".into();
        profile.model = "qwen4-max".into();
        let limit = |p: &ResolvedLlmProfile| {
            resolved_context_window(p, 1_000_000, 16_000)
                .unwrap()
                .max_input
        };
        assert_eq!(limit(&profile), Some(983_616));
        profile.thinking = Some("disabled".into());
        assert_eq!(limit(&profile), Some(991_808));
        profile.model = "custom".into();
        assert_eq!(limit(&profile), None);
        profile.model = "qwen4-max".into();
        profile.base_url =
            Some("https://dashscope.aliyuncs.com.example.test/compatible-mode/v1".into());
        assert_eq!(limit(&profile), None);
    }

    #[test]
    fn input_token_calibration_key_is_stable_and_excludes_credentials_and_output_settings() {
        let profile = configured_profile();
        let expected = input_token_calibration_key(&profile);
        assert_eq!(expected, input_token_calibration_key(&profile.clone()));
        let mut changed = profile.clone();
        changed.api_key = Some("rotated-secret-not-part-of-calibration".into());
        changed.account_id = Some("another-account".into());
        changed.connection.credential_ref = Some("local-secret:rotated".into());
        changed.connection.name = "Renamed service".into();
        changed.max_output_tokens = Some(1024);
        changed.temperature = Some(0.5);
        assert_eq!(expected, input_token_calibration_key(&changed));
    }

    #[test]
    fn input_token_calibration_key_changes_with_resolved_model_service_and_input_handling() {
        let profile = configured_profile();
        let expected = input_token_calibration_key(&profile);
        let changes: [fn(&mut ResolvedLlmProfile); 9] = [
            |profile| profile.model = "other-model".into(),
            |profile| profile.connection.base_url = "https://other.example/v1".into(),
            |profile| profile.base_url = Some("https://override.example/v1".into()),
            |profile| profile.kind = "responses".into(),
            |profile| profile.provider_flavor = Some("other-provider".into()),
            |profile| profile.reasoning_effort = Some("low".into()),
            |profile| profile.thinking = Some("disabled".into()),
            |profile| profile.image_input = true,
            |profile| profile.file_input_media_types = vec!["application/pdf".into()],
        ];
        for (index, change) in changes.into_iter().enumerate() {
            let mut changed = profile.clone();
            change(&mut changed);
            assert_ne!(
                expected,
                input_token_calibration_key(&changed),
                "change {index}"
            );
        }
    }

    #[test]
    fn dormant_instance_keeps_model_budget_and_capabilities_after_profile_edits() {
        let mut profile = configured_profile();
        profile.context_window_tokens = Some(900000);
        profile.max_output_tokens = Some(50000);
        profile.image_input = true;
        apply_instance_parameters(
            &mut profile,
            &json!({
            "adapterId":"openai","kind":"openaiCompatible","providerFlavor":"deepseek",
                "contextWindowTokens":4096,"maxOutputTokens":512,"imageInput":false,
                "temperature":0.5,"hostedWebSearch":null
            }),
        )
        .unwrap();
        assert_eq!(profile.context_window_tokens, Some(4096));
        assert_eq!(profile.max_output_tokens, Some(512));
        assert!(!profile.image_input);
        assert_eq!(profile.temperature, Some(0.5));
    }

    #[test]
    fn reviewer_binding_is_independent_and_released_with_its_run() {
        let profile = configured_profile();
        let main = ProviderRuntimeBinding {
            snapshot: ProviderRuntimeSnapshot {
                provider_runtime_ref: "provider-runtime:main".into(),
                input_token_calibration_key: Some(input_token_calibration_key(&profile)),
                continuation_key: Some(continuation_key(&profile)),
                profile_id: "profile:main".into(),
                model: profile.model.clone(),
                reasoning_effort: profile.reasoning_effort.clone(),
                reasoning_effort_override: None,
                thinking: profile.thinking.clone(),
                context_window_tokens: 4096,
                context_target_tokens: None,
                max_input_tokens: None,
                minimum_output_tokens: None,
                max_output_tokens: 2048,
                api_surface: "responses",
                hosted_web_search: "web_search",
                file_input_media_types: vec![],
            },
            profile,
            codex_turn_state: Default::default(),
        };
        let reviewer = main.approval_reviewer(Some("low")).unwrap();
        assert_ne!(
            main.snapshot.input_token_calibration_key,
            reviewer.snapshot.input_token_calibration_key
        );
        assert_eq!(
            reviewer.snapshot.input_token_calibration_key,
            Some(input_token_calibration_key(&reviewer.profile))
        );
        let plan_review = reviewer.review_request_context("session:model", "request:plan-review");
        let shell_review = reviewer.review_request_context("session:model", "request:shell-review");
        assert_ne!(plan_review.session_id, shell_review.session_id);
        shell_review
            .turn_state
            .set(reqwest::header::HeaderValue::from_static("shell-only"))
            .unwrap();
        assert!(plan_review.turn_state.get().is_none());
        assert!(reviewer
            .review_request_context("session:model", "request:another-review")
            .turn_state
            .get()
            .is_none());
        let main_context = main.codex_request_context("session:model");
        main_context
            .turn_state
            .set(reqwest::header::HeaderValue::from_static("main-route"))
            .unwrap();
        assert!(reviewer
            .codex_request_context("session:model")
            .turn_state
            .get()
            .is_none());
        assert_ne!(
            reviewer.snapshot.provider_runtime_ref,
            main.snapshot.provider_runtime_ref
        );
        assert_eq!(
            reviewer.snapshot.max_output_tokens,
            main.snapshot.max_output_tokens
        );
        assert_eq!(
            reviewer.profile.max_output_tokens,
            main.profile.max_output_tokens
        );
        assert_eq!(reviewer.snapshot.hosted_web_search, "none");
        assert_eq!(reviewer.profile.hosted_web_search, None);
        assert_eq!(reviewer.profile.reasoning_effort.as_deref(), Some("low"));
        assert_eq!(
            reviewer.snapshot.reasoning_effort_override.as_deref(),
            Some("low")
        );
        assert_eq!(main.profile.reasoning_effort.as_deref(), Some("max"));
        assert_eq!(
            main.approval_reviewer(None)
                .unwrap()
                .profile
                .reasoning_effort
                .as_deref(),
            Some("max")
        );
        assert_eq!(main.snapshot.max_output_tokens, 2048);
        let registry = ProviderRuntimeRegistry::default();
        registry
            .bind("session:model", "run:model", main.clone())
            .unwrap();
        registry
            .bind("session:model", "run:model", reviewer.clone())
            .unwrap();
        for binding in [&main, &reviewer] {
            assert!(registry
                .resolve(
                    "session:model",
                    "run:model",
                    &binding.snapshot.provider_runtime_ref,
                    &binding.snapshot.profile_id,
                    binding.snapshot.reasoning_effort_override.as_deref()
                )
                .is_ok());
        }
        let resumed = registry
            .resolve(
                "session:model",
                "run:model",
                "provider-runtime:main",
                "profile:main",
                None,
            )
            .unwrap();
        assert_eq!(
            resumed
                .codex_request_context("session:model")
                .turn_state
                .get(),
            main_context.turn_state.get()
        );
        assert!(registry
            .resolve(
                "session:model",
                "run:other",
                "provider-runtime:main",
                "profile:main",
                None
            )
            .is_err());
        registry.release("session:model", "run:model").unwrap();
        for binding in [&main, &reviewer] {
            assert!(registry
                .resolve(
                    "session:model",
                    "run:model",
                    &binding.snapshot.provider_runtime_ref,
                    &binding.snapshot.profile_id,
                    binding.snapshot.reasoning_effort_override.as_deref()
                )
                .is_err());
        }
    }

    #[test]
    fn session_override_reaches_the_provider_body_without_mutating_the_profile_or_enabling_thinking(
    ) {
        let configured = configured_profile();
        let effective = with_reasoning_override(configured.clone(), Some("low")).unwrap();
        let body = crate::llm_transport::openai_compatible_request_body(
            &effective,
            &[serde_json::from_value(json!({"role":"user","content":"Inspect source."})).unwrap()],
            &[],
            true,
        );
        assert_eq!(body["reasoning_effort"], "low");
        for effort in ["low", "medium", "high", "xhigh", "max"] {
            let effective = with_reasoning_override(configured.clone(), Some(effort)).unwrap();
            assert_eq!(
                crate::llm_transport::openai_compatible_request_body(&effective, &[], &[], true)
                    ["reasoning_effort"],
                effort
            );
        }
        assert_eq!(configured.reasoning_effort.as_deref(), Some("max"));
        assert_eq!(
            with_reasoning_override(configured.clone(), None)
                .unwrap()
                .reasoning_effort
                .as_deref(),
            Some("max")
        );
        assert!(with_reasoning_override(configured.clone(), Some("invalid")).is_err());
        let mut disabled = configured;
        disabled.thinking = Some("disabled".into());
        assert!(with_reasoning_override(disabled.clone(), Some("low")).is_err());
        assert_eq!(
            with_reasoning_override(disabled, None)
                .unwrap()
                .thinking
                .as_deref(),
            Some("disabled")
        );
    }
}
