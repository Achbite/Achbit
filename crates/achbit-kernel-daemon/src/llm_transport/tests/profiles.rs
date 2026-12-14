use super::*;

#[test]
fn gemini_chat_preserves_allowed_effort_in_chat_and_titles() {
    let envelope = provider_input(
        json!({"messages":[{"role":"user","content":"Test"}],"tools":[],"hostedTools":[]}),
    );
    let mut profile = test_profile("openaiCompatible");
    profile.connection.adapter_id = "gemini".into();
    profile.thinking = Some("enabled".into());
    for (model, effort) in [
        ("gemini-4-carbon", "medium"),
        ("gemini-4-argon", "high"),
        ("gemini-4-hydrogen", "xhigh"),
        ("gemini-4-neon", "xhigh"),
    ] {
        profile.model = model.into();
        profile.reasoning_effort = Some(effort.into());
        let request = prepare_test_request(&profile, &envelope).unwrap();
        let body: Value = serde_json::from_slice(&request.body).unwrap();
        assert_eq!(body["reasoning_effort"], effort);
        assert!(body.get("thinking").is_none());
        let title = conversation_title_profile(&profile);
        let request = prepare_test_request(&title, &envelope).unwrap();
        let body: Value = serde_json::from_slice(&request.body).unwrap();
        assert_eq!(body["reasoning_effort"], "low");
        assert!(body.get("thinking").is_none());

        profile.reasoning_effort = Some(if effort == "xhigh" { "max" } else { "xhigh" }.into());
        assert_eq!(
            prepare_test_request(&profile, &envelope).unwrap_err().code,
            "provider_reasoning_effort_unsupported"
        );
    }
    profile.thinking = Some("disabled".into());
    assert_eq!(
        prepare_test_request(&profile, &envelope).unwrap_err().code,
        "provider_thinking_disable_unsupported"
    );
    profile.connection.adapter_id = "custom".into();
    let request = prepare_test_request(&profile, &envelope).unwrap();
    let body: Value = serde_json::from_slice(&request.body).unwrap();
    assert_eq!(body["thinking"]["type"], "disabled");
    assert_eq!(body["reasoning_effort"], "max");
}

#[test]
fn provider_endpoints_preserve_plan_paths_and_anthropic_version() {
    for (base, expected) in [
        (
            "https://api.anthropic.com",
            "https://api.anthropic.com/v1/messages",
        ),
        (
            "https://api.minimax.io/anthropic",
            "https://api.minimax.io/anthropic/v1/messages",
        ),
        (
            "https://api.minimax.io/anthropic/v1/",
            "https://api.minimax.io/anthropic/v1/messages",
        ),
        (
            "https://api.minimax.io/anthropic/v1/messages",
            "https://api.minimax.io/anthropic/v1/messages",
        ),
    ] {
        let mut profile = test_profile("anthropic");
        profile.base_url = Some(base.into());
        assert_eq!(normalize_anthropic_base_url(&profile), expected);
    }
    for base in [
        "https://open.bigmodel.cn/api/coding/paas/v4",
        "https://api.kimi.com/coding/v1",
        "https://coding.dashscope.aliyuncs.com/v1",
        "https://ark.cn-beijing.volces.com/api/coding/v3",
    ] {
        let mut profile = test_profile("openaiCompatible");
        profile.base_url = Some(base.into());
        assert_eq!(
            normalize_openai_base_url(&profile),
            format!("{base}/chat/completions")
        );
    }
}

