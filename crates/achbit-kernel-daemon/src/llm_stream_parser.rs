use crate::llm_transport::{valid_responses_hosted_search_item, LlmChatOutput, LlmToolCall};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ProviderStreamKind {
    OpenAiCompatible,
    Responses,
    Anthropic,
    Ollama,
}

impl ProviderStreamKind {
    pub(crate) fn from_profile_kind(value: &str) -> Option<Self> {
        match value {
            "openaiCompatible" => Some(Self::OpenAiCompatible),
            "responses" => Some(Self::Responses),
            "anthropic" => Some(Self::Anthropic),
            "ollama" => Some(Self::Ollama),
            _ => None,
        }
    }

    pub(crate) fn wire_name(self) -> &'static str {
        match self {
            Self::OpenAiCompatible => "openaiCompatible",
            Self::Responses => "responses",
            Self::Anthropic => "anthropic",
            Self::Ollama => "ollama",
        }
    }

    pub(crate) fn terminal_signal(self) -> &'static str {
        match self {
            Self::OpenAiCompatible => "[DONE]",
            Self::Responses => "response.completed",
            Self::Anthropic => "message_stop",
            Self::Ollama => "done=true",
        }
    }
}

#[derive(Debug, Clone)]
pub(crate) struct ProviderStreamError {
    pub(crate) code: &'static str,
    pub(crate) message: String,
    reported_error: Option<Value>,
}

impl ProviderStreamError {
    fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            reported_error: None,
        }
    }

    fn reported(code: &'static str, error: &Value) -> Self {
        let message = error
            .get("message")
            .and_then(Value::as_str)
            .or_else(|| error.as_str())
            .filter(|message| !message.trim().is_empty())
            .map(str::to_owned)
            .unwrap_or_else(|| error.to_string());
        Self {
            code,
            message,
            reported_error: Some(error.clone()),
        }
    }

    pub(crate) fn into_failure(
        self,
        secret: Option<&str>,
        response_advice: Option<&crate::provider_transport::RetryAdvice>,
    ) -> Value {
        match self.reported_error {
            Some(error) => crate::provider_transport::upstream_failure(
                self.code,
                &self.message,
                &error,
                response_advice,
                secret,
            ),
            None => {
                json!({"code":self.code, "message":crate::provider_transport::safe_detail(&self.message, secret)})
            }
        }
    }
}

#[derive(Debug, Clone)]
pub(crate) struct ProviderEmission {
    pub(crate) event: Value,
}

#[derive(Debug, Clone)]
pub(crate) struct ProviderCompletion {
    pub(crate) provider_kind: ProviderStreamKind,
    pub(crate) finish_reason: Option<String>,
    pub(crate) usage: Option<ProviderUsage>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ProviderUsage {
    /// Total input, including cache reads and writes exactly once.
    pub(crate) input_tokens: u64,
    pub(crate) output_tokens: u64,
    /// Provider-reported subset of output; absence is unknown, never zero.
    pub(crate) reasoning_output_tokens: Option<u64>,
    pub(crate) cache_read_input_tokens: Option<u64>,
    pub(crate) cache_miss_input_tokens: Option<u64>,
}

#[derive(Debug, Clone)]
pub(crate) struct ProviderStreamResult {
    pub(crate) output: LlmChatOutput,
    pub(crate) completion: ProviderCompletion,
}

#[derive(Debug, Clone, Default)]
struct ToolBuffer {
    id: Option<String>,
    name: Option<String>,
    arguments: String,
    complete_arguments: Option<Value>,
    emitted_arguments: usize,
    emitted_identity: bool,
    thought_signature: Option<String>,
}

fn emit_tool_arguments(
    index: i64,
    buffer: &mut ToolBuffer,
    native: bool,
    emissions: &mut Vec<ProviderEmission>,
) {
    let (Some(id), Some(name)) = (&buffer.id, &buffer.name) else {
        return;
    };
    if buffer.emitted_identity && buffer.emitted_arguments == buffer.arguments.len() {
        return;
    }
    let mut event = json!({ "type": "tool_call_delta", "callIndex": index,
        "callId": id, "name": name, "argumentsDelta": &buffer.arguments[buffer.emitted_arguments..] });
    if native {
        event["outputIndex"] = json!(index);
    }
    buffer.emitted_identity = true;
    buffer.emitted_arguments = buffer.arguments.len();
    emissions.push(ProviderEmission { event });
}

#[derive(Debug, Clone)]
pub(crate) struct ProviderStreamAccumulator {
    kind: ProviderStreamKind,
    content: String,
    reasoning: String,
    anthropic_content: BTreeMap<i64, Value>,
    anthropic_stopped: BTreeSet<i64>,
    tool_calls: BTreeMap<i64, ToolBuffer>,
    hosted_web_search_calls: Vec<Value>,
    responses_output_items: BTreeMap<i64, Value>,
    responses_emitted_output_indexes: BTreeSet<i64>,
    responses_text_by_index: BTreeMap<i64, String>,
    responses_reasoning_by_index: BTreeMap<i64, String>,
    finish_reason: Option<String>,
    input_tokens: Option<u64>,
    output_tokens: Option<u64>,
    reasoning_output_tokens: Option<u64>,
    cache_read_input_tokens: Option<u64>,
    cache_miss_input_tokens: Option<u64>,
    cache_creation_input_tokens: Option<u64>,
    actual_model: Option<String>,
    service_tier: Option<String>,
    source_done: bool,
}

impl ProviderStreamAccumulator {
    pub(crate) fn new(kind: ProviderStreamKind) -> Self {
        Self {
            kind,
            content: String::new(),
            reasoning: String::new(),
            anthropic_content: BTreeMap::new(),
            anthropic_stopped: BTreeSet::new(),
            tool_calls: BTreeMap::new(),
            hosted_web_search_calls: Vec::new(),
            responses_output_items: BTreeMap::new(),
            responses_emitted_output_indexes: BTreeSet::new(),
            responses_text_by_index: BTreeMap::new(),
            responses_reasoning_by_index: BTreeMap::new(),
            finish_reason: None,
            input_tokens: None,
            output_tokens: None,
            reasoning_output_tokens: None,
            cache_read_input_tokens: None,
            cache_miss_input_tokens: None,
            cache_creation_input_tokens: None,
            actual_model: None,
            service_tier: None,
            source_done: false,
        }
    }

