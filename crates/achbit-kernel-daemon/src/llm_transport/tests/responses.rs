use super::*;

#[test]
fn conversation_title_disables_deepseek_responses_reasoning_explicitly() {
    let mut profile = test_profile("responses");
    profile.connection.adapter_id = "deepseek".into();
    profile.provider_flavor = Some("deepseek".into());
    profile.thinking = Some("enabled".into());
    profile.reasoning_effort = Some("max".into());
    let selected = conversation_title_profile(&profile);
    let prepared = prepare_test_request(
        &selected,
        &provider_input(json!({
            "messages":[{"role":"user","content":"Name this task"}],"tools":[],"hostedTools":[]
        })),
    )
    .unwrap();
    let body: Value = serde_json::from_slice(&prepared.body).unwrap();
    assert_eq!(body["reasoning"]["effort"], "none");
    assert_eq!(body["max_output_tokens"], 256);
    assert!(body.get("tools").is_none());
    assert_eq!(profile.thinking.as_deref(), Some("enabled"));
    assert_eq!(profile.reasoning_effort.as_deref(), Some("max"));
}

#[tokio::test]
async fn codex_affinity_uses_session_identity_and_first_turn_token() {
    use axum::{http::HeaderMap, routing::post, Json, Router};
    use std::sync::Mutex;

    let received = Arc::new(Mutex::new(Vec::new()));
    let captured = received.clone();
    let server = Router::new().route("/responses", post(move |headers: HeaderMap, Json(body): Json<Value>| {
        let captured = captured.clone();
        async move {
            let mut received = captured.lock().unwrap();
            received.push((headers, body));
            let token = if received.len() == 1 { "first-route" } else { "later-route" };
            ([("content-type", "text/event-stream"), ("x-codex-turn-state", token)],
             "data: {\"type\":\"response.completed\",\"response\":{\"usage\":{\"input_tokens\":12,\"output_tokens\":0,\"input_tokens_details\":{\"cached_tokens\":8,\"cache_write_tokens\":4}}}}\n\n")
        }
    }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let task = tokio::spawn(async move { axum::serve(listener, server).await.unwrap() });
    let directory = std::env::temp_dir().join(format!(
        "achbit-codex-{}",
        crate::utils::new_runtime_ref("test")
            .unwrap()
            .replace(':', "-")
    ));
    let usage =
        Arc::new(crate::model_usage::UsageStore::open(&directory.join("usage.sqlite3")).unwrap());
    let mut profile = test_profile("responses");
    profile.connection.adapter_id = "openai-codex".into();
    profile.connection.base_url = format!("http://{address}");
    profile.api_key = Some("test-provider-key".into());
    profile.account_id = Some("test-account".into());
    let context = test_codex_context("session:conversation");
    let client = crate::provider_transport::ProviderTransport::new()
        .unwrap()
        .client;
    for n in 0..3 {
        let mut envelope = provider_input(
            json!({"messages":[{"role":"user","content":"Continue."}],"tools":[],"hostedTools":[]}),
        );
        envelope.request_context = Some(ProviderRequestContext {
            session_id: "session:conversation".into(),
            purpose: "agent".into(),
        });
        let response = local_agent_provider_stream_response(
            client.clone(),
            None,
            profile.clone(),
            context.clone(),
            envelope,
            format!("request:{n}"),
            directory.join(n.to_string()),
            json!({"sessionId":"session:conversation","runId":"run:one","requestId":format!("request:{n}")}),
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
    assert_eq!(received.len(), 3);
    for (i, (headers, body)) in received.iter().enumerate() {
        assert_eq!(headers["session-id"], "session:conversation");
        assert!(headers.get("x-achbit-session-id").is_none());
        assert!(headers.get("x-achbit-request-purpose").is_none());
        assert_eq!(body["prompt_cache_key"], "session:conversation");
        assert_eq!(
            headers
                .get("x-codex-turn-state")
                .map(|v| v.to_str().unwrap()),
            if i == 0 { None } else { Some("first-route") }
        );
        assert_eq!(
            body, &received[0].1,
            "routing state must not rewrite context"
        );
    }
    drop(received);
    let db = rusqlite::Connection::open(directory.join("usage.sqlite3")).unwrap();
    let records = db
        .prepare("SELECT record FROM provider_usage")
        .unwrap()
        .query_map([], |row| row.get::<_, String>(0))
        .unwrap()
        .map(|row| serde_json::from_str::<Value>(&row.unwrap()).unwrap())
        .collect::<Vec<_>>();
    assert_eq!(records.len(), 3);
    for record in records {
        assert!(record["completedAt"].as_u64().unwrap() >= record["startedAt"].as_u64().unwrap());
        assert!(record["durationMs"].as_f64().unwrap() > 0.0);
        assert_eq!(record["inputTokens"], 12);
        assert_eq!(record["cacheReadTokens"], 8);
    }
    drop(db);
    let mut public_profile = test_profile("responses");
    public_profile.api_key = Some("public-api-test-key".into());
    let mut public_envelope = provider_input(json!({"messages":[],"tools":[],"hostedTools":[]}));
    public_envelope.request_context = Some(ProviderRequestContext {
        session_id: "session:conversation".into(),
        purpose: "agent".into(),
    });
    let public =
        prepare_provider_request(&public_profile, &public_envelope, Some(&context)).unwrap();
    let public_request = build_provider_request(&client, &public_profile, &public)
        .unwrap()
        .build()
        .unwrap();
    assert!(public_request.headers().get("session-id").is_none());
    assert!(public_request
        .headers()
        .get("x-achbit-session-id")
        .is_none());
    assert!(public_request
        .headers()
        .get("x-achbit-request-purpose")
        .is_none());
    assert!(public_request.headers().get("x-codex-turn-state").is_none());
    assert_eq!(
        serde_json::from_slice::<Value>(&public.body).unwrap()["prompt_cache_key"],
        "session:conversation"
    );
    drop(usage);
    std::fs::remove_dir_all(directory).unwrap();
}

#[test]
fn qwen4_dashscope_thinking_and_tool_replay_use_chat_fields() {
    let adapters = crate::model_connections::adapter_descriptors();
    let qwen = |id: &str| {
        adapters
            .as_array()
            .unwrap()
            .iter()
            .find(|a| a["id"] == id)
            .unwrap()["models"]
            .as_array()
            .unwrap()
    };
    let preset = qwen("dashscope")
        .iter()
        .find(|m| m["model"] == "qwen4-max")
        .unwrap();
    assert_eq!(preset["imageInput"], true);
    assert_eq!(preset["contextWindowTokens"], 512_000);
    assert_eq!(preset["maxOutputTokens"], 131_072);
    assert_eq!(preset["thinking"], "enabled");
    assert_eq!(preset["reasoningEffort"], "high");
    assert!(qwen("dashscope")
        .iter()
        .any(|m| m["model"] == "qwen3.7-plus"));
    for id in ["dashscope-coding", "dashscope-token"] {
        assert!(!qwen(id).iter().any(|m| m["model"] == "qwen4-max"));
    }
    let mut profile = test_profile("openaiCompatible");
    profile.model = "qwen4-max".into();
    profile.connection.adapter_id = "dashscope".into();
    profile.thinking = Some("enabled".into());
    let history = provider_input(json!({
        "messages":[
            {"role":"user","content":"Use the tool."},
            {"role":"assistant","content":"","reasoningContent":"original provider text",
             "toolCalls":[{"callId":"call:1","providerCallId":"qwen-call","name":"lookup","input":{}}]},
            {"role":"tool","content":"10","providerCallId":"qwen-call"}],
        "tools":[],"hostedTools":[]
    }));
    let body = |profile: &ResolvedLlmProfile| -> Value {
        serde_json::from_slice(&prepare_test_request(profile, &history).unwrap().body).unwrap()
    };
    for effort in ["low", "high", "xhigh"] {
        profile.reasoning_effort = Some(effort.into());
        let wire = body(&profile);
        assert_eq!(wire["enable_thinking"], true);
        assert_eq!(wire["reasoning_effort"], effort);
        assert!(wire.get("thinking").is_none());
        assert!(wire.get("thinking_display").is_none());
        assert_eq!(
            wire["messages"][1]["reasoning_content"],
            "original provider text"
        );
        assert!(wire["messages"][1].get("reasoning").is_none());
        assert_eq!(wire["messages"][2]["tool_call_id"], "qwen-call");
    }
    profile.reasoning_effort = Some("max".into());
    assert_eq!(
        prepare_test_request(&profile, &history).unwrap_err().code,
        "provider_reasoning_effort_unsupported"
    );
    profile.thinking = Some("disabled".into());
    let wire = body(&profile);
    assert_eq!(wire["enable_thinking"], false);
    assert!(wire.get("reasoning_effort").is_none());
    profile.connection.adapter_id = "custom".into();
    let wire = body(&profile);
    assert!(wire.get("enable_thinking").is_none());
    assert_eq!(wire["messages"][1]["reasoning"], "original provider text");
}

#[test]
fn gpt_astra_and_sol_use_route_defaults_and_only_calls_tools_over_responses() {
    let descriptors = crate::model_connections::adapter_descriptors();
    for (adapter, model, context, effort) in [
        ("openai", "gpt-6.3-astra", 512_000, "medium"),
        ("openai-codex", "gpt-6.3-astra", 512_000, "medium"),
        ("openai", "gpt-6.2-astra", 512_000, "medium"),
        ("openai", "gpt-6.2-sol", 512_000, "medium"),
        ("openai-codex", "gpt-6.2-astra", 512_000, "low"),
        ("openai-codex", "gpt-6.2-sol", 512_000, "low"),
    ] {
        let route = descriptors
            .as_array()
            .unwrap()
            .iter()
            .find(|a| a["id"] == adapter)
            .unwrap();
        let preset = route["models"]
            .as_array()
            .unwrap()
            .iter()
            .find(|m| m["model"] == model)
            .unwrap();
        assert_eq!(preset["contextWindowTokens"], context);
        assert_eq!(preset["reasoningEffort"], effort);
        assert_eq!(preset["maxOutputTokens"], 128_000);
        let mut profile = test_profile("responses");
        profile.model = model.into();
        profile.connection.adapter_id = adapter.into();
        profile.thinking = Some("enabled".into());
        profile.reasoning_effort = Some("max".into());
        profile.temperature = Some(0.4);
        let mut envelope = provider_input(json!({
            "messages":[{"role":"user","content":"Look up the result."}],
            "tools":[{"name":"lookup","description":"Look up a result","inputSchema":{"type":"object"}}],
            "hostedTools":[]
        }));
        let prepared = prepare_test_request(&profile, &envelope).unwrap();
        let body: Value = serde_json::from_slice(&prepared.body).unwrap();
        assert_eq!(body["reasoning"]["effort"], "max");
        assert_eq!(body["tools"][0]["name"], "lookup");
        assert!(body.get("temperature").is_none());
        assert_eq!(
            conversation_title_profile(&profile)
                .reasoning_effort
                .as_deref(),
            Some("low")
        );
        profile.thinking = Some("disabled".into());
        assert_eq!(
            prepare_test_request(&profile, &envelope).unwrap_err().code,
            "provider_thinking_disable_unsupported"
        );
        if adapter == "openai" {
            profile.thinking = Some("enabled".into());
            profile.kind = "openaiCompatible".into();
            assert_eq!(
                prepare_test_request(&profile, &envelope).unwrap_err().code,
                "provider_tool_protocol_unsupported"
            );
            envelope.tools.clear();
            let prepared = prepare_test_request(&profile, &envelope).unwrap();
            let body: Value = serde_json::from_slice(&prepared.body).unwrap();
            assert_eq!(body["reasoning_effort"], "max");
            assert!(body.get("temperature").is_none());
        }
    }
}

#[test]
fn responses_policy_follows_the_captured_provider_route() {
    let mut profile = test_profile("responses");
    profile.connection.adapter_id = "deepseek".into();
    profile.provider_flavor = Some("deepseek".into());
    profile.reasoning_effort = Some("max".into());
    let mut input = provider_input(json!({"messages":[
        {"role":"system","content":"Preamble"}, {"role":"system","content":"<rules>Read first</rules>"},
        {"role":"user","content":"Inspect"}], "tools":[], "hostedTools":[]}));
    input.request_context = Some(ProviderRequestContext {
        session_id: "session:coding".into(),
        purpose: "agent".into(),
    });
    let deepseek: Value =
        serde_json::from_slice(&prepare_test_request(&profile, &input).unwrap().body).unwrap();
    assert_eq!(deepseek["input"][0]["role"], "system");
    assert_eq!(
        deepseek["input"][0]["content"],
        "Preamble\n\n<rules>Read first</rules>"
    );
    for field in ["store", "prompt_cache_key", "include", "temperature"] {
        assert!(deepseek.get(field).is_none(), "{field}");
    }
    assert_eq!(deepseek["reasoning"], json!({"effort":"max"}));
    profile.connection.adapter_id = "openai".into();
    profile.provider_flavor = Some("openai".into());
    let openai: Value =
        serde_json::from_slice(&prepare_test_request(&profile, &input).unwrap().body).unwrap();
    assert_eq!(openai["input"][0]["role"], "developer");
    assert_eq!(
        openai["input"][0]["content"],
        deepseek["input"][0]["content"]
    );
    assert_eq!(openai["store"], false);
    assert_eq!(openai["prompt_cache_key"], "session:coding");
    assert_eq!(
        openai["reasoning"],
        json!({"effort":"max","summary":"auto"})
    );
    assert_eq!(openai["include"], json!(["reasoning.encrypted_content"]));
    assert_eq!(openai["input"][1], deepseek["input"][1]);
}

#[test]
fn native_anthropic_content_is_replayed_once_and_cannot_cross_protocols() {
    let native = json!({"apiSurface":"anthropicMessages","content":[
        {"type":"thinking","thinking":"first","signature":"opaque-a"},
        {"type":"text","text":"Inspect."},
        {"type":"redacted_thinking","data":"opaque-redacted"},
        {"type":"tool_use","id":"native:one","name":"read","input":{"path":"one"}},
        {"type":"thinking","thinking":"second","signature":"opaque-b"}
    ]});
    let envelope = provider_input(json!({"messages":[
        {"role":"assistant","content":"Display projection","reasoningContent":"firstsecond","providerReplay":native,
            "toolCalls":[{"callId":"logical:one","providerCallId":"native:one","name":"read","input":{"path":"one"}}]},
        {"role":"tool","content":"Original failure.","toolCallId":"logical:one","providerCallId":"native:one","toolOutcome":"failed"}
    ],"tools":[],"hostedTools":[]}));
    let original = serde_json::to_value(&envelope.messages).unwrap();
    let mut profile = test_profile("anthropic");
    profile.connection.adapter_id = "anthropic".into();
    let body: Value =
        serde_json::from_slice(&prepare_test_request(&profile, &envelope).unwrap().body).unwrap();
    assert_eq!(body["messages"][0]["content"], native["content"]);
    assert_eq!(body["messages"][1]["content"][0]["is_error"], true);
    assert_eq!(serde_json::to_value(&envelope.messages).unwrap(), original);
    profile.kind = "responses".into();
    assert_eq!(
        prepare_test_request(&profile, &envelope).unwrap_err().code,
        "provider_native_replay_source_mismatch"
    );
}

#[test]
fn responses_policies_join_only_leading_plain_text_and_preserve_later_context() {
    let mut envelope = provider_input(json!({"messages":[
        {"role":"system","content":"Identity."},
        {"role":"system","content":"Active tools."},
        {"role":"user","content":"Inspect the project."},
        {"role":"assistant","content":"","toolCalls":[{"callId":"c1","providerCallId":"p1","name":"read","input":{"path":"README.md"}}]},
        {"role":"tool","content":"File contents.","toolCallId":"c1","providerCallId":"p1"},
        {"role":"system","content":"New workspace."},
        {"role":"user","content":"Continue."}
    ],"tools":[],"hostedTools":[]}));
    let generic = test_profile("responses");
    let plain = responses_input(&envelope.messages).unwrap();
    let encode = |profile: &ResolvedLlmProfile, messages: &[LocalProviderMessage]| {
        responses_request_body(profile, messages, &[], &[], true).unwrap()["input"].clone()
    };
    let mut expected = plain.clone();
    expected.remove(1);
    expected[0]["content"] = json!("Identity.\n\nActive tools.");
    expected[4]["content"] = json!("New workspace.");
    let mut deepseek = generic.clone();
    deepseek.provider_flavor = Some("deepseek".into());
    assert_eq!(encode(&deepseek, &envelope.messages), json!(expected));
    expected[0]["role"] = json!("developer");
    expected[4]["role"] = json!("developer");
    assert_eq!(encode(&generic, &envelope.messages), json!(expected));
    envelope.messages[1]
        .image_data
        .push(crate::local_agent_api::LocalProviderImage {
            media_type: "image/png".into(),
            base64: "abc".into(),
        });
    let mixed = responses_input(&envelope.messages).unwrap();
    let mut expected = mixed.clone();
    expected[0]["content"] = json!("Identity.");
    expected[5]["content"] = json!("New workspace.");
    assert_eq!(encode(&deepseek, &envelope.messages), json!(expected));
    for index in [0, 1, 5] {
        expected[index]["role"] = json!("developer");
    }
    assert_eq!(encode(&generic, &envelope.messages), json!(expected));
    assert_eq!(
        expected[1]["content"], mixed[1]["content"],
        "multimodal content is never flattened or dropped"
    );
}

#[test]
fn responses_request_enables_hosted_search_and_replays_provider_item_unchanged() {
    let mut profile = test_profile("responses");
    profile.provider_flavor = Some("deepseek".to_string());
    profile.base_url = Some("https://api.deepseek.com".to_string());
    profile.hosted_web_search = Some("web_search".to_string());
    let item = json!({
        "type": "web_search_call",
        "id": "ws_1",
        "status": "completed",
        "action": { "type": "search", "queries": ["current compiler release"] },
    });
    let failed_item = json!({
        "type": "web_search_call",
        "id": "ws_2",
        "status": "failed",
        "action": { "type": "open_page", "url": "https://example.com/unavailable" },
    });
    let item_without_action = json!({
        "type": "web_search_call",
        "id": "ws_3",
        "status": "completed",
    });
    let prepared = prepare_test_request(
        &profile,
        &provider_input(json!({
            "messages": [
                { "role": "user", "content": "Find the current release." },
                {
                    "role": "assistant",
                    "content": "The current release is available.",
                    "providerItems": [item.clone(), failed_item.clone(), item_without_action.clone()]
                }
            ],
            "tools": [],
            "hostedTools": [{
                "type": "webSearch",
                "providerToolType": "web_search"
            }]
        })),
    )
    .expect("Responses request must prepare");
    let body: Value = serde_json::from_slice(&prepared.body).expect("Responses body must decode");

    assert_eq!(prepared.kind, ProviderStreamKind::Responses);
    assert!(prepared.hosted_web_search_enabled);
    assert_eq!(body["tools"], json!([{ "type": "web_search" }]));
    assert_eq!(body["input"][1], item);
    assert_eq!(body["input"][2], failed_item);
    assert_eq!(body["input"][3], item_without_action);
    assert_eq!(body["input"][4]["role"], "assistant");
    assert_eq!(
        normalize_responses_base_url(&profile),
        "https://api.deepseek.com/responses"
    );
}

#[test]
fn responses_request_replays_ordered_native_items_and_provider_call_identity() {
    let native_items = vec![
        json!({
            "type": "message",
            "id": "msg_intro",
            "role": "assistant",
            "status": "completed",
            "content": [{ "type": "output_text", "text": "I will inspect it." }],
        }),
        json!({
            "type": "web_search_call",
            "id": "ws_1",
            "status": "completed",
            "action": { "type": "search", "queries": ["current compiler release"] },
        }),
        json!({
            "type": "function_call",
            "id": "fc_1",
            "call_id": "provider-call:read",
            "name": "fs_read",
            "arguments": "{\"path\":\"README.md\"}",
            "status": "completed",
        }),
    ];
    let blocks = native_items
        .iter()
        .enumerate()
        .map(
            |(output_index, item)| match item["type"].as_str().unwrap() {
                "message" => json!({
                    "outputIndex": output_index,
                    "kind": "narrative",
                    "narrativeId": "narrative:intro",
                    "item": item,
                }),
                "web_search_call" => json!({
                    "outputIndex": output_index,
                    "kind": "providerHosted",
                    "activityId": "activity:search",
                    "providerCallId": "ws_1",
                    "providerToolType": "web_search",
                    "item": item,
                }),
                "function_call" => json!({
                    "outputIndex": output_index,
                    "kind": "toolCall",
                    "callId": "logical-call:read",
                    "providerCallId": "provider-call:read",
                    "toolName": "fs.read",
                    "item": item,
                }),
                _ => unreachable!(),
            },
        )
        .collect::<Vec<_>>();
    let prepared = prepare_test_request(
        &test_profile("responses"),
        &provider_input(json!({
            "messages": [
                { "role": "user", "content": "Inspect it." },
                {
                    "role": "assistant",
                    "content": "",
                    "providerOutputBlocks": blocks,
                },
                {
                    "role": "tool",
                    "content": "{\"ok\":true}",
                    "toolCallId": "logical-call:read",
                    "providerCallId": "provider-call:read",
                }
            ],
            "tools": [],
            "hostedTools": [],
        })),
    )
    .expect("ordered Responses replay must prepare");
    let body: Value = serde_json::from_slice(&prepared.body).unwrap();
    let input = body["input"].as_array().unwrap();

    assert_eq!(&input[1..4], native_items.as_slice());
    assert_eq!(
        input[4],
        json!({
            "type": "function_call_output",
            "call_id": "provider-call:read",
            "output": "{\"ok\":true}",
        })
    );
}

#[test]
fn codex_reasoning_replay_omits_status_without_mutating_native_facts() {
    let item = json!({"type":"reasoning", "id":"rs_history", "status":"completed",
        "summary":[{"type":"summary_text", "text":"Inspect the project."}],
        "content":[{"type":"reasoning_text", "text":"Retained content."}],
        "encrypted_content":"opaque-reasoning"});
    let messages: Vec<LocalProviderMessage> = serde_json::from_value(json!([
        {"role":"system", "content":"Summarize the conversation."},
        {"role":"user", "content":"Continue."},
        {"role":"assistant", "content":"", "providerOutputBlocks":[{
            "outputIndex":0, "kind":"reasoning", "item":item
        }]}
    ]))
    .unwrap();
    let mut profile = test_profile("responses");
    let generic = responses_request_body(&profile, &messages, &[], &[], true).unwrap();
    assert_eq!(generic["input"][2], item);
    profile.connection.adapter_id = "openai-codex".into();
    let codex = responses_request_body(&profile, &messages, &[], &[], true).unwrap();
    let mut expected = item.clone();
    expected.as_object_mut().unwrap().remove("status");
    assert_eq!(codex["input"][1], expected);
    assert_eq!(
        messages[2].provider_output_blocks.as_ref().unwrap()[0]["item"],
        item
    );
    assert_eq!(codex["instructions"], "Summarize the conversation.");
}

#[test]
fn responses_replays_rejected_raw_arguments_and_result_without_repair() {
    let item = json!({"type":"function_call","call_id":"native:bad","name":"fs_read","arguments":"{\"path\":","status":"completed"});
    let rejection = json!({"status":"inputRejected","executed":false,"error":{"code":"provider_tool_call_arguments_invalid","message":"Invalid JSON object."}}).to_string();
    let prepared = prepare_test_request(&test_profile("responses"), &provider_input(json!({
        "messages":[
            {"role":"user","content":"Read source."},
            {"role":"assistant","content":"","providerOutputBlocks":[{
                "outputIndex":0,"kind":"toolCallRejected","callId":"call:bad","providerCallId":"native:bad","toolName":"fs.read","item":item
            }]},
            {"role":"tool","toolCallId":"call:bad","providerCallId":"native:bad","content":rejection}
        ],"tools":[],"hostedTools":[]
    }))).unwrap();
    let body: Value = serde_json::from_slice(&prepared.body).unwrap();
    assert_eq!(body["input"][1], item);
    assert_eq!(
        body["input"][2],
        json!({"type":"function_call_output","call_id":"native:bad","output":rejection})
    );
}

#[test]
fn responses_keeps_kernel_optional_arguments_and_validation() {
    let registry = achbit_kernel_tools::KernelToolRegistry::new();
    let bash = registry.descriptor("bash").unwrap();
    let input = provider_input(json!({
        "messages": [{ "role": "user", "content": "Inspect the worktree." }],
        "tools": [{ "name": "bash", "description": bash.description,
            "inputSchema": bash.input_schema }],
        "hostedTools": [{ "type": "webSearch", "providerToolType": "web_search" }]
    }));
    let prepared = prepare_test_request(&test_profile("responses"), &input).unwrap();
    let body: Value = serde_json::from_slice(&prepared.body).unwrap();
    let function = body["tools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|tool| tool["type"] == "function")
        .unwrap();
    assert_eq!(function["strict"], false);
    assert_eq!(function["parameters"], bash.input_schema);
    assert!(!function["parameters"]["required"]
        .as_array()
        .unwrap()
        .contains(&json!("terminal")));
    assert!(body["tools"]
        .as_array()
        .unwrap()
        .iter()
        .any(|tool| tool["type"] == "web_search"));
    assert!(registry
        .canonicalize("bash", json!({"command":"git diff --stat"}))
        .is_ok());
    assert!(registry
        .canonicalize("bash", json!({"command":42}))
        .is_err());
    assert!(registry
        .canonicalize(
            "bash",
            json!({"command":"git status", "terminal":{"stdin":42}})
        )
        .is_err());
}

#[test]
fn responses_request_rejects_invalid_hosted_tool_instead_of_rewriting_it() {
    let error = prepare_test_request(
        &test_profile("responses"),
        &provider_input(json!({
            "messages": [{ "role": "user", "content": "Search." }],
            "tools": [],
            "hostedTools": [{
                "type": "webSearch",
                "providerToolType": "some_other_tool"
            }]
        })),
    )
    .expect_err("invalid hosted tool must fail");

    assert_eq!(error.code, "provider_hosted_tool_invalid");
}

#[test]
fn kimi_formula_result_is_replayed_verbatim_only_for_moonshot() {
    let encrypted = "----MOONSHOT ENCRYPTED BEGIN----opaque\nbytes----MOONSHOT ENCRYPTED END----";
    let content = json!(
        json!({"recordId":"record:1", "outcome":"completed", "output": {
            "provider":"kimi-formula", "providerContent":encrypted, "responseId":"fiber:1"
        }})
        .to_string()
    );
    assert_eq!(
        provider_tool_content(
            content.as_str().unwrap(),
            ProviderThinkingCompatibility::Moonshot
        ),
        encrypted
    );
    assert_eq!(
        provider_tool_content(
            content.as_str().unwrap(),
            ProviderThinkingCompatibility::DeepSeek
        ),
        content.as_str().unwrap()
    );
}

#[test]
fn replay_preserves_raw_arguments_and_rejects_unrepresentable_anthropic_input() {
    let message = |input: Value| {
        json!({
            "role": "assistant", "content": "", "toolCalls": [{
                "callId": "call:1", "providerCallId": "native:1", "name": "fs_read", "input": input,
            }],
        })
    };
    for raw in [r#"{"path":"a.txt"}"#, r#"{"path":"a.txt"#, "[]", ""] {
        let body = responses_request_body(
            &test_profile("responses"),
            &[serde_json::from_value(message(json!(raw))).unwrap()],
            &[],
            &[],
            true,
        )
        .unwrap();
        assert_eq!(body["input"][0]["arguments"], raw);
        let result = anthropic_stream_request_body(
            &test_profile("anthropic"),
            &[serde_json::from_value(message(json!(raw))).unwrap()],
            &[],
        );
        if raw == r#"{"path":"a.txt"}"# {
            assert_eq!(
                result.unwrap()["messages"][0]["content"][0]["input"],
                json!({"path":"a.txt"})
            );
        } else {
            assert_eq!(
                result.unwrap_err().code,
                "provider_tool_arguments_unrepresentable"
            );
        }
        let ollama = ollama_stream_request_body(
            &test_profile("ollama"),
            &[serde_json::from_value(message(json!(raw))).unwrap()],
            &[],
        );
        if raw == r#"{"path":"a.txt"}"# {
            assert_eq!(
                ollama.unwrap()["messages"][0]["tool_calls"][0]["function"]["arguments"],
                json!({"path":"a.txt"})
            );
        } else {
            assert_eq!(
                ollama.unwrap_err().code,
                "provider_tool_arguments_unrepresentable"
            );
        }
    }
}

#[test]
fn ollama_replay_preserves_calls_and_result_ownership() {
    let envelope = provider_input(json!({
        "messages": [
            {"role":"user", "content":"Read both files."},
            {"role":"assistant", "content":"", "reasoningContent":"Read the files independently.", "toolCalls":[
                {"callId":"call:1","providerCallId":"native:1","name":"fs.read","input":"{\"path\":\"项目.txt\"}"},
                {"callId":"call:2","providerCallId":"native:2","name":"fs.list","input":{"path":"."}}
            ]},
            {"role":"tool","content":"listing","toolCallId":"call:2","providerCallId":"native:2"},
            {"role":"tool","content":"file content","toolCallId":"call:1","providerCallId":"native:1"}
        ], "tools":[], "hostedTools":[]
    }));
    let prepared = prepare_test_request(&test_profile("ollama"), &envelope).unwrap();
    let body: Value = serde_json::from_slice(&prepared.body).unwrap();
    let messages = body["messages"].as_array().unwrap();
    assert_eq!(messages[1]["thinking"], "Read the files independently.");
    assert_eq!(
        messages[1]["tool_calls"][0]["function"],
        json!({"name":"fs.read","arguments":{"path":"项目.txt"}})
    );
    assert_eq!(
        messages[1]["tool_calls"][1]["function"],
        json!({"name":"fs.list","arguments":{"path":"."}})
    );
    assert_eq!(
        messages[2],
        json!({"role":"tool","tool_name":"fs.list","content":"listing"})
    );
    assert_eq!(
        messages[3],
        json!({"role":"tool","tool_name":"fs.read","content":"file content"})
    );
    assert!(messages[1].get("toolCalls").is_none());
    assert!(messages[1].get("reasoningContent").is_none());
}

#[test]
fn gpt_hosted_search_requests_sources_without_overwriting_reasoning_include() {
    let mut profile = test_profile("responses");
    let hosted: Vec<LocalProviderHostedTool> = serde_json::from_value(json!([
        { "type": "webSearch", "providerToolType": "web_search" }
    ]))
    .unwrap();
    for (adapter, expected) in [
        (
            "openai",
            json!([
                "reasoning.encrypted_content",
                "web_search_call.action.sources"
            ]),
        ),
        (
            "openai-codex",
            json!([
                "reasoning.encrypted_content",
                "web_search_call.action.sources"
            ]),
        ),
        ("deepseek", Value::Null),
    ] {
        profile.connection.adapter_id = adapter.into();
        let body = responses_request_body(&profile, &[], &[], &hosted, true).unwrap();
        assert_eq!(body["include"], expected);
        let without_search = responses_request_body(&profile, &[], &[], &[], true).unwrap();
        assert_eq!(
            without_search["include"],
            if adapter == "openai-codex" || adapter == "openai" {
                json!(["reasoning.encrypted_content"])
            } else {
                Value::Null
            }
        );
    }
}

#[test]
fn codex_subscription_uses_its_own_wire_shape_and_shared_responses_parser() {
    let mut profile = test_profile("responses");
    assert_eq!(
        crate::llm_protocol::minimum_output_tokens(&profile, 128_000),
        None
    );
    profile.connection.adapter_id = "openai-codex".into();
    assert_eq!(
        crate::llm_protocol::minimum_output_tokens(&profile, 128_000),
        Some(128_000)
    );
    profile.connection.base_url = "https://chatgpt.com/backend-api/codex".into();
    let input = provider_input(
        json!({"messages":[{"role":"system","content":"Use the project instructions."},{"role":"user","content":"Explain the module."}],"tools":[],"hostedTools":[]}),
    );
    let prepared = prepare_test_request(&profile, &input).unwrap();
    let body: Value = serde_json::from_slice(&prepared.body).unwrap();
    assert_eq!(body["store"], false);
    assert_eq!(body["instructions"], "Use the project instructions.");
    assert!(body.get("max_output_tokens").is_none());
    assert_eq!(body["input"].as_array().unwrap().len(), 1);
    assert_eq!(
        provider_request_url(&profile, prepared.kind),
        "https://chatgpt.com/backend-api/codex/responses"
    );
    assert_eq!(prepared.kind, ProviderStreamKind::Responses);
}

#[test]
fn codex_continuation_preserves_instructions_and_appends_later_system_context() {
    let mut profile = test_profile("responses");
    profile.connection.adapter_id = "openai-codex".into();
    let initial = provider_input(json!({"messages":[
        {"role":"system","content":"Stable instructions."},
        {"role":"user","content":"Inspect the design."}
    ],"tools":[],"hostedTools":[]}));
    let first = responses_request_body(&profile, &initial.messages, &[], &[], true).unwrap();
    let continued = provider_input(json!({"messages":[
        {"role":"system","content":"Stable instructions."},
        {"role":"user","content":"Inspect the design."},
        {"role":"assistant","content":"The design has a sidebar."},
        {"role":"system","content":"New input workspace: screenshot B."},
        {"role":"user","content":"Compare this new screenshot."}
    ],"tools":[],"hostedTools":[]}));
    let next = responses_request_body(&profile, &continued.messages, &[], &[], true).unwrap();
    assert_eq!(next["instructions"], first["instructions"]);
    assert_eq!(next["input"][0], first["input"][0]);
    assert_eq!(next["input"][2]["role"], "developer");
    assert_eq!(
        next["input"][2]["content"][0]["text"],
        "New input workspace: screenshot B."
    );
    assert_eq!(
        next["input"][3]["content"][0]["text"],
        "Compare this new screenshot."
    );
}
