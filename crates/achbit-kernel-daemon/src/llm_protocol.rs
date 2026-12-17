//! Wire capabilities belong to the captured Provider route, not to the Session context strategy.
use crate::llm_transport::{ProviderTransportError, ResolvedLlmProfile};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ThinkingPolicies {
    gemini_chat_efforts: std::collections::BTreeMap<String, Vec<String>>,
    anthropic_adaptive: Vec<ThinkingPolicy>,
    anthropic_manual: Vec<ThinkingPolicy>,
    ollama_efforts: Vec<String>,
    ollama_always_thinking: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ThinkingPolicy {
    prefix: String,
    efforts: Vec<String>,
    disable: DisableThinking,
}

#[derive(Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
enum DisableThinking {
    Always,
    ThroughHigh,
    Never,
}

fn thinking_policies() -> &'static ThinkingPolicies {
    static POLICIES: std::sync::LazyLock<ThinkingPolicies> = std::sync::LazyLock::new(|| {
        serde_json::from_str(include_str!(
            "../../../userspace/protocol/src/modelThinkingPolicies.json"
        ))
        .expect("bundled model thinking policies")
    });
    &POLICIES
}

pub(crate) fn gemini_chat_efforts(profile: &ResolvedLlmProfile) -> Option<&'static [String]> {
    if profile.kind != "openaiCompatible" || profile.connection.adapter_id != "gemini" {
        return None;
    }
    thinking_policies()
        .gemini_chat_efforts
        .get(&profile.model)
        .map(Vec::as_slice)
}

fn cannot_disable(rule: &ThinkingPolicy, effort: Option<&str>) -> bool {
    rule.disable == DisableThinking::Never
        || rule.disable == DisableThinking::ThroughHigh && matches!(effort, Some("xhigh" | "max"))
}

pub(crate) fn qwen_chat_efforts(profile: &ResolvedLlmProfile) -> Option<&'static [&'static str]> {
    if profile.connection.adapter_id != "dashscope" || profile.kind != "openaiCompatible" {
        return None;
    }
    match profile.model.as_str() {
        "qwen4-max" => Some(&["low", "high", "xhigh"]),
        "qwen3.8-flash" => Some(&[]),
        _ => None,
    }
}

pub(crate) fn thinking_required(profile: &ResolvedLlmProfile) -> bool {
    if gemini_chat_efforts(profile).is_some() {
        return true;
    }
    let rules = thinking_policies();
    if profile.kind == "ollama" {
        return rules
            .ollama_always_thinking
            .iter()
            .any(|model| profile.model.split(':').next() == Some(model.as_str()));
    }
    profile.kind == "anthropic"
        && profile.provider_flavor.as_deref() != Some("deepseek")
        && rules
            .anthropic_adaptive
            .iter()
            .find(|rule| profile.model.starts_with(&rule.prefix))
            .is_some_and(|rule| cannot_disable(rule, profile.reasoning_effort.as_deref()))
}

pub(crate) struct AnthropicControls {
    pub(crate) thinking: Option<Value>,
    pub(crate) effort: Option<String>,
}

const MANUAL_THINKING_MIN: u32 = 1024;

fn anthropic_adaptive_policy(
    profile: &ResolvedLlmProfile,
) -> (bool, Option<&'static ThinkingPolicy>) {
    let adaptive_vendor = matches!(
        profile.connection.adapter_id.as_str(),
        "minimax"
            | "minimax-cn"
            | "minimax-coding"
            | "minimax-coding-cn"
            | "kimi-coding"
            | "kimi-coding-global"
    );
    let rules = thinking_policies();
    let adaptive = rules
        .anthropic_adaptive
        .iter()
        .find(|rule| profile.model.starts_with(&rule.prefix));
    (adaptive_vendor, adaptive)
}

pub(crate) fn minimum_output_tokens(profile: &ResolvedLlmProfile, ceiling: u32) -> Option<u32> {
    if profile.kind == "responses" && ResponsesPolicy::resolve(profile).codex {
        return Some(ceiling);
    }
    if profile.kind != "anthropic"
        || profile.thinking.as_deref() != Some("enabled")
        || profile.provider_flavor.as_deref() == Some("deepseek")
    {
        return None;
    }
    let (adaptive_vendor, adaptive) = anthropic_adaptive_policy(profile);
    (!adaptive_vendor && adaptive.is_none()).then_some(MANUAL_THINKING_MIN + 1)
}

