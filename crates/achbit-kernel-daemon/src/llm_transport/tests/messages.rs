use super::*;

#[test]
fn normal_tool_schemas_reach_each_provider_payload_without_forced_choice() {
    let envelope = provider_input(json!({
        "messages": [{ "role": "user", "content": "Execute the confirmed step." }],
        "tools": [{
            "name": "fixture_tool",
            "description": "Execute one fixture action.",
            "inputSchema": { "type": "object", "additionalProperties": false }
        }],
        "hostedTools": []
    }));
    for kind in ["openaiCompatible", "responses", "anthropic", "ollama"] {
        let prepared = prepare_test_request(&test_profile(kind), &envelope)
            .expect("normal tool request must prepare");
        let body: Value =
            serde_json::from_slice(&prepared.body).expect("provider request body must decode");
        assert!(body.get("tool_choice").is_none(), "provider kind {kind}");
        assert_eq!(body["tools"].as_array().map(Vec::len), Some(1));
        let tool = &body["tools"][0];
        let (name, schema) = match kind {
            "anthropic" => (&tool["name"], &tool["input_schema"]),
            "responses" => (&tool["name"], &tool["parameters"]),
            _ => (&tool["function"]["name"], &tool["function"]["parameters"]),
        };
        assert_eq!(name, "fixture_tool");
        assert_eq!(schema, &envelope.tools[0].input_schema);
    }
}

#[test]
fn answer_only_retains_definitions_but_disables_tool_execution() {
    let envelope = provider_input(json!({
        "responseConstraint": "answerOnly",
        "messages": [{"role": "user", "content": "Summarize the preceding work."}],
        "tools": [{"name": "fixture_tool", "description": "Inspect a fixture.",
            "inputSchema": {"type": "object"}}],
        "hostedTools": []
    }));
    for kind in ["openaiCompatible", "responses", "anthropic"] {
        let prepared = prepare_test_request(&test_profile(kind), &envelope).unwrap();
        let body: Value = serde_json::from_slice(&prepared.body).unwrap();
        assert_eq!(body["tools"].as_array().unwrap().len(), 1);
        assert_eq!(
            body["tool_choice"],
            if kind == "anthropic" {
                json!({"type": "none"})
            } else {
                json!("none")
            }
        );
    }
    assert_eq!(
        prepare_test_request(&test_profile("ollama"), &envelope)
            .unwrap_err()
            .code,
        "provider_tool_choice_unsupported"
    );

    let mut codex = test_profile("responses");
    codex.connection.adapter_id = "openai-codex".into();
    let mut hosted = envelope;
    hosted.hosted_tools.push(LocalProviderHostedTool {
        tool_type: "webSearch".into(),
        provider_tool_type: "web_search".into(),
    });
    let prepared = prepare_test_request(&codex, &hosted).unwrap();
    let body: Value = serde_json::from_slice(&prepared.body).unwrap();
    assert_eq!(body["tools"].as_array().unwrap().len(), 2);
    assert_eq!(body["tool_choice"], "none");
    assert!(!prepared.hosted_web_search_enabled);
}

#[test]
fn deepseek_thinking_execution_omits_unsupported_tool_choice() {
    let mut profile = test_profile("openaiCompatible");
    profile.provider_flavor = Some("deepseek".to_string());
    profile.thinking = Some("enabled".to_string());
    let prepared = prepare_test_request(
        &profile,
        &provider_input(json!({
            "messages": [{ "role": "user", "content": "Execute the confirmed step." }],
            "tools": [{
                "name": "fixture_tool",
                "description": "Execute one fixture action.",
                "inputSchema": { "type": "object", "additionalProperties": false }
            }],
            "hostedTools": []
        })),
    )
    .expect("DeepSeek thinking request must prepare");
    let body: Value =
        serde_json::from_slice(&prepared.body).expect("provider request body must decode");

    assert_eq!(body["thinking"], json!({ "type": "enabled" }));
    assert_eq!(body["tools"].as_array().map(Vec::len), Some(1));
    assert!(body.get("tool_choice").is_none());
}