    pub(crate) fn source_done(&self) -> bool {
        self.source_done
    }

    pub(crate) fn ingest_payload(
        &mut self,
        payload: &[u8],
    ) -> Result<Vec<ProviderEmission>, ProviderStreamError> {
        if self.source_done {
            return Err(ProviderStreamError::new(
                "provider_stream_data_after_terminal",
                "Provider sent data after the completion marker.",
            ));
        }
        let text = std::str::from_utf8(payload).map_err(|error| {
            ProviderStreamError::new(
                "provider_stream_utf8_invalid",
                format!("Provider stream is not UTF-8: {error}"),
            )
        })?;
        match self.kind {
            ProviderStreamKind::OpenAiCompatible => self.ingest_openai(text),
            ProviderStreamKind::Responses => self.ingest_responses(text),
            ProviderStreamKind::Anthropic => self.ingest_anthropic(text),
            ProviderStreamKind::Ollama => self.ingest_ollama(text),
        }
    }

    fn usage_snapshot(&self) -> Result<Option<ProviderUsage>, ProviderStreamError> {
        // Both Session completion and the usage ledger consume this normalization.
        let (Some(input_tokens), Some(output_tokens)) = (self.input_tokens, self.output_tokens)
        else {
            return Ok(None);
        };
        if let Some(reasoning) = self
            .reasoning_output_tokens
            .filter(|tokens| *tokens > output_tokens)
        {
            return Err(ProviderStreamError::new(
                "provider_usage_invalid",
                format!("reasoningOutputTokens={reasoning} exceeds outputTokens={output_tokens}."),
            ));
        }
        match self.kind {
            ProviderStreamKind::Anthropic => anthropic_usage(
                input_tokens,
                output_tokens,
                self.cache_read_input_tokens,
                self.cache_creation_input_tokens,
            ),
            ProviderStreamKind::OpenAiCompatible | ProviderStreamKind::Responses => {
                let cache = cache_usage_from_total(
                    input_tokens,
                    self.cache_read_input_tokens,
                    self.cache_miss_input_tokens,
                )?;
                Ok(Some(ProviderUsage {
                    input_tokens,
                    output_tokens,
                    reasoning_output_tokens: self.reasoning_output_tokens,
                    cache_read_input_tokens: cache.map(|value| value.0),
                    cache_miss_input_tokens: cache.map(|value| value.1),
                }))
            }
            ProviderStreamKind::Ollama => Ok(Some(ProviderUsage {
                input_tokens,
                output_tokens,
                reasoning_output_tokens: None,
                cache_read_input_tokens: None,
                cache_miss_input_tokens: None,
            })),
        }
    }

    pub(crate) fn observed_usage(
        &self,
    ) -> Result<crate::model_usage::ObservedUsage, ProviderStreamError> {
        Ok(crate::model_usage::ObservedUsage {
            usage: self.usage_snapshot()?,
            model: self.actual_model.clone(),
            service_tier: self.service_tier.clone(),
            cache_write_tokens: self.cache_creation_input_tokens,
        })
    }

    fn observe_metadata(&mut self, value: &Value) -> Result<(), ProviderStreamError> {
        let response = value
            .get("response")
            .or_else(|| value.get("message"))
            .unwrap_or(value);
        if let Some(model) = response.get("model").and_then(Value::as_str) {
            self.actual_model = Some(model.into());
        }
        if let Some(tier) = response.get("service_tier").and_then(Value::as_str) {
            self.service_tier = Some(tier.into());
        }
        // Optional counters describe reported facts, not estimates from visible reasoning text.
        let reasoning = response
            .pointer("/usage/output_tokens_details/reasoning_tokens")
            .or_else(|| response.pointer("/usage/completion_tokens_details/reasoning_tokens"))
            .filter(|value| !value.is_null());
        if matches!(
            self.kind,
            ProviderStreamKind::OpenAiCompatible | ProviderStreamKind::Responses
        ) {
            set_token_count(
                &mut self.reasoning_output_tokens,
                reasoning,
                "reasoning output tokens",
            )?;
        }
        // This optional field is retained only when explicitly reported.
        set_token_count(
            &mut self.cache_creation_input_tokens,
            response.pointer("/usage/input_tokens_details/cache_creation_tokens"),
            "cache write tokens",
        )?;
        Ok(())
    }

    pub(crate) fn finalize(self) -> Result<ProviderStreamResult, ProviderStreamError> {
        self.finalize_with_call_id_namespace(None)
    }

    pub(crate) fn finalize_for_request(
        self,
        request_id: &str,
    ) -> Result<ProviderStreamResult, ProviderStreamError> {
        self.finalize_with_call_id_namespace(Some(request_id))
    }

