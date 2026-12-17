pub(crate) use self::auxiliary::{
    generate_auxiliary_text, generate_conversation_title, probe_llm_profile_stream,
};
use self::openai_messages::responses_request_body;
pub(crate) use self::openai_messages::{
    openai_compatible_request_body, valid_responses_hosted_search_item,
};
pub(crate) use self::streaming::local_agent_provider_stream_response;
use self::streaming::read_provider_http_failure;
mod auxiliary;
mod openai_messages;
mod streaming;
use crate::local_agent_api::{
    LocalProviderHostedTool, LocalProviderMessage, LocalProviderToolCall,
};
use crate::prelude::*;
use crate::*;
use axum::body::Body;
use bytes::Bytes;
use std::convert::Infallible;

const LLM_PROFILE_PROBE_TIMEOUT: Duration = Duration::from_secs(60);
const PROVIDER_REQUEST_LIMIT: usize = 96 * 1024 * 1024;
const PROVIDER_ENVELOPE_LIMIT: usize = 1024 * 1024;
const PROVIDER_ERROR_BODY_LIMIT: usize = 16 * 1024;
const PROVIDER_ERROR_MESSAGE_LIMIT: usize = 512;

#[derive(Clone)]
pub(crate) struct ResolvedLlmProfile {
    pub(crate) connection: crate::model_connections::ModelConnection,
    pub(crate) account_id: Option<String>,
    pub(crate) kind: String,
    pub(crate) provider_flavor: Option<String>,
    pub(crate) base_url: Option<String>,
    pub(crate) model: String,
    pub(crate) image_input: bool,
    pub(crate) file_input_media_types: Vec<String>,
    pub(crate) context_window_tokens: Option<u64>,
    pub(crate) max_output_tokens: Option<u32>,
    pub(crate) temperature: Option<f64>,
    pub(crate) reasoning_effort: Option<String>,
    pub(crate) thinking: Option<String>,
    pub(crate) hosted_web_search: Option<String>,
    pub(crate) api_key: Option<String>,
}