pub(crate) fn anthropic_controls(
    profile: &ResolvedLlmProfile,
    max_tokens: u32,
) -> Result<AnthropicControls, ProviderTransportError> {
    let enabled = profile.thinking.as_deref() == Some("enabled");
    let disabled = profile.thinking.as_deref() == Some("disabled");
    let vendor = profile.provider_flavor.as_deref() == Some("deepseek");
    let (adaptive_vendor, adaptive) = anthropic_adaptive_policy(profile);
    let rules = thinking_policies();
    let manual = rules
        .anthropic_manual
        .iter()
        .find(|rule| profile.model.starts_with(&rule.prefix));
    if !vendor && !adaptive_vendor {
        if let Some(rule) = adaptive.or(manual) {
            if profile
                .reasoning_effort
                .as_ref()
                .is_some_and(|effort| !rule.efforts.contains(effort))
            {
                return Err(ProviderTransportError::message(
                    "provider_reasoning_effort_unsupported",
                    "This model does not support the selected reasoning effort. The setting was preserved.",
                ));
            }
            if disabled && cannot_disable(rule, profile.reasoning_effort.as_deref()) {
                return Err(ProviderTransportError::message(
                    "provider_thinking_disable_unsupported",
                    "Thinking cannot be disabled for this model and effort.",
                ));
            }
        }
    }
    let thinking = if disabled {
        Some(json!({"type":"disabled"}))
    } else if !enabled {
        None
    } else if vendor {
        Some(json!({"type":"enabled"}))
    } else if adaptive_vendor || adaptive.is_some() {
        Some(json!({"type":"adaptive"}))
    } else {
        if max_tokens <= MANUAL_THINKING_MIN {
            return Err(ProviderTransportError::message(
                "provider_thinking_budget_invalid",
                "Manual thinking requires at least 1024 tokens and a budget below max_tokens.",
            ));
        }
        Some(
            json!({"type":"enabled","budget_tokens":(max_tokens / 2).max(MANUAL_THINKING_MIN).min(max_tokens - 1)}),
        )
    };
    Ok(AnthropicControls {
        thinking,
        effort: profile.reasoning_effort.clone(),
    })
}

pub(crate) fn ollama_thinking(
    profile: &ResolvedLlmProfile,
) -> Result<Value, ProviderTransportError> {
    let rules = thinking_policies();
    if profile.thinking.as_deref() == Some("disabled") {
        if rules
            .ollama_always_thinking
            .iter()
            .any(|model| profile.model.split(':').next() == Some(model.as_str()))
        {
            return Err(ProviderTransportError::message(
                "provider_thinking_disable_unsupported",
                "This model always uses thinking. false maps to low effort and cannot disable it.",
            ));
        }
        return Ok(json!(false));
    }
    if let Some(effort) = &profile.reasoning_effort {
        if !rules
            .ollama_always_thinking
            .iter()
            .any(|model| profile.model.split(':').next() == Some(model.as_str()))
            || !rules.ollama_efforts.contains(effort)
        {
            return Err(ProviderTransportError::message(
                "provider_reasoning_effort_unsupported",
                "The Ollama model does not declare this thinking level. No boolean conversion or downgrade was applied.",
            ));
        }
        return Ok(json!(effort));
    }
    // Preserve the existing no-selection boolean default; explicit levels are never discarded.
    Ok(json!(profile.thinking.as_deref() == Some("enabled")))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
pub(crate) enum NativeReplaySurface {
    #[serde(rename = "anthropicMessages")]
    AnthropicMessages,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct ProviderNativeReplay {
    pub(crate) api_surface: NativeReplaySurface,
    pub(crate) content: Vec<Value>,
}

impl ProviderNativeReplay {
    pub(crate) fn validate(&self) -> Result<(), String> {
        if self.content.is_empty() {
            return Err("provider_native_replay_empty".into());
        }
        for block in &self.content {
            let valid = match block.get("type").and_then(Value::as_str) {
                Some("text") => block.get("text").is_some_and(Value::is_string),
                Some("thinking") => {
                    block.get("thinking").is_some_and(Value::is_string)
                        && block.get("signature").is_none_or(Value::is_string)
                }
                Some("redacted_thinking") => block
                    .get("data")
                    .and_then(Value::as_str)
                    .is_some_and(|text| !text.is_empty()),
                Some("tool_use") => {
                    ["id", "name"].iter().all(|key| {
                        block
                            .get(key)
                            .and_then(Value::as_str)
                            .is_some_and(|text| !text.is_empty())
                    }) && block.get("input").is_some_and(Value::is_object)
                }
                _ => false,
            };
            if !valid {
                return Err("provider_native_replay_block_invalid".into());
            }
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct ResponsesPolicy {
    pub(crate) codex: bool,
    pub(crate) instruction_role: &'static str,
    pub(crate) stateless_metadata: bool,
}

impl ResponsesPolicy {
    pub(crate) fn resolve(profile: &ResolvedLlmProfile) -> Self {
        let codex = profile.connection.adapter_id == "openai-codex";
        let deepseek = !codex
            && (profile.connection.adapter_id == "deepseek"
                || profile.provider_flavor.as_deref() == Some("deepseek"));
        Self {
            codex,
            // DeepSeek Pro treats developer as user; system retains instruction authority on both models.
            instruction_role: if deepseek { "system" } else { "developer" },
            // DeepSeek is already stateless and ignores store/cache/include/summary request options.
            stateless_metadata: !deepseek,
        }
    }
}