    fn finalize_with_call_id_namespace(
        self,
        request_id: Option<&str>,
    ) -> Result<ProviderStreamResult, ProviderStreamError> {
        let usage = self.usage_snapshot()?;
        if !self.source_done {
            return Err(ProviderStreamError::new(
                "provider_stream_native_terminal_missing",
                "Provider stream ended without a completion marker.",
            ));
        }
        if matches!(self.finish_reason.as_deref(), Some("length" | "max_tokens")) {
            return Err(ProviderStreamError::new(
                "provider_output_truncated",
                format!(
                    "Provider output truncated by {}. No tools were executed in this turn.",
                    self.finish_reason.as_deref().unwrap()
                ),
            ));
        }
        let provider_replay =
            if self.kind == ProviderStreamKind::Anthropic && !self.anthropic_content.is_empty() {
                if self
                    .anthropic_content
                    .keys()
                    .any(|index| !self.anthropic_stopped.contains(index))
                {
                    return Err(ProviderStreamError::new(
                        "provider_native_block_incomplete",
                        "Missing final state for Anthropic content block.",
                    ));
                }
                let replay = crate::llm_protocol::ProviderNativeReplay {
                    api_surface: crate::llm_protocol::NativeReplaySurface::AnthropicMessages,
                    content: self.anthropic_content.values().cloned().collect(),
                };
                replay.validate().map_err(|message| {
                    ProviderStreamError::new("provider_native_replay_invalid", message)
                })?;
                Some(replay)
            } else {
                None
            };
        if self.kind == ProviderStreamKind::Responses {
            for output_index in self.tool_calls.keys() {
                if self
                    .responses_output_items
                    .get(output_index)
                    .and_then(|item| item.get("type"))
                    .and_then(Value::as_str)
                    != Some("function_call")
                {
                    return Err(ProviderStreamError::new(
                        "provider_response_item_terminal_missing",
                        format!(
                            "Responses output_index {output_index} tool arguments lack a completed function_call item."
                        ),
                    ));
                }
            }
            for output_index in self.responses_text_by_index.keys() {
                if self
                    .responses_output_items
                    .get(output_index)
                    .and_then(|item| item.get("type"))
                    .and_then(Value::as_str)
                    != Some("message")
                {
                    return Err(ProviderStreamError::new(
                        "provider_response_item_terminal_missing",
                        format!(
                            "Responses output_index {output_index} streamed text lacks a completed message item."
                        ),
                    ));
                }
            }
            for output_index in self.responses_reasoning_by_index.keys() {
                if self
                    .responses_output_items
                    .get(output_index)
                    .and_then(|item| item.get("type"))
                    .and_then(Value::as_str)
                    != Some("reasoning")
                {
                    return Err(ProviderStreamError::new(
                        "provider_response_item_terminal_missing",
                        format!(
                            "Responses output_index {output_index} streamed reasoning lacks a completed reasoning item."
                        ),
                    ));
                }
            }
        }
        let mut tool_calls = Vec::with_capacity(self.tool_calls.len());
        for (index, call) in self.tool_calls {
            // Session streaming already receives the original Responses items. Its
            // input admission owns argument parsing and correction; do not turn an
            // invalid argument string into a transport failure (or an empty object).
            // The aggregate probe still needs decoded LlmToolCall values.
            if self.kind == ProviderStreamKind::Responses && request_id.is_some() {
                continue;
            }
            let name = call.name.ok_or_else(|| {
                ProviderStreamError::new(
                    "provider_tool_call_name_missing",
                    format!("Provider tool call {index} has no name."),
                )
            })?;
            let arguments = match call.complete_arguments {
                _ if request_id.is_some() && !call.arguments.is_empty() => {
                    Value::String(call.arguments)
                }
                Some(value) if request_id.is_some() => Value::String(value.to_string()),
                None if request_id.is_some() => Value::String(call.arguments),
                Some(value) => value,
                None => serde_json::from_str(&call.arguments).map_err(|error| {
                    ProviderStreamError::new(
                        "provider_tool_call_arguments_invalid",
                        format!("Invalid JSON in provider tool call {index} arguments: {error}"),
                    )
                })?,
            };
            if request_id.is_none() && !arguments.is_object() {
                return Err(ProviderStreamError::new(
                    "provider_tool_call_arguments_invalid",
                    format!("Provider tool call {index} arguments must be a JSON object."),
                ));
            }
            let id = match (call.id, request_id) {
                (Some(id), _) => id,
                (None, Some(request_id)) => format!("provider-tool:{request_id}:{index}"),
                (None, None) => format!("probe-tool:{index}"),
            };
            tool_calls.push(LlmToolCall {
                id,
                name,
                arguments,
                thought_signature: call.thought_signature,
            });
        }
        Ok(ProviderStreamResult {
            output: LlmChatOutput {
                content: self.content,
                reasoning: (!self.reasoning.trim().is_empty()).then_some(self.reasoning),
                reasoning_signature: None,
                provider_replay,
                tool_calls,
                hosted_web_search_calls: self.hosted_web_search_calls,
            },
            completion: ProviderCompletion {
                provider_kind: self.kind,
                finish_reason: self.finish_reason,
                usage,
            },
        })
    }