impl std::fmt::Debug for ResolvedLlmProfile {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ResolvedLlmProfile")
            .field("connection", &self.connection.id)
            .field("kind", &self.kind)
            .field("model", &self.model)
            .finish_non_exhaustive()
    }
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct LlmToolDefinition {
    pub(crate) name: String,
    pub(crate) description: String,
    pub(crate) input_schema: Value,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct StructuredResponseFormat {
    pub(crate) name: String,
    pub(crate) schema: Value,
}

// Transport identity is kept out of model messages; supported adapters use Session cache affinity.
#[derive(Debug, Clone)]
pub(crate) struct ProviderRequestContext {
    pub(crate) session_id: String,
    pub(crate) purpose: String,
}

pub(crate) struct ProviderRequestInput {
    pub(crate) request_context: Option<ProviderRequestContext>,
    pub(crate) answer_only: bool,
    pub(crate) response_format: Option<StructuredResponseFormat>,
    pub(crate) messages: Vec<LocalProviderMessage>,
    pub(crate) tools: Vec<LlmToolDefinition>,
    pub(crate) hosted_tools: Vec<LocalProviderHostedTool>,
}

#[derive(Debug, Clone)]
pub(crate) struct LlmToolCall {
    pub(crate) id: String,
    pub(crate) name: String,
    pub(crate) arguments: Value,
    pub(crate) thought_signature: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct LlmChatOutput {
    pub(crate) content: String,
    pub(crate) reasoning: Option<String>,
    pub(crate) reasoning_signature: Option<String>,
    pub(crate) provider_replay: Option<crate::llm_protocol::ProviderNativeReplay>,
    pub(crate) tool_calls: Vec<LlmToolCall>,
    pub(crate) hosted_web_search_calls: Vec<Value>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ProviderThinkingCompatibility {
    DeepSeek,
    Glm,
    Moonshot,
    DashScopeQwen,
    Generic,
}

pub(crate) fn llm_secret_store_is_current(store: &Value) -> bool {
    store.as_object().is_some_and(|store| {
        store.iter().all(|(key, value)| {
            !key.is_empty()
                && key.len() <= 128
                && key.trim() == key
                && !key.chars().any(char::is_control)
                && value
                    .as_str()
                    .is_some_and(|secret| !secret.trim().is_empty())
        })
    })
}

pub(crate) fn resolve_llm_profile(
    gui: &GuiState,
    profile_id: Option<&str>,
) -> Result<ResolvedLlmProfile, String> {
    let configured_profiles = gui.llm_profiles.usable()?;
    let selected_id = profile_id.or_else(|| {
        configured_profiles
            .get("defaultProfileId")
            .and_then(Value::as_str)
    });
    let profiles = configured_profiles
        .get("profiles")
        .and_then(Value::as_array)
        .ok_or_else(|| "LLM profile list not found.".to_string())?;
    let profile = match selected_id {
        Some(id) => profiles
            .iter()
            .find(|profile| profile.get("id").and_then(Value::as_str) == Some(id))
            .ok_or_else(|| format!("LLM profile not found: {id}"))?,
        None => return Err("No default LLM profile configured.".to_string()),
    };
    if !llm_profile_value_is_enabled(profile) {
        return Err("Selected LLM profile is disabled or invalid.".to_string());
    }
    let context_window_tokens = profile
        .get("contextWindowTokens")
        .and_then(Value::as_u64)
        .filter(|value| *value > 0)
        .ok_or_else(|| "LLM profile requires positive contextWindowTokens.".to_string())?;
    let max_output_tokens = profile
        .get("maxOutputTokens")
        .and_then(token_limit_u32)
        .filter(|value| *value > 0)
        .ok_or_else(|| "LLM profile requires positive maxOutputTokens.".to_string())?;
    if u64::from(max_output_tokens) >= context_window_tokens {
        return Err(
            "LLM profile maxOutputTokens must be less than contextWindowTokens.".to_string(),
        );
    }
    let connection = crate::model_connections::connection(
        gui,
        profile["connectionId"]
            .as_str()
            .expect("validated connection ID"),
    )?;
    let secret = if connection.credential_kind == "none" {
        None
    } else {
        crate::model_connections::read_secret(gui, &connection)?
    };
    if connection.credential_kind != "none"
        && connection.credential_ref.is_some()
        && secret.is_none()
    {
        return Err("Local connection credential missing.".into());
    }
    let (api_key, account_id) = if connection.credential_kind == "oauth" {
        let credential = crate::model_auth::decode_credential(
            &secret.ok_or("Sign in to use the subscription.")?,
        )?;
        (None, Some(credential.account_id))
    } else if connection.credential_kind == "none" {
        (None, None)
    } else {
        (
            secret.or_else(|| {
                std::env::var("ACHBIT_LLM_API_KEY")
                    .ok()
                    .filter(|s| !s.trim().is_empty())
            }),
            None,
        )
    };
    Ok(ResolvedLlmProfile {
        file_input_media_types: crate::llm_profiles::resolve_file_input_media_types(
            profile["kind"].as_str().expect("validated profile kind"),
            profile.get("fileInputMediaTypes"),
        )?,
        image_input: profile
            .get("imageInput")
            .and_then(Value::as_bool)
            .unwrap_or_else(|| {
                crate::model_connections::adapter_descriptors()
                    .as_array()
                    .unwrap()
                    .iter()
                    .find(|adapter| adapter["id"] == connection.adapter_id)
                    .and_then(|adapter| adapter["models"].as_array())
                    .and_then(|models| {
                        models
                            .iter()
                            .find(|model| model["model"] == profile["model"])
                    })
                    .is_some_and(|model| model["imageInput"] == true)
            }),
        base_url: Some(connection.base_url.clone()),
        connection,
        account_id,
        kind: profile
            .get("kind")
            .and_then(Value::as_str)
            .expect("validated profile kind")
            .to_string(),
        provider_flavor: profile
            .get("providerFlavor")
            .and_then(Value::as_str)
            .map(str::to_string),
        model: profile
            .get("model")
            .and_then(Value::as_str)
            .expect("validated profile model")
            .to_string(),
        context_window_tokens: Some(context_window_tokens),
        max_output_tokens: Some(max_output_tokens),
        temperature: profile.get("temperature").and_then(Value::as_f64),
        reasoning_effort: profile
            .get("reasoningEffort")
            .and_then(Value::as_str)
            .map(str::to_string),
        thinking: profile
            .get("thinking")
            .and_then(Value::as_str)
            .map(str::to_string),
        hosted_web_search: profile
            .get("hostedWebSearch")
            .and_then(Value::as_str)
            .map(str::to_string),
        api_key,
    })
}

#[derive(Debug, Clone)]
pub(crate) struct LlmStreamProbeResult {
    pub(crate) provider_kind: &'static str,
    pub(crate) terminal_signal: &'static str,
    pub(crate) finish_reason: Option<String>,
    pub(crate) reasoning_present: bool,
    pub(crate) response_present: bool,
}

#[derive(Debug, Clone)]
pub(crate) struct ProviderTransportError {
    pub(crate) code: &'static str,
    pub(crate) http_status: Option<u16>,
    message: Option<String>,
}

impl ProviderTransportError {
    fn new(code: &'static str) -> Self {
        Self {
            code,
            http_status: None,
            message: None,
        }
    }

    pub(crate) fn message(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            http_status: None,
            message: Some(message.into()),
        }
    }

    fn http(status: u16) -> Self {
        Self {
            code: "provider_http_status_failed",
            http_status: Some(status),
            message: None,
        }
    }

    fn network(error: reqwest::Error, phase: &str, secret: Option<&str>) -> Self {
        let failure = crate::provider_transport::network_failure(error, phase, secret);
        let causes = failure["diagnostics"]["causes"]
            .as_array()
            .expect("network_failure supplies a cause array")
            .iter()
            .map(|cause| {
                cause["message"]
                    .as_str()
                    .expect("network_failure supplies cause messages")
            })
            .collect::<Vec<_>>()
            .join("\n");
        let code = "provider_transport_failed";
        Self::message(
            code,
            format!("{} [{phase}]\n{causes}", Self::new(code).safe_message()),
        )
    }

    pub(crate) fn safe_message(&self) -> String {
        if let Some(message) = &self.message {
            return message.clone();
        }
        match self.code {
            "provider_kind_unsupported" => "Unsupported provider type.",
            "provider_api_key_missing" => "Missing API key for the current provider profile.",
            "provider_request_too_large" => "Provider request exceeds local transport limit.",
            "provider_envelope_invalid" => {
                "Provider request body does not match the closed schema."
            }
            "provider_hosted_tool_unsupported" => {
                "This provider API surface does not support hosted tools."
            }
            "provider_hosted_tool_invalid" => "Invalid provider hosted tool contract.",
            "provider_envelope_too_large" => "Provider stream event exceeds structural limit.",
            "provider_probe_timeout" => "Provider probe timed out.",
            "provider_http_status_failed" => "Provider returned an unsuccessful HTTP status.",
            "provider_transport_failed" => "Provider connection failed.",
            _ => "Provider stream ended abnormally.",
        }
        .to_string()
    }
}

#[derive(Debug)]
struct PreparedProviderRequest {
    kind: ProviderStreamKind,
    body: Vec<u8>,
    hosted_web_search_enabled: bool,
    request_context: Option<ProviderRequestContext>,
    codex: Option<crate::provider_transport::CodexRequestContext>,
}

fn prepare_provider_request(
    profile: &ResolvedLlmProfile,
    envelope: &ProviderRequestInput,
    codex: Option<&crate::provider_transport::CodexRequestContext>,
) -> Result<PreparedProviderRequest, ProviderTransportError> {
    let kind = ProviderStreamKind::from_profile_kind(&profile.kind)
        .ok_or_else(|| ProviderTransportError::new("provider_kind_unsupported"))?;
    let messages = envelope.messages.as_slice();
    if kind != ProviderStreamKind::Anthropic
        && messages
            .iter()
            .any(|message| message.provider_replay.is_some())
    {
        return Err(ProviderTransportError::message(
            "provider_native_replay_source_mismatch",
            "Native Anthropic replay cannot be sent over another protocol.",
        ));
    }
    let tools = envelope.tools.as_slice();
    let hosted_tools = envelope.hosted_tools.as_slice();
    if profile.thinking.as_deref() != Some("disabled")
        && crate::llm_protocol::qwen_chat_efforts(profile).is_some_and(|efforts| {
            profile
                .reasoning_effort
                .as_deref()
                .is_some_and(|effort| !efforts.contains(&effort))
        })
    {
        return Err(ProviderTransportError::message(
            "provider_reasoning_effort_unsupported",
            "This Qwen model does not support the selected reasoning effort.",
        ));
    }
    if let Some(efforts) = crate::llm_protocol::gemini_chat_efforts(profile) {
        if profile.thinking.as_deref() == Some("disabled") {
            return Err(ProviderTransportError::message(
                "provider_thinking_disable_unsupported",
                "Gemini 4 requires reasoning.",
            ));
        }
        if profile
            .reasoning_effort
            .as_ref()
            .is_some_and(|effort| !efforts.contains(effort))
        {
            return Err(ProviderTransportError::message(
                "provider_reasoning_effort_unsupported",
                "This Gemini 4 model does not support the selected reasoning effort.",
            ));
        }
    }
    if uses_responses_for_tools(profile) {
        if profile.thinking.as_deref() == Some("disabled") {
            return Err(ProviderTransportError::message(
                "provider_thinking_disable_unsupported",
                "This GPT model requires reasoning.",
            ));
        }
        if kind == ProviderStreamKind::OpenAiCompatible && !tools.is_empty() {
            return Err(ProviderTransportError::message(
                "provider_tool_protocol_unsupported",
                "This GPT model requires the Responses protocol for tool calls.",
            ));
        }
    }
    if messages
        .iter()
        .any(|message| !message.files.is_empty() || !message.file_data.is_empty())
    {
        if kind != ProviderStreamKind::OpenAiCompatible {
            return Err(ProviderTransportError::message(
                "provider_file_input_unsupported",
                "The current protocol does not support native file input.",
            ));
        }
        for message in messages {
            if message.files.len() != message.file_data.len() {
                return Err(ProviderTransportError::message(
                    "provider_file_input_unresolved",
                    "Host has not read the native file input.",
                ));
            }
            if message
                .file_data
                .iter()
                .any(|file| !profile.file_input_media_types.contains(&file.media_type))
            {
                return Err(ProviderTransportError::message(
                    "provider_file_input_unsupported",
                    "The current model does not declare this native file input type.",
                ));
            }
        }
    }
    if !hosted_tools.is_empty() && kind != ProviderStreamKind::Responses {
        return Err(ProviderTransportError::new(
            "provider_hosted_tool_unsupported",
        ));
    }
    let mut provider_body = match kind {
        ProviderStreamKind::OpenAiCompatible => {
            openai_compatible_request_body(profile, messages, &tools, true)
        }
        ProviderStreamKind::Responses => {
            responses_request_body(profile, messages, &tools, &hosted_tools, true)?
        }
        ProviderStreamKind::Anthropic => anthropic_stream_request_body(profile, messages, &tools)?,
        ProviderStreamKind::Ollama => ollama_stream_request_body(profile, messages, &tools)?,
    };
    if kind == ProviderStreamKind::Responses
        && crate::llm_protocol::ResponsesPolicy::resolve(profile).stateless_metadata
    {
        if let Some(context) = &envelope.request_context {
            provider_body["prompt_cache_key"] = json!(context.session_id);
        }
    }
    if let Some(format) = &envelope.response_format {
        let schema = &format.schema;
        match kind {
            ProviderStreamKind::Responses => {
                provider_body["text"]["format"] = json!({"type": "json_schema", "name": format.name, "schema": schema, "strict": true});
            }
            ProviderStreamKind::OpenAiCompatible => {
                provider_body["response_format"] = json!({"type": "json_schema", "json_schema": {"name": format.name, "schema": schema, "strict": true}});
            }
            ProviderStreamKind::Anthropic => {
                provider_body["output_config"]["format"] =
                    json!({"type": "json_schema", "schema": schema});
            }
            ProviderStreamKind::Ollama => {
                provider_body["format"] = schema.clone();
            }
        }
    }
    if envelope.answer_only && (!tools.is_empty() || !hosted_tools.is_empty()) {
        // Admission permits definitions in answer-only requests only for compaction.
        // DeepSeek Responses changes input rendering with tool_choice:none.
        // Keep function-only summaries aligned with normal turns; Session's text
        // consumer rejects any emitted call without executing it. Hosted tools
        // still require provider-side prohibition to prevent remote execution.
        let deepseek_summary = profile.connection.adapter_id == "deepseek"
            && kind == ProviderStreamKind::Responses
            && hosted_tools.is_empty();
        if !deepseek_summary {
            provider_body["tool_choice"] = match kind {
                ProviderStreamKind::OpenAiCompatible | ProviderStreamKind::Responses => {
                    json!("none")
                }
                ProviderStreamKind::Anthropic => json!({"type": "none"}),
                ProviderStreamKind::Ollama => {
                    return Err(ProviderTransportError::message(
                        "provider_tool_choice_unsupported",
                        "Ollama cannot disable tool calls while retaining tool definitions.",
                    ))
                }
            };
        }
    }
    let codex = if profile.connection.adapter_id == "openai-codex" {
        let context =
            codex.ok_or_else(|| ProviderTransportError::new("provider_codex_context_missing"))?;
        provider_body["prompt_cache_key"] = json!(context.session_id);
        Some(context.clone())
    } else {
        None
    };
    let body = serde_json::to_vec(&provider_body).map_err(|error| {
        ProviderTransportError::message(
            "provider_request_encode_failed",
            format!("Cannot encode provider request: {error}"),
        )
    })?;
    if body.len() > PROVIDER_REQUEST_LIMIT {
        return Err(ProviderTransportError::new("provider_request_too_large"));
    }
    Ok(PreparedProviderRequest {
        kind,
        body,
        hosted_web_search_enabled: !envelope.answer_only && !hosted_tools.is_empty(),
        request_context: if kind == ProviderStreamKind::OpenAiCompatible && codex.is_none() {
            envelope.request_context.clone()
        } else {
            None
        },
        codex,
    })
}

fn provider_request_url(profile: &ResolvedLlmProfile, kind: ProviderStreamKind) -> String {
    if profile.connection.adapter_id == "openai-codex" {
        return format!(
            "{}/responses",
            profile.connection.base_url.trim_end_matches('/')
        );
    }
    match kind {
        ProviderStreamKind::OpenAiCompatible => normalize_openai_base_url(profile),
        ProviderStreamKind::Responses => normalize_responses_base_url(profile),
        ProviderStreamKind::Anthropic => normalize_anthropic_base_url(profile),
        ProviderStreamKind::Ollama => normalize_ollama_base_url(profile),
    }
}

fn build_provider_request(
    client: &reqwest::Client,
    profile: &ResolvedLlmProfile,
    prepared: &PreparedProviderRequest,
) -> Result<reqwest::RequestBuilder, ProviderTransportError> {
    let url = provider_request_url(profile, prepared.kind);
    let mut request = client
        .post(url)
        .header(reqwest::header::CONTENT_TYPE, "application/json")
        .body(prepared.body.clone());
    match prepared.kind {
        ProviderStreamKind::OpenAiCompatible | ProviderStreamKind::Responses => {
            let key = profile
                .api_key
                .as_deref()
                .ok_or_else(|| ProviderTransportError::new("provider_api_key_missing"))?;
            request = request.bearer_auth(key);
        }
        ProviderStreamKind::Anthropic => {
            let key = profile
                .api_key
                .as_deref()
                .ok_or_else(|| ProviderTransportError::new("provider_api_key_missing"))?;
            request = request
                .header("x-api-key", key)
                .header("anthropic-version", "2023-06-01");
        }
        ProviderStreamKind::Ollama => {}
    }
    if profile.connection.adapter_id == "openai-codex" {
        request = request
            .header(
                "ChatGPT-Account-Id",
                profile
                    .account_id
                    .as_deref()
                    .ok_or_else(|| ProviderTransportError::new("provider_account_missing"))?,
            )
            .header("originator", "achbit")
            .header("User-Agent", concat!("Achbit/", env!("CARGO_PKG_VERSION")))
            .header("OpenAI-Beta", "responses=experimental")
            .header("Accept", "text/event-stream");
    }
    if let Some(context) = &prepared.request_context {
        request = request
            .header("x-achbit-session-id", &context.session_id)
            .header("x-achbit-request-purpose", &context.purpose);
    }
    if let Some(context) = &prepared.codex {
        // ChatGPT uses session-id for affinity; the body key alone is insufficient.
        request = request.header("session-id", &context.session_id);
        if let Some(token) = context.turn_state.get() {
            request = request.header("x-codex-turn-state", token.clone());
        }
    }
    Ok(request)
}

struct ProviderEnvelopeFramer {
    kind: ProviderStreamKind,
    buffer: Vec<u8>,
}

impl ProviderEnvelopeFramer {
    fn new(kind: ProviderStreamKind) -> Self {
        Self {
            kind,
            buffer: Vec::new(),
        }
    }

    fn push(&mut self, chunk: &[u8]) -> Result<Vec<Vec<u8>>, ProviderTransportError> {
        self.buffer.extend_from_slice(chunk);
        let mut payloads = Vec::new();
        match self.kind {
            ProviderStreamKind::OpenAiCompatible
            | ProviderStreamKind::Responses
            | ProviderStreamKind::Anthropic => {
                while let Some((end, delimiter)) = sse_boundary(&self.buffer) {
                    let raw = self.buffer.drain(..end + delimiter).collect::<Vec<_>>();
                    ensure_envelope_size(&raw)?;
                    if let Some(payload) = sse_payload(&raw)? {
                        payloads.push(payload);
                    }
                }
            }
            ProviderStreamKind::Ollama => {
                while let Some(index) = self.buffer.iter().position(|byte| *byte == b'\n') {
                    let raw = self.buffer.drain(..=index).collect::<Vec<_>>();
                    ensure_envelope_size(&raw)?;
                    if let Some(payload) = trimmed_payload(&raw) {
                        payloads.push(payload);
                    }
                }
            }
        }
        if self.buffer.len() > PROVIDER_ENVELOPE_LIMIT {
            return Err(ProviderTransportError::new("provider_envelope_too_large"));
        }
        Ok(payloads)
    }

    fn finish(&mut self) -> Result<Vec<Vec<u8>>, ProviderTransportError> {
        if self.buffer.iter().all(u8::is_ascii_whitespace) {
            self.buffer.clear();
            return Ok(Vec::new());
        }
        if self.kind != ProviderStreamKind::Ollama {
            return Err(ProviderTransportError::new("provider_stream_incomplete"));
        }
        let raw = std::mem::take(&mut self.buffer);
        ensure_envelope_size(&raw)?;
        Ok(trimmed_payload(&raw).into_iter().collect())
    }
}

fn ensure_envelope_size(raw: &[u8]) -> Result<(), ProviderTransportError> {
    if raw.len() > PROVIDER_ENVELOPE_LIMIT {
        Err(ProviderTransportError::new("provider_envelope_too_large"))
    } else {
        Ok(())
    }
}

fn sse_boundary(buffer: &[u8]) -> Option<(usize, usize)> {
    let crlf = buffer
        .windows(4)
        .position(|window| window == b"\r\n\r\n")
        .map(|index| (index, 4));
    let lf = buffer
        .windows(2)
        .position(|window| window == b"\n\n")
        .map(|index| (index, 2));
    match (crlf, lf) {
        (Some(left), Some(right)) => Some(if left.0 <= right.0 { left } else { right }),
        (Some(value), None) | (None, Some(value)) => Some(value),
        (None, None) => None,
    }
}

fn sse_payload(raw: &[u8]) -> Result<Option<Vec<u8>>, ProviderTransportError> {
    let text = std::str::from_utf8(raw).map_err(|error| {
        ProviderTransportError::message(
            "provider_stream_utf8_invalid",
            format!("Provider SSE is not UTF-8: {error}"),
        )
    })?;
    let mut data = Vec::new();
    for line in text.lines() {
        if let Some(value) = line.trim_end_matches('\r').strip_prefix("data:") {
            if !data.is_empty() {
                data.push(b'\n');
            }
            data.extend_from_slice(value.trim_start().as_bytes());
        }
    }
    Ok((!data.is_empty()).then_some(data))
}

fn trimmed_payload(raw: &[u8]) -> Option<Vec<u8>> {
    let start = raw.iter().position(|byte| !byte.is_ascii_whitespace())?;
    let end = raw
        .iter()
        .rposition(|byte| !byte.is_ascii_whitespace())
        .map(|index| index + 1)?;
    Some(raw[start..end].to_vec())
}

fn token_limit_u32(value: &Value) -> Option<u32> {
    value
        .as_u64()
        .and_then(|raw| u32::try_from(raw).ok())
        .filter(|value| *value > 0)
}

fn normalize_openai_base_url(profile: &ResolvedLlmProfile) -> String {
    let base = profile
        .base_url
        .as_deref()
        .unwrap_or("https://api.openai.com/v1")
        .trim_end_matches('/');
    if base.ends_with("/chat/completions") {
        base.to_string()
    } else {
        format!("{base}/chat/completions")
    }
}

fn normalize_responses_base_url(profile: &ResolvedLlmProfile) -> String {
    let base = profile
        .base_url
        .as_deref()
        .unwrap_or("https://api.openai.com/v1")
        .trim_end_matches('/');
    if base.ends_with("/responses") {
        base.to_string()
    } else {
        format!("{base}/responses")
    }
}

pub(crate) fn normalize_anthropic_base_url(profile: &ResolvedLlmProfile) -> String {
    let base = profile
        .base_url
        .as_deref()
        .unwrap_or("https://api.anthropic.com")
        .trim_end_matches('/');
    if base.ends_with("/messages") {
        base.to_string()
    } else if base.ends_with("/v1") {
        format!("{base}/messages")
    } else {
        format!("{base}/v1/messages")
    }
}

pub(crate) fn normalize_ollama_base_url(profile: &ResolvedLlmProfile) -> String {
    let base = profile
        .base_url
        .as_deref()
        .unwrap_or("http://127.0.0.1:11434")
        .trim_end_matches('/');
    if base.ends_with("/api/chat") {
        base.to_string()
    } else {
        format!("{base}/api/chat")
    }
}

fn kimi_supports_reasoning_effort(model: &str) -> bool {
    model.starts_with("kimi-k3")
        || matches!(
            model,
            "k3" | "k3-256k" | "k3.1-pro" | "k3.1-pro-highspeed" | "kimi-for-coding"
        )
}

fn is_openai_gpt6(profile: &ResolvedLlmProfile) -> bool {
    profile.provider_flavor.as_deref().unwrap_or("openai") == "openai"
        && profile.model.starts_with("gpt-6")
}

fn uses_responses_for_tools(profile: &ResolvedLlmProfile) -> bool {
    profile.provider_flavor.as_deref().unwrap_or("openai") == "openai"
        && matches!(
            profile.model.as_str(),
            "gpt-6.3-astra" | "gpt-6.2-astra" | "gpt-6.2-sol"
        )
}

fn openai_reasoning_enabled(profile: &ResolvedLlmProfile) -> bool {
    is_openai_gpt6(profile)
        && profile.thinking.as_deref() != Some("disabled")
        && profile.reasoning_effort.as_deref() != Some("none")
}

fn model_requires_thinking(profile: &ResolvedLlmProfile) -> bool {
    if uses_responses_for_tools(profile) || crate::llm_protocol::thinking_required(profile) {
        return true;
    }
    match profile.provider_flavor.as_deref() {
        Some("zhipu") => matches!(
            profile.model.as_str(),
            "glm-5.4" | "glm-5.3" | "glm-5.3-flash" | "glm-5.3-flashx"
        ),
        Some("moonshot") => {
            profile.model.starts_with("kimi-k3")
                || matches!(profile.model.as_str(), "k3.1-pro" | "k3.1-pro-highspeed")
        }
        _ => matches!(
            profile.model.as_str(),
            "gpt-6-astra" | "gpt-6.1-sol" | "MiniMax-M4" | "MiniMax-M3.1-Flash"
        ),
    }
}

fn provider_thinking_compatibility(profile: &ResolvedLlmProfile) -> ProviderThinkingCompatibility {
    if crate::llm_protocol::qwen_chat_efforts(profile).is_some() {
        return ProviderThinkingCompatibility::DashScopeQwen;
    }
    match profile.provider_flavor.as_deref() {
        Some("deepseek") => ProviderThinkingCompatibility::DeepSeek,
        Some("zhipu") => ProviderThinkingCompatibility::Glm,
        Some("moonshot") => ProviderThinkingCompatibility::Moonshot,
        _ => ProviderThinkingCompatibility::Generic,
    }
}

pub(crate) fn split_system_messages(
    messages: &[LocalProviderMessage],
) -> (String, Vec<&LocalProviderMessage>) {
    let mut system = Vec::new();
    let mut chat = Vec::new();
    for message in messages {
        if message.role == "system" {
            system.push(message.content.as_str());
        } else {
            chat.push(message);
        }
    }
    (system.join("\n\n"), chat)
}

#[cfg(test)]
mod tests;