#[test]
fn current_provider_templates_preserve_supported_thinking_and_tool_parameters() {
    let tools = vec![LlmToolDefinition {
        name: "web_search".into(),
        description: "Search".into(),
        input_schema: json!({"type":"object"}),
    }];
    let mut kimi = test_profile("openaiCompatible");
    kimi.provider_flavor = Some("moonshot".into());
    kimi.model = "kimi-k3".into();
    kimi.reasoning_effort = Some("max".into());
    kimi.thinking = Some("enabled".into());
    let body = openai_compatible_request_body(&kimi, &[], &tools, true);
    assert!(body.get("thinking").is_none());
    assert_eq!(body["reasoning_effort"], "max");
    assert!(body.get("tool_choice").is_none());
    kimi.model = "kimi-k2.7-code".into();
    let body = openai_compatible_request_body(&kimi, &[], &tools, true);
    assert_eq!(body["thinking"], json!({"type":"enabled", "keep":"all"}));
    assert!(body.get("reasoning_effort").is_none());
    assert!(body.get("tool_choice").is_none());
    let mut deepseek = test_profile("anthropic");
    deepseek.provider_flavor = Some("deepseek".into());
    deepseek.thinking = Some("enabled".into());
    deepseek.reasoning_effort = Some("high".into());
    let body = anthropic_stream_request_body(&deepseek, &[], &[]).unwrap();
    assert_eq!(body["thinking"], json!({"type":"enabled"}));
    assert_eq!(body["output_config"], json!({"effort":"high"}));
    let glm = openai_compatible_message(
        &serde_json::from_value(
            json!({"role":"assistant", "content":"", "reasoningContent":"reasoning"}),
        )
        .unwrap(),
        ProviderThinkingCompatibility::Glm,
    );
    assert_eq!(glm["reasoning_content"], "reasoning");
}

#[test]
fn tool_observations_keep_call_results_and_send_pixels_as_separate_visual_input() {
    let call: LocalProviderMessage = serde_json::from_value(json!({"role":"assistant","content":"","toolCalls":[{"callId":"call:observe","providerCallId":"provider-observe","name":"browser.observe","input":{}}]})).unwrap();
    let result: LocalProviderMessage = serde_json::from_value(json!({"role":"tool","content":"observed","toolCallId":"call:observe","providerCallId":"provider-observe"})).unwrap();
    let mut message: LocalProviderMessage = serde_json::from_value(
        json!({"role":"user","content":"Current visual inputs: screenshot"}),
    )
    .unwrap();
    message
        .image_data
        .push(crate::local_agent_api::LocalProviderImage {
            media_type: "image/png".into(),
            base64: "aW1hZ2U=".into(),
        });
    let messages = vec![call, result, message];
    let profile = test_profile("responses");
    let result = responses_request_body(&profile, &messages, &[], &[], false).unwrap();
    assert_eq!(result["input"][0]["type"], "function_call");
    assert_eq!(result["input"][0]["call_id"], "provider-observe");
    assert_eq!(result["input"][1]["type"], "function_call_output");
    assert_eq!(result["input"][1]["call_id"], "provider-observe");
    assert_eq!(result["input"][1]["output"], "observed");
    assert_eq!(result["input"][2]["role"], "user");
    assert_eq!(
        result["input"][2]["content"][1]["image_url"],
        "data:image/png;base64,aW1hZ2U="
    );
    let result = anthropic_stream_request_body(&profile, &messages, &[]).unwrap();
    assert_eq!(
        result["messages"][0]["content"][0]["id"],
        "provider-observe"
    );
    assert_eq!(result["messages"][1]["content"][0]["type"], "tool_result");
    assert_eq!(
        result["messages"][1]["content"][0]["tool_use_id"],
        "provider-observe"
    );
    assert_eq!(result["messages"][1]["content"][0]["content"], "observed");
    assert_eq!(
        result["messages"][2]["content"][1]["source"]["data"],
        "aW1hZ2U="
    );
    let result = openai_compatible_request_body(&profile, &messages, &[], false);
    assert_eq!(result["messages"][1]["role"], "tool");
    assert_eq!(result["messages"][1]["tool_call_id"], "provider-observe");
    assert_eq!(result["messages"][1]["content"], "observed");
    assert_eq!(
        result["messages"][2]["content"][1]["image_url"]["url"],
        "data:image/png;base64,aW1hZ2U="
    );
}

#[test]
fn image_inputs_keep_bytes_and_text_across_provider_surfaces() {
    let mut message: LocalProviderMessage =
        serde_json::from_value(json!({"role":"user","content":"Read this image."})).unwrap();
    message
        .image_data
        .push(crate::local_agent_api::LocalProviderImage {
            media_type: "image/png".into(),
            base64: "aW1hZ2U=".into(),
        });
    let messages = vec![message];
    let profile = test_profile("responses");
    let responses = responses_request_body(&profile, &messages, &[], &[], true).unwrap();
    assert_eq!(
        responses["input"][0]["content"][1]["image_url"],
        "data:image/png;base64,aW1hZ2U="
    );
    let chat = openai_compatible_request_body(&profile, &messages, &[], true);
    assert_eq!(
        chat["messages"][0]["content"][1]["image_url"]["url"],
        "data:image/png;base64,aW1hZ2U="
    );
    let anthropic = anthropic_stream_request_body(&profile, &messages, &[]).unwrap();
    assert_eq!(
        anthropic["messages"][0]["content"][1]["source"]["data"],
        "aW1hZ2U="
    );
    let ollama = ollama_stream_request_body(&profile, &messages, &[]).unwrap();
    assert_eq!(ollama["messages"][0]["images"][0], "aW1hZ2U=");
    assert_eq!(ollama["messages"][0]["content"], "Read this image.");
}