    fn ingest_openai(
        &mut self,
        payload: &str,
    ) -> Result<Vec<ProviderEmission>, ProviderStreamError> {
        if payload.trim() == "[DONE]" {
            self.source_done = true;
            return Ok(Vec::new());
        }
        let value = parse_json(payload)?;
        self.observe_metadata(&value)?;
        if let Some(error) = value.get("error").filter(|error| !error.is_null()) {
            return Err(ProviderStreamError::reported("provider_error", error));
        }
        if let Some(usage) = value.get("usage") {
            set_token_count(
                &mut self.input_tokens,
                usage
                    .get("prompt_tokens")
                    .or_else(|| usage.get("input_tokens")),
                "input tokens",
            )?;
            set_token_count(
                &mut self.output_tokens,
                usage
                    .get("completion_tokens")
                    .or_else(|| usage.get("output_tokens")),
                "output tokens",
            )?;
            set_token_count(
                &mut self.cache_read_input_tokens,
                usage
                    .get("prompt_cache_hit_tokens")
                    .or_else(|| usage.pointer("/prompt_tokens_details/cached_tokens"))
                    .or_else(|| usage.pointer("/input_tokens_details/cached_tokens")),
                "cache read input tokens",
            )?;
            set_token_count(
                &mut self.cache_miss_input_tokens,
                usage.get("prompt_cache_miss_tokens"),
                "cache miss input tokens",
            )?;
        }
        let mut emissions = Vec::new();
        for choice in value
            .get("choices")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            if let Some(reason) = choice.get("finish_reason").and_then(Value::as_str) {
                self.finish_reason = Some(reason.to_owned());
            }
            let delta = choice.get("delta").unwrap_or(&Value::Null);
            if let Some(text) = delta.get("content").and_then(Value::as_str) {
                self.push_text(text, &mut emissions);
            }
            if let Some(reasoning) = delta
                .get("reasoning_content")
                .or_else(|| delta.get("reasoning"))
                .and_then(Value::as_str)
            {
                self.push_reasoning(reasoning, &mut emissions);
            }
            for call in delta
                .get("tool_calls")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
            {
                let index = required_tool_call_index(call.get("index"), "OpenAI tool call")?;
                let buffer = self.tool_calls.entry(index).or_default();
                set_once(
                    &mut buffer.id,
                    call.get("id").and_then(Value::as_str),
                    "tool call ID",
                )?;
                if let Some(value) = call.pointer("/extra_content/google/thought_signature") {
                    let signature = value
                        .as_str()
                        .filter(|value| !value.trim().is_empty())
                        .ok_or_else(|| {
                            ProviderStreamError::new(
                                "provider_thought_signature_invalid",
                                "Provider tool thought signature must be nonempty text.",
                            )
                        })?;
                    set_once(
                        &mut buffer.thought_signature,
                        Some(signature),
                        "thought signature",
                    )?;
                }
                let function = call.get("function").unwrap_or(&Value::Null);
                append_streamed_tool_name(
                    &mut buffer.name,
                    function.get("name").and_then(Value::as_str),
                );
                if let Some(arguments) = function.get("arguments").and_then(Value::as_str) {
                    buffer.arguments.push_str(arguments);
                }
                emit_tool_arguments(index, buffer, false, &mut emissions);
            }
        }
        Ok(emissions)
    }