#[tokio::test]
async fn chat_completions_forwards_session_context_without_changing_body() {
    use axum::{http::HeaderMap, routing::post, Json, Router};
    use std::sync::Mutex;

    let received = Arc::new(Mutex::new(Vec::new()));
    let captured = received.clone();
    let server = Router::new().route("/chat/completions", post(move |headers: HeaderMap, Json(body): Json<Value>| {
        let captured = captured.clone();
        async move {
            captured.lock().unwrap().push((headers, body));
            ([("content-type", "text/event-stream")],
             "data: {\"choices\":[{\"index\":0,\"delta\":{\"content\":\"Ready.\"},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n")
        }
    }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let task = tokio::spawn(async move { axum::serve(listener, server).await.unwrap() });
    let directory = std::env::temp_dir().join(
        crate::utils::new_runtime_ref("provider-context-test")
            .unwrap()
            .replace(':', "-"),
    );
    let usage =
        Arc::new(crate::model_usage::UsageStore::open(&directory.join("usage.sqlite3")).unwrap());
    let mut profile = test_profile("openaiCompatible");
    profile.base_url = Some(format!("http://{address}"));
    profile.api_key = Some("provider-context-test-key".into());
    let client = reqwest::Client::builder()
        .no_proxy()
        .retry(reqwest::retry::never())
        .build()
        .unwrap();
    let cases = [
        Some(("session:first", "agent")),
        Some(("session:first", "agent")),
        Some(("session:second", "agent")),
        Some(("session:first", "contextCompaction")),
        Some(("session:first", "approvalReview")),
        None,
    ];
    let mut expected_body = None;
    for (index, context) in cases.iter().enumerate() {
        let mut envelope = provider_input(json!({
            "messages":[{"role":"user","content":"Continue."}],"tools":[],"hostedTools":[],
        }));
        expected_body = Some(openai_compatible_request_body(
            &profile,
            &envelope.messages,
            &[],
            true,
        ));
        envelope.request_context = context.map(|(session_id, purpose)| ProviderRequestContext {
            session_id: session_id.into(),
            purpose: purpose.into(),
        });
        let request_id = format!("request:{index}");
        let response = local_agent_provider_stream_response(
            client.clone(),
            None,
            profile.clone(),
            test_codex_context("session:codex-context-is-not-generic-identity"),
            envelope,
            request_id.clone(),
            directory.join(index.to_string()),
            json!({"sessionId":context.map(|value| value.0),"runId":"run:one","requestId":request_id,
                "purpose":context.map(|value| value.1)}),
            usage.clone(),
        );
        let bytes = axum::body::to_bytes(response.into_body(), 1024 * 1024)
            .await
            .unwrap();
        let output = String::from_utf8(bytes.to_vec()).unwrap();
        assert!(output.contains("\"type\":\"completed\""), "{output}");
    }
    task.abort();
    let _ = task.await;
    let received = received.lock().unwrap();
    assert_eq!(received.len(), cases.len());
    for ((headers, body), context) in received.iter().zip(cases) {
        assert_eq!(
            headers
                .get("x-achbit-session-id")
                .map(|value| value.to_str().unwrap()),
            context.map(|value| value.0)
        );
        assert_eq!(
            headers
                .get("x-achbit-request-purpose")
                .map(|value| value.to_str().unwrap()),
            context.map(|value| value.1)
        );
        assert!(headers.get("session-id").is_none());
        assert!(headers.get("x-codex-turn-state").is_none());
        assert_eq!(
            body,
            expected_body.as_ref().unwrap(),
            "identity must not rewrite model input"
        );
    }
    drop(received);
    drop(usage);
    std::fs::remove_dir_all(directory).unwrap();
}

#[test]
fn structured_decision_schema_reaches_each_native_provider_request() {
    let schema = json!({"type":"object","additionalProperties":false,"required":["decision","reason"],
        "properties":{"decision":{"type":"string","enum":["allow","deny","ask"]},"reason":{"type":"string"}}});
    let envelope = provider_input(
        json!({"responseConstraint":"answerOnly", "messages":[{"role":"user","content":"Review this operation."}],
        "tools":[],"hostedTools":[],"responseFormat":{"name":"permission_decision","schema":schema}}),
    );
    for kind in ["responses", "openaiCompatible", "anthropic", "ollama"] {
        let prepared = prepare_test_request(&test_profile(kind), &envelope).unwrap();
        let body: Value = serde_json::from_slice(&prepared.body).unwrap();
        let sent = match kind {
            "responses" => &body["text"]["format"]["schema"],
            "openaiCompatible" => &body["response_format"]["json_schema"]["schema"],
            "anthropic" => &body["output_config"]["format"]["schema"],
            _ => &body["format"],
        };
        assert_eq!(sent, &schema, "{kind}");
    }
}

#[test]
fn deepseek_function_summary_preserves_normal_request_rendering() {
    let mut profile = test_profile("responses");
    profile.connection.adapter_id = "deepseek".into();
    let mut envelope = provider_input(json!({
        "messages": [{"role": "user", "content": "Summarize without calling tools."}],
        "tools": [{"name": "fixture_tool", "description": "Inspect a fixture.",
            "inputSchema": {"type": "object"}}],
        "hostedTools": []
    }));
    let normal = prepare_test_request(&profile, &envelope).unwrap();
    envelope.answer_only = true;
    let summary = prepare_test_request(&profile, &envelope).unwrap();
    assert_eq!(summary.body, normal.body);
    assert!(!summary.hosted_web_search_enabled);

    envelope.hosted_tools.push(LocalProviderHostedTool {
        tool_type: "webSearch".into(),
        provider_tool_type: "web_search".into(),
    });
    let hosted = prepare_test_request(&profile, &envelope).unwrap();
    let body: Value = serde_json::from_slice(&hosted.body).unwrap();
    assert_eq!(body["tools"].as_array().unwrap().len(), 2);
    assert_eq!(body["tool_choice"], "none");
    assert!(!hosted.hosted_web_search_enabled);

    // Approval review retains an empty catalog, not the conversation tools.
    envelope.tools.clear();
    envelope.hosted_tools.clear();
    let review = prepare_test_request(&profile, &envelope).unwrap();
    let body: Value = serde_json::from_slice(&review.body).unwrap();
    assert!(body.get("tools").is_none());
}

#[test]
fn moonshot_keeps_literal_file_text_even_if_it_looks_like_a_frozen_search_result() {
    let mut profile = test_profile("openaiCompatible");
    profile.provider_flavor = Some("moonshot".into());
    profile.model = "kimi-k3".into();
    let envelope = json!({"outcome":"completed","output":{"provider":"kimi-formula","providerContent":"opaque"}}).to_string();
    let messages = serde_json::from_value::<Vec<LocalProviderMessage>>(json!([
        {"role":"assistant","content":"","toolCalls":[
            {"callId":"read","providerCallId":"read","name":"fs_read","input":{}},
            {"callId":"search","providerCallId":"search","name":"web_search","input":{}}
        ]},
        {"role":"tool","toolCallId":"read","providerCallId":"read","content":envelope},
        {"role":"tool","toolCallId":"search","providerCallId":"search","content":envelope},
    ]))
    .unwrap();
    let body = openai_compatible_request_body(&profile, &messages, &[], false);
    assert_eq!(body["messages"][1]["content"], envelope);
    assert_eq!(body["messages"][2]["content"], "opaque");
}

#[test]
fn subscription_and_api_presets_reach_their_native_request_contracts() {
    let root = std::env::temp_dir().join(
        crate::new_runtime_ref("model-wire-test")
            .unwrap()
            .replace(':', "-"),
    );
    let mut gui = GuiState::open_at(&root).unwrap();
    let adapters = crate::model_connections::adapter_descriptors();
    let client = reqwest::Client::new();
    for (adapter_id, model_id) in [
        ("openai", "gpt-6.1-sol"),
        ("openai", "gpt-6.1-terra"),
        ("zhipu", "glm-5.3"),
        ("zhipu", "glm-5.4"),
        ("zai", "glm-5.3-flashx"),
        ("glm-coding", "glm-5.3-flash"),
        ("moonshot-cn", "kimi-k3.1-pro"),
        ("minimax", "MiniMax-M4"),
        ("gemini", "gemini-4-neon"),
        ("dashscope", "qwen3.8-flash"),
        ("glm-coding", "glm-5.3"),
        ("zai-coding", "glm-5.3"),
        ("moonshot", "kimi-k3"),
        ("kimi-coding", "k3.1-pro"),
        ("kimi-coding-global", "k3-256k"),
        ("minimax-coding", "MiniMax-M3.1-Flash"),
        ("anthropic", "claude-opus-5-5"),
        ("anthropic", "claude-fable-5-2"),
        ("anthropic", "claude-sonnet-5-5"),
        ("anthropic", "claude-haiku-5-5"),
        ("gemini", "gemini-4-carbon"),
        ("gemini", "gemini-4-argon"),
        ("gemini", "gemini-4-hydrogen"),
    ] {
        let adapter = adapters
            .as_array()
            .unwrap()
            .iter()
            .find(|a| a["id"] == adapter_id)
            .unwrap();
        let mut preset = adapter["models"]
            .as_array()
            .unwrap()
            .iter()
            .find(|m| m["model"] == model_id)
            .unwrap()
            .clone();
        let id = format!("wire:{adapter_id}:{model_id}");
        preset["id"] = json!(id);
        preset["connectionId"] = json!(id);
        let mut document = crate::model_connections::document(&gui).unwrap();
        document["connections"].as_array_mut().unwrap().push(json!({
            "id":id,"name":adapter_id,"adapterId":adapter_id,
            "billingMode":adapter["billingModes"][0],"baseUrl":adapter["defaultBaseUrl"],
            "credentialKind":"apiKey","credentialRef":format!("local-secret:{id}"),
        }));
        document["profiles"]
            .as_array_mut()
            .unwrap()
            .push(preset.clone());
        let changes = [(id.clone(), Some("fixture-plan-or-api-key".into()))].into();
        crate::model_connections::store(&mut gui, document, Some(changes)).unwrap();
        let resolved = resolve_llm_profile(&gui, Some(&id)).unwrap();
        assert_eq!(resolved.model, model_id);
        assert!(
            resolved.context_window_tokens.unwrap()
                > u64::from(resolved.max_output_tokens.unwrap())
        );
        assert_eq!(resolved.image_input, model_id != "glm-5.3");
        let envelope = provider_input(
            json!({"messages":[{"role":"user","content":"Inspect the project"}],
            "tools":[{"name":"fs_read","description":"Read","inputSchema":{"type":"object","properties":{"path":{"type":"string"}}}}],"hostedTools":[]}),
        );
        // Each advertised protocol must preserve the model, tool definition and effort.
        for protocol in adapter["protocols"].as_array().unwrap() {
            // GPT-6 tool calling uses the preset's Responses protocol.
            if adapter_id == "openai" && protocol != "responses" {
                continue;
            }
            let mut profile = resolved.clone();
            profile.kind = protocol.as_str().unwrap().into();
            let prepared = prepare_test_request(&profile, &envelope).unwrap();
            let request = build_provider_request(&client, &profile, &prepared)
                .unwrap()
                .build()
                .unwrap();
            assert!(request
                .url()
                .as_str()
                .starts_with(adapter["defaultBaseUrl"].as_str().unwrap()));
            let body: Value = serde_json::from_slice(&prepared.body).unwrap();
            assert_eq!(body["model"], model_id);
            if model_id == "qwen3.8-flash" {
                assert_eq!(body["enable_thinking"], true);
                assert!(body.get("reasoning_effort").is_none());
            }
            assert_eq!(body["tools"].as_array().unwrap().len(), 1);
            let effort = match protocol.as_str().unwrap() {
                "responses" => &body["reasoning"]["effort"],
                "anthropic" => {
                    assert_eq!(body["thinking"]["type"], "adaptive");
                    &body["output_config"]["effort"]
                }
                _ => &body["reasoning_effort"],
            };
            assert_eq!(
                effort, &preset["reasoningEffort"],
                "{adapter_id} {protocol}"
            );
            assert_eq!(
                request.headers()[if protocol == "anthropic" {
                    "x-api-key"
                } else {
                    "authorization"
                }],
                if protocol == "anthropic" {
                    "fixture-plan-or-api-key"
                } else {
                    "Bearer fixture-plan-or-api-key"
                }
            );
            assert!(request.headers().get("ChatGPT-Account-Id").is_none());
        }
    }
    drop(gui);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn current_reasoning_models_keep_explicit_choices_and_use_valid_title_requests() {
    for (adapter, flavor, model, kind) in [
        ("openai", "openai", "gpt-6.1-sol", "responses"),
        ("openai-codex", "openai", "gpt-6-astra", "responses"),
        ("glm-coding", "zhipu", "glm-5.3", "openaiCompatible"),
        ("moonshot", "moonshot", "kimi-k3", "openaiCompatible"),
        ("moonshot", "moonshot", "kimi-k3.1-pro", "openaiCompatible"),
        (
            "moonshot",
            "moonshot",
            "kimi-k3.1-pro-highspeed",
            "openaiCompatible",
        ),
        ("kimi-coding", "moonshot", "k3.1-pro", "responses"),
        ("kimi-coding", "moonshot", "k3.1-pro", "anthropic"),
        (
            "minimax-coding",
            "openai",
            "MiniMax-M3.1-Flash",
            "anthropic",
        ),
    ] {
        let mut profile = test_profile(kind);
        profile.connection.adapter_id = adapter.into();
        profile.provider_flavor = Some(flavor.into());
        profile.model = model.into();
        profile.context_window_tokens = Some(16_384);
        profile.max_output_tokens = Some(8192);
        profile.thinking = Some("enabled".into());
        profile.reasoning_effort = Some("max".into());
        let title = conversation_title_profile(&profile);
        assert_eq!(title.thinking.as_deref(), Some("enabled"), "{model}");
        assert_eq!(title.reasoning_effort.as_deref(), Some("low"), "{model}");
        assert_eq!(title.max_output_tokens, Some(2048));
        assert_eq!(profile.reasoning_effort.as_deref(), Some("max"));
    }
    let mut fixed = test_profile("responses");
    fixed.model = "kimi-for-coding-highspeed".into();
    fixed.provider_flavor = Some("moonshot".into());
    fixed.thinking = Some("enabled".into());
    let title = conversation_title_profile(&fixed);
    let body = responses_request_body(&title, &[], &[], &[], true).unwrap();
    assert_eq!(body["reasoning"]["effort"], "none");
    assert_eq!(body["max_output_tokens"], 256);
    for model in ["gpt-6.1-terra", "gpt-6-luna"] {
        let mut profile = test_profile("responses");
        profile.model = model.into();
        profile.thinking = Some("enabled".into());
        profile.reasoning_effort = Some("high".into());
        profile.temperature = Some(0.7);
        let body = responses_request_body(&profile, &[], &[], &[], true).unwrap();
        assert!(body.get("temperature").is_none());
        profile.thinking = Some("disabled".into());
        let body = responses_request_body(&profile, &[], &[], &[], true).unwrap();
        assert_eq!(body["reasoning"]["effort"], "none");
        assert_eq!(body["temperature"], 0.7);
        let body = openai_compatible_request_body(&profile, &[], &[], true);
        assert_eq!(body["reasoning_effort"], "none");
        assert_eq!(body["max_completion_tokens"], 512);
        assert!(body.get("thinking").is_none());
        assert!(body.get("max_tokens").is_none());
    }
    for model in ["k3.1-pro", "k3", "k3-256k", "kimi-for-coding"] {
        let mut profile = test_profile("openaiCompatible");
        profile.provider_flavor = Some("moonshot".into());
        profile.model = model.into();
        profile.reasoning_effort = Some("high".into());
        profile.thinking = Some("enabled".into());
        let body = openai_compatible_request_body(&profile, &[], &[], true);
        assert_eq!(body["reasoning_effort"], "high", "{model}");
        profile.thinking = Some("disabled".into());
        let body = openai_compatible_request_body(&profile, &[], &[], true);
        assert_eq!(
            body["reasoning_effort"], "none",
            "explicit disable must not silently enable reasoning"
        );
        let body = responses_request_body(&profile, &[], &[], &[], true).unwrap();
        assert_eq!(body["reasoning"]["effort"], "none");
    }
}

#[test]
fn minimax_uses_adaptive_thinking_and_preserves_the_selected_effort() {
    let mut profile = test_profile("anthropic");
    profile.connection.adapter_id = "minimax-coding-cn".into();
    profile.model = "MiniMax-M3.1-Flash".into();
    profile.thinking = Some("enabled".into());
    profile.reasoning_effort = Some("max".into());
    let body = anthropic_stream_request_body(&profile, &[], &[]).unwrap();
    assert_eq!(body["thinking"], json!({"type":"adaptive"}));
    assert_eq!(body["output_config"]["effort"], "max");
    profile.thinking = Some("disabled".into());
    let body = anthropic_stream_request_body(&profile, &[], &[]).unwrap();
    assert_eq!(body["thinking"], json!({"type":"disabled"}), "an explicit selection must reach the provider, including its original unsupported-mode error");
}

#[test]
fn native_pdf_encodes_original_bytes_only_at_the_chat_transport_boundary() {
    let mut message: LocalProviderMessage = serde_json::from_value(json!({"role":"user", "content":"Read both attachments.",
        "files":[{"workspaceId":"workspace:pdf", "logicalPath":"source.pdf", "mediaType":"application/pdf", "displayName":"source.pdf"}]})).unwrap();
    message
        .image_data
        .push(crate::local_agent_api::LocalProviderImage {
            media_type: "image/png".into(),
            base64: "aW1hZ2U=".into(),
        });
    message
        .file_data
        .push(crate::local_agent_api::LocalProviderFile {
            media_type: "application/pdf".into(),
            filename: "source.pdf".into(),
            base64: "JVBERi0xLjc=".into(),
        });
    let logical = serde_json::to_value(&message).unwrap();
    assert_eq!(logical["files"][0]["logicalPath"], "source.pdf");
    assert!(logical.get("fileData").is_none());
    assert!(!logical.to_string().contains("JVBERi0xLjc="));
    let mut profile = test_profile("openaiCompatible");
    profile.file_input_media_types = vec!["application/pdf".into()];
    let envelope = ProviderRequestInput {
        request_context: None,
        answer_only: false,
        response_format: None,
        messages: vec![message],
        tools: vec![],
        hosted_tools: vec![],
    };
    let prepared = prepare_provider_request(&profile, &envelope, None).unwrap();
    let body: Value = serde_json::from_slice(&prepared.body).unwrap();
    assert_eq!(
        body["messages"][0]["content"],
        json!([
            {"type":"text", "text":"Read both attachments."},
            {"type":"image_url", "image_url":{"url":"data:image/png;base64,aW1hZ2U="}},
            {"type":"file", "file":{"filename":"source.pdf", "file_data":"data:application/pdf;base64,JVBERi0xLjc="}}
        ])
    );
    profile.file_input_media_types.clear();
    assert_eq!(
        prepare_provider_request(&profile, &envelope, None)
            .unwrap_err()
            .code,
        "provider_file_input_unsupported"
    );
    for kind in ["responses", "anthropic", "ollama"] {
        profile.kind = kind.into();
        assert_eq!(
            prepare_provider_request(&profile, &envelope, None)
                .unwrap_err()
                .code,
            "provider_file_input_unsupported"
        );
    }
}
