use super::auxiliary::conversation_title_profile;
use super::http_failure::provider_http_failure;
use super::openai_messages::{
    openai_compatible_message, openai_tool_call, provider_tool_content, responses_input,
};
use super::streaming::provider_event;
use super::*;

fn test_codex_context(session_id: &str) -> crate::provider_transport::CodexRequestContext {
    crate::provider_transport::CodexRequestContext {
        session_id: session_id.into(),
        turn_state: Default::default(),
    }
}

fn prepare_test_request(
    profile: &ResolvedLlmProfile,
    envelope: &ProviderRequestInput,
) -> Result<PreparedProviderRequest, ProviderTransportError> {
    prepare_provider_request(
        profile,
        envelope,
        Some(&test_codex_context("session:wire-test")),
    )
}

async fn failed_loopback_probe(base_url: String) -> ProviderTransportError {
    let mut profile = test_profile("openaiCompatible");
    profile.base_url = Some(base_url);
    profile.api_key = Some("probe-secret".into());
    let store =
        Arc::new(crate::model_usage::UsageStore::open(std::path::Path::new(":memory:")).unwrap());
    let mut usage = store.begin(&profile, &json!({"purpose":"probe"})).unwrap();
    let client = reqwest::Client::builder()
        .no_proxy()
        .retry(reqwest::retry::never())
        .timeout(Duration::from_secs(3))
        .build()
        .unwrap();
    probe_llm_profile_stream(&client, &profile, &mut usage)
        .await
        .unwrap_err()
}

fn provider_input(value: Value) -> ProviderRequestInput {
    ProviderRequestInput {
        request_context: None,
        answer_only: value["responseConstraint"] == "answerOnly",
        response_format: value
            .get("responseFormat")
            .map(|format| serde_json::from_value(format.clone()).unwrap()),
        messages: serde_json::from_value(value["messages"].clone()).unwrap(),
        tools: serde_json::from_value(value["tools"].clone()).unwrap(),
        hosted_tools: serde_json::from_value(value["hostedTools"].clone()).unwrap(),
    }
}

fn test_profile(kind: &str) -> ResolvedLlmProfile {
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
        kind: kind.to_string(),
        provider_flavor: None,
        base_url: None,
        model: "fixture-model".to_string(),
        image_input: true,
        file_input_media_types: vec![],
        context_window_tokens: Some(4_096),
        max_output_tokens: Some(512),
        temperature: None,
        reasoning_effort: None,
        thinking: None,
        hosted_web_search: None,
        api_key: None,
    }
}

mod messages;
mod profiles;
mod responses;
mod stream;