    fn ingest_responses(
        &mut self,
        payload: &str,
    ) -> Result<Vec<ProviderEmission>, ProviderStreamError> {
        let value = parse_json(payload)?;
        self.observe_metadata(&value)?;
        if let Some(error) = value.get("error").filter(|error| !error.is_null()) {
            return Err(ProviderStreamError::reported("provider_error", error));
        }
        let event_type = value.get("type").and_then(Value::as_str).unwrap_or("");
        let mut emissions = Vec::new();
        match event_type {
            "error" => return Err(ProviderStreamError::reported("provider_error", &value)),
            "response.output_text.delta" => {
                if let Some(text) = value.get("delta").and_then(Value::as_str) {
                    let index = required_output_index(
                        value.get("output_index"),
                        "Responses output text delta",
                    )?;
                    self.responses_text_by_index
                        .entry(index)
                        .or_default()
                        .push_str(text);
                    self.push_responses_text(index, text, &mut emissions);
                }
            }
            "response.reasoning_summary_text.delta" => {
                if let Some(text) = value.get("delta").and_then(Value::as_str) {
                    let index = required_output_index(
                        value.get("output_index"),
                        "Responses reasoning summary delta",
                    )?;
                    emissions.push(ProviderEmission {
                        event: json!({ "type": "reasoning_delta", "content": text,
                        "output_index": index, "kind": "summary" }),
                    });
                }
            }
            "response.reasoning_text.delta" => {
                if let Some(text) = value.get("delta").and_then(Value::as_str) {
                    let index = required_output_index(
                        value.get("output_index"),
                        "Responses reasoning text delta",
                    )?;
                    self.responses_reasoning_by_index
                        .entry(index)
                        .or_default()
                        .push_str(text);
                    self.push_responses_reasoning(index, text, &mut emissions);
                }
            }
            "response.output_item.added" => {
                if let Some(item) = value.get("item").filter(|item| {
                    item.get("type").and_then(Value::as_str) == Some("function_call")
                }) {
                    let index = required_output_index(
                        value.get("output_index"),
                        "Responses function call",
                    )?;
                    let buffer = self.tool_calls.entry(index).or_default();
                    set_once(
                        &mut buffer.id,
                        item.get("call_id").and_then(Value::as_str),
                        "tool call ID",
                    )?;
                    set_once(
                        &mut buffer.name,
                        item.get("name").and_then(Value::as_str),
                        "tool name",
                    )?;
                    emit_tool_arguments(index, buffer, true, &mut emissions);
                }
            }
            "response.function_call_arguments.delta" => {
                let index = required_output_index(
                    value.get("output_index"),
                    "Responses function arguments",
                )?;
                if self.responses_output_items.contains_key(&index) {
                    return Err(ProviderStreamError::new(
                        "provider_output_delta_after_completion",
                        "Tool arguments continued after completion.",
                    ));
                }
                if let Some(text) = value.get("delta").and_then(Value::as_str) {
                    let buffer = self.tool_calls.entry(index).or_default();
                    buffer.arguments.push_str(text);
                    emit_tool_arguments(index, buffer, true, &mut emissions);
                }
            }
            "response.output_item.done" => {
                let index =
                    required_output_index(value.get("output_index"), "Responses output item")?;
                let item = value.get("item").ok_or_else(|| {
                    ProviderStreamError::new(
                        "provider_response_item_missing",
                        "Missing item in Responses output item completion.",
                    )
                })?;
                if self.responses_output_items.contains_key(&index) {
                    return Err(ProviderStreamError::new(
                        "provider_response_item_duplicate",
                        "Duplicate Responses output_index.",
                    ));
                }
                match item.get("type").and_then(Value::as_str) {
                    Some("function_call") => {
                        let call_id = item
                            .get("call_id")
                            .and_then(Value::as_str)
                            .filter(|call_id| !call_id.trim().is_empty())
                            .ok_or_else(|| {
                                ProviderStreamError::new(
                                    "provider_tool_call_invalid",
                                    "Missing Responses function_call call_id.",
                                )
                            })?;
                        let name = item
                            .get("name")
                            .and_then(Value::as_str)
                            .filter(|name| !name.trim().is_empty())
                            .ok_or_else(|| {
                                ProviderStreamError::new(
                                    "provider_tool_call_invalid",
                                    "Missing Responses function_call tool name.",
                                )
                            })?;
                        let arguments =
                            item.get("arguments")
                                .and_then(Value::as_str)
                                .ok_or_else(|| {
                                    ProviderStreamError::new(
                                        "provider_tool_call_invalid",
                                        "Missing Responses function_call arguments.",
                                    )
                                })?;
                        let buffer = self.tool_calls.entry(index).or_default();
                        set_once(&mut buffer.id, Some(call_id), "tool call ID")?;
                        set_once(&mut buffer.name, Some(name), "tool name")?;
                        if !buffer.arguments.is_empty() && buffer.arguments != arguments {
                            return Err(ProviderStreamError::new(
                                "provider_tool_call_arguments_conflict",
                                "Responses tool argument deltas differ from completed arguments.",
                            ));
                        }
                        if buffer.arguments.is_empty() {
                            buffer.arguments.push_str(arguments);
                        }
                        emit_tool_arguments(index, buffer, true, &mut emissions);
                    }
                    Some("web_search_call") => {
                        if !valid_responses_hosted_search_item(item) {
                            return Err(ProviderStreamError::new(
                                "provider_hosted_search_item_invalid",
                                "Invalid final state for Responses web_search_call.",
                            ));
                        }
                        let id = item
                            .get("id")
                            .and_then(Value::as_str)
                            .expect("validated hosted search id");
                        if self.hosted_web_search_calls.iter().any(|candidate| {
                            candidate.get("id").and_then(Value::as_str) == Some(id)
                        }) {
                            return Err(ProviderStreamError::new(
                                "provider_hosted_search_item_duplicate",
                                "Duplicate Responses web_search_call id.",
                            ));
                        }
                        self.hosted_web_search_calls.push(item.clone());
                    }
                    Some("message") => {
                        let text = responses_item_text(item, "output_text")?;
                        match self.responses_text_by_index.get(&index) {
                            Some(streamed) if streamed != &text => {
                                return Err(ProviderStreamError::new(
                                    "provider_response_item_text_mismatch",
                                    "Responses message item differs from streamed text.",
                                ));
                            }
                            Some(_) => {}
                            None => self.push_responses_text(index, &text, &mut emissions),
                        }
                    }
                    Some("reasoning") => {
                        let text = responses_item_text(item, "reasoning_text")?;
                        match self.responses_reasoning_by_index.get(&index) {
                            Some(streamed) if streamed != &text => {
                                return Err(ProviderStreamError::new(
                                    "provider_response_item_reasoning_mismatch",
                                    "Responses reasoning item differs from streamed content.",
                                ));
                            }
                            Some(_) => {}
                            None => self.push_responses_reasoning(index, &text, &mut emissions),
                        }
                    }
                    _ => {
                        return Err(ProviderStreamError::new(
                            "provider_response_item_type_unsupported",
                            "Unsupported Responses output item type.",
                        ));
                    }
                }
                self.responses_output_items.insert(index, item.clone());
                self.emit_contiguous_responses_output_items(&mut emissions);
            }
            "response.completed" => {
                let response = value.get("response").unwrap_or(&Value::Null);
                let usage = response.get("usage").unwrap_or(&Value::Null);
                set_token_count(
                    &mut self.input_tokens,
                    usage.get("input_tokens"),
                    "input tokens",
                )?;
                set_token_count(
                    &mut self.output_tokens,
                    usage.get("output_tokens"),
                    "output tokens",
                )?;
                set_token_count(
                    &mut self.cache_read_input_tokens,
                    usage.pointer("/input_tokens_details/cached_tokens"),
                    "cache read input tokens",
                )?;
                set_token_count(
                    &mut self.cache_creation_input_tokens,
                    usage.pointer("/input_tokens_details/cache_write_tokens"),
                    "cache write input tokens",
                )?;
                self.finish_reason = Some(if self.tool_calls.is_empty() {
                    "stop".to_string()
                } else {
                    "tool_calls".to_string()
                });
                self.emit_remaining_responses_output_items(&mut emissions);
                self.source_done = true;
            }
            "response.failed" | "response.incomplete" => {
                let error = value
                    .pointer("/response/error")
                    .filter(|error| !error.is_null());
                if let Some(error) = error {
                    return Err(ProviderStreamError::reported(
                        "provider_response_failed",
                        error,
                    ));
                }
                let reason = value
                    .pointer("/response/incomplete_details/reason")
                    .and_then(Value::as_str)
                    .unwrap_or(event_type);
                return Err(ProviderStreamError::reported(
                    if event_type == "response.incomplete" && reason == "max_output_tokens" {
                        "provider_output_truncated"
                    } else {
                        "provider_response_failed"
                    },
                    &json!({
                        "type": event_type, "message": format!("Responses request incomplete: {reason}"),
                    }),
                ));
            }
            _ => {}
        }
        Ok(emissions)
    }

    fn ingest_anthropic(
        &mut self,
        payload: &str,
    ) -> Result<Vec<ProviderEmission>, ProviderStreamError> {
        let value = parse_json(payload)?;
        self.observe_metadata(&value)?;
        let event_type = value.get("type").and_then(Value::as_str).unwrap_or("");
        let mut emissions = Vec::new();
        match event_type {
            "message_start" => {
                self.update_anthropic_usage(
                    value.pointer("/message/usage").unwrap_or(&Value::Null),
                )?;
            }
            "content_block_start" => {
                let index =
                    required_tool_call_index(value.get("index"), "Anthropic content block start")?;
                let block = value.get("content_block").unwrap_or(&Value::Null);
                crate::llm_protocol::ProviderNativeReplay {
                    api_surface: crate::llm_protocol::NativeReplaySurface::AnthropicMessages,
                    content: vec![block.clone()],
                }
                .validate()
                .map_err(|message| {
                    ProviderStreamError::new("provider_native_block_invalid", message)
                })?;
                if self
                    .anthropic_content
                    .insert(index, block.clone())
                    .is_some()
                {
                    return Err(ProviderStreamError::new(
                        "provider_native_block_invalid",
                        "Invalid Anthropic block type or duplicate index.",
                    ));
                }
                if block["type"] == "text" {
                    if let Some(text) = block.get("text").and_then(Value::as_str) {
                        self.push_text(text, &mut emissions);
                    }
                }
                if block.get("type").and_then(Value::as_str) == Some("thinking") {
                    if let Some(thinking) = block.get("thinking").and_then(Value::as_str) {
                        self.push_reasoning(thinking, &mut emissions);
                    }
                }
                if block.get("type").and_then(Value::as_str) == Some("tool_use") {
                    let buffer = self.tool_calls.entry(index).or_default();
                    set_once(
                        &mut buffer.id,
                        block.get("id").and_then(Value::as_str),
                        "tool call ID",
                    )?;
                    set_once(
                        &mut buffer.name,
                        block.get("name").and_then(Value::as_str),
                        "tool name",
                    )?;
                    if let Some(input) = block.get("input").filter(|value| value.is_object()) {
                        buffer.complete_arguments = Some(input.clone());
                    }
                }
            }
            "content_block_delta" => {
                let index =
                    required_tool_call_index(value.get("index"), "Anthropic content block delta")?;
                let delta = value.get("delta").unwrap_or(&Value::Null);
                let block = self
                    .anthropic_content
                    .get_mut(&index)
                    .filter(|_| !self.anthropic_stopped.contains(&index))
                    .ok_or_else(|| {
                        ProviderStreamError::new(
                            "provider_native_block_missing",
                            "Anthropic delta has no active content block.",
                        )
                    })?;
                let (expected, field) = match delta["type"].as_str() {
                    Some("text_delta") => ("text", "text"),
                    Some("thinking_delta") => ("thinking", "thinking"),
                    Some("signature_delta") => ("thinking", "signature"),
                    Some("input_json_delta") => ("tool_use", "partial_json"),
                    _ => {
                        return Err(ProviderStreamError::new(
                            "provider_native_delta_unsupported",
                            "Unsupported Anthropic content delta type.",
                        ))
                    }
                };
                if block["type"] != expected {
                    return Err(ProviderStreamError::new(
                        "provider_native_delta_invalid",
                        "Anthropic delta and block types differ.",
                    ));
                }
                let text = delta.get(field).and_then(Value::as_str).ok_or_else(|| {
                    ProviderStreamError::new(
                        "provider_native_delta_invalid",
                        "Anthropic delta is not text.",
                    )
                })?;
                if field != "partial_json" {
                    let mut joined = block
                        .get(field)
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_owned();
                    joined.push_str(text);
                    block[field] = json!(joined);
                }
                match field {
                    "text" => self.push_text(text, &mut emissions),
                    "thinking" => self.push_reasoning(text, &mut emissions),
                    "partial_json" => {
                        let buffer = self.tool_calls.entry(index).or_default();
                        buffer.arguments.push_str(text);
                        emit_tool_arguments(index, buffer, false, &mut emissions);
                    }
                    _ => {}
                }
            }
            "content_block_stop" => {
                let index =
                    required_tool_call_index(value.get("index"), "Anthropic content block stop")?;
                let block = self.anthropic_content.get_mut(&index).ok_or_else(|| {
                    ProviderStreamError::new(
                        "provider_native_block_missing",
                        "Anthropic block stop has no matching block.",
                    )
                })?;
                if !self.anthropic_stopped.insert(index) {
                    return Err(ProviderStreamError::new(
                        "provider_native_block_duplicate",
                        "Anthropic block stopped twice.",
                    ));
                }
                if block["type"] == "tool_use" {
                    let call = self
                        .tool_calls
                        .get_mut(&index)
                        .expect("tool_use start created its call");
                    if !call.arguments.is_empty() {
                        let input: Value =
                            serde_json::from_str(&call.arguments).map_err(|error| {
                                ProviderStreamError::new(
                                    "provider_tool_arguments_unrepresentable",
                                    format!("Cannot encode Anthropic tool_use input: {error}"),
                                )
                            })?;
                        if !input.is_object() {
                            return Err(ProviderStreamError::new(
                                "provider_tool_arguments_unrepresentable",
                                "Anthropic tool_use input must be an object.",
                            ));
                        }
                        if call.complete_arguments.as_ref().is_some_and(|previous| {
                            previous.as_object().is_some_and(|value| !value.is_empty())
                                && previous != &input
                        }) {
                            return Err(ProviderStreamError::new(
                                "provider_tool_call_arguments_conflict",
                                "Anthropic initial input conflicts with argument deltas.",
                            ));
                        }
                        block["input"] = input.clone();
                        call.complete_arguments = Some(input);
                    }
                }
            }
            "message_delta" => {
                self.finish_reason = value
                    .get("delta")
                    .and_then(|delta| delta.get("stop_reason"))
                    .and_then(Value::as_str)
                    .map(str::to_owned);
                self.update_anthropic_usage(value.get("usage").unwrap_or(&Value::Null))?;
            }
            "message_stop" => self.source_done = true,
            "error" => {
                return Err(ProviderStreamError::reported(
                    "provider_error",
                    value.get("error").unwrap_or(&value),
                ));
            }
            _ => {}
        }
        Ok(emissions)
    }

    fn update_anthropic_usage(&mut self, usage: &Value) -> Result<(), ProviderStreamError> {
        // Anthropic start/delta counters are whole-message cumulative snapshots.
        // Replace reported counters; omitted or null optional inputs retain their
        // last reported value, never a synthetic zero or an additional increment.
        for (field, label, slot) in [
            ("input_tokens", "input tokens", &mut self.input_tokens),
            ("output_tokens", "output tokens", &mut self.output_tokens),
            (
                "cache_read_input_tokens",
                "cache read input tokens",
                &mut self.cache_read_input_tokens,
            ),
            (
                "cache_creation_input_tokens",
                "cache creation input tokens",
                &mut self.cache_creation_input_tokens,
            ),
        ] {
            let value = usage.get(field);
            let value = if field == "output_tokens" {
                value
            } else {
                value.filter(|value| !value.is_null())
            };
            let mut reported = None;
            set_token_count(&mut reported, value, label)?;
            if reported.is_some() {
                *slot = reported;
            }
        }
        Ok(())
    }

    fn ingest_ollama(
        &mut self,
        payload: &str,
    ) -> Result<Vec<ProviderEmission>, ProviderStreamError> {
        let value = parse_json(payload)?;
        self.observe_metadata(&value)?;
        if let Some(error) = value.get("error").filter(|error| !error.is_null()) {
            return Err(ProviderStreamError::reported("provider_error", error));
        }
        let mut emissions = Vec::new();
        let message = value.get("message").unwrap_or(&Value::Null);
        if let Some(text) = message.get("content").and_then(Value::as_str) {
            self.push_text(text, &mut emissions);
        }
        if let Some(reasoning) = message.get("thinking").and_then(Value::as_str) {
            self.push_reasoning(reasoning, &mut emissions);
        }
        for (index, call) in message
            .get("tool_calls")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .enumerate()
        {
            let function = call.get("function").unwrap_or(call);
            let buffer = self.tool_calls.entry(index as i64).or_default();
            set_once(
                &mut buffer.name,
                function.get("name").and_then(Value::as_str),
                "tool name",
            )?;
            if let Some(arguments) = function.get("arguments") {
                buffer.complete_arguments = Some(arguments.clone());
            }
        }
        if value.get("done").and_then(Value::as_bool) == Some(true) {
            set_token_count(
                &mut self.input_tokens,
                value.get("prompt_eval_count"),
                "input tokens",
            )?;
            set_token_count(
                &mut self.output_tokens,
                value.get("eval_count"),
                "output tokens",
            )?;
            self.source_done = true;
            self.finish_reason = value
                .get("done_reason")
                .and_then(Value::as_str)
                .map(str::to_owned);
        }
        Ok(emissions)
    }

    fn push_text(&mut self, text: &str, emissions: &mut Vec<ProviderEmission>) {
        if text.is_empty() {
            return;
        }
        self.content.push_str(text);
        emissions.push(ProviderEmission {
            event: json!({ "type": "text_delta", "content": text }),
        });
    }

    fn push_reasoning(&mut self, text: &str, emissions: &mut Vec<ProviderEmission>) {
        if text.is_empty() {
            return;
        }
        self.reasoning.push_str(text);
        emissions.push(ProviderEmission {
            event: json!({ "type": "reasoning_delta", "content": text }),
        });
    }

    fn push_responses_text(
        &mut self,
        output_index: i64,
        text: &str,
        emissions: &mut Vec<ProviderEmission>,
    ) {
        if text.is_empty() {
            return;
        }
        self.content.push_str(text);
        emissions.push(ProviderEmission {
            event: json!({
                "type": "text_delta",
                "output_index": output_index,
                "content": text,
            }),
        });
    }

    fn push_responses_reasoning(
        &mut self,
        output_index: i64,
        text: &str,
        emissions: &mut Vec<ProviderEmission>,
    ) {
        if text.is_empty() {
            return;
        }
        self.reasoning.push_str(text);
        emissions.push(ProviderEmission {
            event: json!({
                "type": "reasoning_delta",
                "output_index": output_index,
                "content": text,
            }),
        });
    }

    fn emit_contiguous_responses_output_items(&mut self, emissions: &mut Vec<ProviderEmission>) {
        let mut output_index = 0;
        while self
            .responses_emitted_output_indexes
            .contains(&output_index)
        {
            output_index += 1;
        }
        while let Some(item) = self.responses_output_items.get(&output_index) {
            emissions.push(ProviderEmission {
                event: json!({
                    "type": "output_item_completed",
                    "output_index": output_index,
                    "item": item,
                }),
            });
            self.responses_emitted_output_indexes.insert(output_index);
            output_index += 1;
        }
    }

    fn emit_remaining_responses_output_items(&mut self, emissions: &mut Vec<ProviderEmission>) {
        for (&output_index, item) in &self.responses_output_items {
            if self.responses_emitted_output_indexes.insert(output_index) {
                emissions.push(ProviderEmission {
                    event: json!({
                        "type": "output_item_completed",
                        "output_index": output_index,
                        "item": item,
                    }),
                });
            }
        }
    }
}

fn cache_usage_from_total(
    input_tokens: u64,
    cache_read_input_tokens: Option<u64>,
    cache_miss_input_tokens: Option<u64>,
) -> Result<Option<(u64, u64)>, ProviderStreamError> {
    let result = match (cache_read_input_tokens, cache_miss_input_tokens) {
        (None, None) => return Ok(None),
        (Some(read), None) if read <= input_tokens => (read, input_tokens - read),
        (None, Some(miss)) if miss <= input_tokens => (input_tokens - miss, miss),
        (Some(read), Some(miss))
            if read
                .checked_add(miss)
                .is_some_and(|sum| sum == input_tokens) =>
        {
            (read, miss)
        }
        (read, miss) => {
            let count =
                |value: Option<u64>| value.map_or_else(|| "missing".to_owned(), |n| n.to_string());
            return Err(ProviderStreamError::new(
                "provider_usage_invalid",
                format!("cacheReadInputTokens={} and cacheMissInputTokens={} must completely partition inputTokens={input_tokens}.", count(read), count(miss)),
            ));
        }
    };
    Ok(Some(result))
}

fn anthropic_usage(
    input_tokens: u64,
    output_tokens: u64,
    cache_read_input_tokens: Option<u64>,
    cache_creation_input_tokens: Option<u64>,
) -> Result<Option<ProviderUsage>, ProviderStreamError> {
    // Anthropic's input_tokens excludes both cache populations. Missing counters
    // cannot be treated as zero or expose ordinary input as the complete total.
    let (Some(cache_read_input_tokens), Some(cache_creation_input_tokens)) =
        (cache_read_input_tokens, cache_creation_input_tokens)
    else {
        return Ok(None);
    };
    let cache_miss_input_tokens = input_tokens
        .checked_add(cache_creation_input_tokens)
        .ok_or_else(|| {
            ProviderStreamError::new(
                "provider_usage_invalid",
                "Provider input token count overflow.",
            )
        })?;
    let total_input_tokens = cache_miss_input_tokens
        .checked_add(cache_read_input_tokens)
        .ok_or_else(|| {
            ProviderStreamError::new(
                "provider_usage_invalid",
                "Provider input token count overflow.",
            )
        })?;
    Ok(Some(ProviderUsage {
        input_tokens: total_input_tokens,
        output_tokens,
        reasoning_output_tokens: None,
        cache_read_input_tokens: Some(cache_read_input_tokens),
        cache_miss_input_tokens: Some(cache_miss_input_tokens),
    }))
}

fn parse_json(payload: &str) -> Result<Value, ProviderStreamError> {
    serde_json::from_str(payload).map_err(|error| {
        ProviderStreamError::new(
            "provider_stream_json_invalid",
            format!("Invalid JSON in provider stream event: {error}"),
        )
    })
}

fn required_tool_call_index(
    value: Option<&Value>,
    context: &str,
) -> Result<i64, ProviderStreamError> {
    value
        .and_then(Value::as_i64)
        .filter(|index| *index >= 0)
        .ok_or_else(|| {
            ProviderStreamError::new(
                "provider_tool_call_index_invalid",
                format!("{context} lacks a nonnegative integer index."),
            )
        })
}

fn required_output_index(value: Option<&Value>, context: &str) -> Result<i64, ProviderStreamError> {
    value
        .and_then(Value::as_i64)
        .filter(|index| *index >= 0)
        .ok_or_else(|| {
            ProviderStreamError::new(
                "provider_response_output_index_invalid",
                format!("{context} lacks a nonnegative integer output_index."),
            )
        })
}

fn responses_item_text(
    item: &Value,
    expected_part_type: &str,
) -> Result<String, ProviderStreamError> {
    let Some(parts) = item.get("content") else {
        return if expected_part_type == "reasoning_text" {
            Ok(String::new())
        } else {
            Err(ProviderStreamError::new(
                "provider_response_item_content_invalid",
                "Responses message item lacks content.",
            ))
        };
    };
    let parts = parts.as_array().ok_or_else(|| {
        ProviderStreamError::new(
            "provider_response_item_content_invalid",
            "Responses output item content must be an array.",
        )
    })?;
    let mut text = String::new();
    for part in parts {
        if part.get("type").and_then(Value::as_str) != Some(expected_part_type) {
            continue;
        }
        let value = part.get("text").and_then(Value::as_str).ok_or_else(|| {
            ProviderStreamError::new(
                "provider_response_item_content_invalid",
                "Responses output item text part lacks text.",
            )
        })?;
        text.push_str(value);
    }
    if expected_part_type == "output_text" && text.is_empty() {
        return Err(ProviderStreamError::new(
            "provider_response_item_content_invalid",
            "Responses message item lacks output_text.",
        ));
    }
    Ok(text)
}

fn set_once(
    slot: &mut Option<String>,
    value: Option<&str>,
    label: &str,
) -> Result<(), ProviderStreamError> {
    let Some(value) = value else {
        return Ok(());
    };
    if slot.as_deref().is_some_and(|existing| existing != value) {
        return Err(ProviderStreamError::new(
            "provider_tool_call_identity_conflict",
            format!("Provider changed {label} within one response."),
        ));
    }
    if slot.is_none() {
        *slot = Some(value.to_owned());
    }
    Ok(())
}

fn append_streamed_tool_name(slot: &mut Option<String>, value: Option<&str>) {
    let Some(value) = value.filter(|value| !value.is_empty()) else {
        return;
    };
    let Some(existing) = slot.as_mut() else {
        *slot = Some(value.to_owned());
        return;
    };
    if existing == value {
        return;
    }
    if value.starts_with(existing.as_str()) {
        *existing = value.to_owned();
        return;
    }
    existing.push_str(value);
}

fn set_token_count(
    slot: &mut Option<u64>,
    value: Option<&Value>,
    label: &str,
) -> Result<(), ProviderStreamError> {
    let Some(value) = value else {
        return Ok(());
    };
    let value = value.as_u64().ok_or_else(|| {
        let observed = match value {
            Value::Number(number) => number.to_string(),
            Value::Null => "null".to_owned(),
            _ => "not numeric".to_owned(),
        };
        ProviderStreamError::new(
            "provider_usage_invalid",
            format!("Provider {label} count={observed} must be a nonnegative integer."),
        )
    })?;
    if let Some(previous) = slot.filter(|previous| *previous != value) {
        return Err(ProviderStreamError::new(
            "provider_usage_conflict",
            format!(
                "Provider changed {label} count from {previous} to {value} within one response."
            ),
        ));
    }
    *slot = Some(value);
    Ok(())
}

pub(crate) fn sse_json_event(event: &str, value: Value) -> String {
    format!("event: {event}\ndata: {value}\n\n")
}

#[cfg(test)]
mod tests;
