use super::*;

#[test]
fn sparse_message_history_advertises_audience_facts_in_both_encodings() {
    let journal = LocalAgentJournal::open(std::path::Path::new(":memory:")).unwrap();
    journal
        .create_session("history", "Title", &json!([]), None, None)
        .unwrap();
    for media in ["application/json", "application/json-seq"] {
        let mut headers = HeaderMap::new();
        headers.insert(axum::http::header::ACCEPT, media.parse().unwrap());
        let response = message_history_response(&headers, journal.read_message_history("history"));
        assert_eq!(response.headers()["content-type"], media);
        assert_eq!(response.headers()["x-achbit-message-audience"], "1");
    }
}

#[tokio::test]
async fn journal_sequence_finishes_one_snapshot_with_permissions_and_unblocks_new_writes() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("journal.sqlite3");
    let journal = LocalAgentJournal::open(&path).unwrap();
    let id = "session:sequence";
    journal
        .create_session(id, "Snapshot", &json!([]), None, None)
        .unwrap();
    let event = json!({"type":"message.committed","sessionId":id,"payload":{
        "role":"user","messageId":"message:start","content":"a\n\u{1e}汉🦉".repeat(16_384)}});
    journal.append(&event).unwrap();
    let external = rusqlite::Connection::open(&path).unwrap();
    external
        .execute(
            "UPDATE session_events SET payload_json=?1 WHERE sequence=2",
            [serde_json::to_string_pretty(&event["payload"]).unwrap()],
        )
        .unwrap();
    let publication = journal.read_events_publication(id, 0).unwrap();
    let expected = serde_json::to_value(&publication).unwrap();
    let response = journal_stream_response(publication, false);
    assert_eq!(response.headers()["content-type"], "application/json-seq");
    journal
        .append(&json!({"type":"message.committed","sessionId":id,
        "payload":{"role":"user","messageId":"message:later","content":"later"}}))
        .unwrap();
    let body = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .unwrap();
    assert_eq!(body[0], 0x1e);
    let mut records: Vec<Value> = body[1..]
        .split(|byte| *byte == 0x1e)
        .map(|frame| {
            assert_eq!(frame.last(), Some(&b'\n'));
            serde_json::from_slice(frame).unwrap()
        })
        .collect();
    assert_eq!(
        records.pop().unwrap(),
        json!({"count":2,"permissions":expected["permissions"]})
    );
    assert_eq!(json!(records), expected["value"]);
    assert_eq!(journal.read_events(id, 0).unwrap().len(), 3);
}

#[test]
fn subagent_settings_defaults_are_validated_and_copied() {
    let mut settings = crate::settings_api::default_user_settings();
    let captured = subagent_defaults(&settings).unwrap();
    assert_eq!(captured["enabled"], false);
    settings["agent.subagents.enabled"] = json!(true);
    assert_eq!(captured["enabled"], false);
    assert_eq!(subagent_defaults(&settings).unwrap()["enabled"], true);
    settings["agent.subagents.maxConcurrent"] = json!(0);
    assert!(subagent_defaults(&settings).is_err());
    settings
        .as_object_mut()
        .unwrap()
        .remove("agent.subagents.enabled");
    assert_eq!(
        subagent_defaults(&settings).unwrap_err().code,
        "agent_settings_missing"
    );
}

#[test]
fn only_conversation_and_compaction_may_narrow_the_frozen_output_ceiling() {
    use super::provider::output_budget_allowed;

    for purpose in ["agent", "contextCompaction", "approvalReview"] {
        assert!(output_budget_allowed(purpose, 384_000, 384_000));
        assert!(!output_budget_allowed(purpose, 0, 384_000));
        assert!(!output_budget_allowed(purpose, 384_001, 384_000));
        assert_eq!(
            output_budget_allowed(purpose, 64_000, 384_000),
            purpose != "approvalReview"
        );
    }
    assert!(!output_budget_allowed("unknown", 64_000, 384_000));
}

#[test]
fn provider_workspace_names_follow_catalog_character_limit() {
    let display_name = crate::conversation_catalog::workspace_display_name(&format!(
        "/workspace/{}",
        "文".repeat(54)
    ));
    let mut request: LocalProviderRequest = serde_json::from_value(json!({
        "protocolVersion": "achbit.local-agent",
        "requestId": "request:test",
        "sessionId": "session:test",
        "runId": "run:test",
        "providerRuntimeRef": "provider-runtime:test",
        "profileId": "profile:test",
        "purpose": "agent",
        "responseConstraint": "normal",
        "maxOutputTokens": 512,
        "workspaceBindings": [{"workspaceId": "workspace:test", "displayName": display_name}],
        "messages": [{"role": "user", "content": "Read the project."}],
        "tools": [],
        "hostedTools": []
    }))
    .unwrap();
    assert!(validate_local_provider_request(&request).is_ok());
    request.workspace_bindings[0].display_name = "文".repeat(120);
    assert!(validate_local_provider_request(&request).is_ok());
    request.workspace_bindings[0].display_name.push('文');
    assert!(validate_local_provider_request(&request).is_err());
}

#[test]
fn native_replay_request_rejects_mixed_fields_and_mismatched_calls() {
    let message = json!({"role":"assistant","content":"","providerReplay":{
        "apiSurface":"anthropicMessages","content":[{"type":"tool_use","id":"native:one","name":"read","input":{}}]},
        "toolCalls":[{"callId":"call:one","providerCallId":"native:one","name":"read","input":"{}"}]});
    let base = json!({"protocolVersion":"achbit.local-agent","requestId":"request:native",
        "sessionId":"session:native","runId":"run:native","providerRuntimeRef":"runtime:native",
        "profileId":"profile:native","purpose":"agent","responseConstraint":"normal","maxOutputTokens":512,
        "workspaceBindings":[],"messages":[message],"tools":[],"hostedTools":[]});
    let validate =
        |value: Value| validate_local_provider_request(&serde_json::from_value(value).unwrap());
    validate(base.clone()).unwrap();
    for (field, value) in [
        ("reasoningSignature", json!("flat")),
        ("providerItems", json!([])),
        ("providerOutputBlocks", json!([])),
        ("toolOutcome", json!("failed")),
    ] {
        let mut invalid = base.clone();
        invalid["messages"][0][field] = value;
        assert!(validate(invalid).is_err());
    }
    let mut invalid = base.clone();
    invalid["messages"][0]["toolCalls"][0]["providerCallId"] = json!("native:other");
    assert!(validate(invalid).is_err());
    for outcome in [
        "completed",
        "denied",
        "failed",
        "cancelled",
        "inputRejected",
        "notExecuted",
        "indeterminate",
    ] {
        let mut tool = base.clone();
        tool["messages"][0] = json!({"role":"tool","content":"Original result", "toolCallId":"call:one",
            "providerCallId":"native:one","toolOutcome":outcome});
        validate(tool).unwrap();
    }
}

fn permission_policy(network: &str) -> LocalAgentPermissionPolicy {
    LocalAgentPermissionPolicy::from_settings(&json!({
        "agent.permissions.networkRead": network,
    }))
    .expect("valid permission policy")
}

fn provider_runtime(
    api_surface: &'static str,
    hosted_web_search: &'static str,
) -> ProviderRuntimeSnapshot {
    ProviderRuntimeSnapshot {
        input_token_calibration_key: None,
        continuation_key: None,
        reasoning_effort: None,
        reasoning_effort_override: None,
        thinking: None,
        provider_runtime_ref: "provider-runtime:test".to_string(),
        profile_id: "profile:test".to_string(),
        model: "test-model".to_string(),
        context_window_tokens: 4_096,
        context_target_tokens: None,
        max_input_tokens: None,
        minimum_output_tokens: None,
        max_output_tokens: 512,
        api_surface,
        hosted_web_search,
        file_input_media_types: vec![],
    }
}

#[test]
fn approval_review_requests_separate_evidence_reads_from_structured_decisions() {
    let base = json!({"protocolVersion":"achbit.local-agent", "requestId":"request:review",
        "sessionId":"session:review", "runId":"run:review", "providerRuntimeRef":"provider-runtime:test",
        "profileId":"profile:test", "purpose":"approvalReview", "responseConstraint":"normal",
        "maxOutputTokens":512, "workspaceBindings":[], "messages":[{"role":"user","content":"Read the evidence."}],
        "tools":[{"name":"frozen_read_alias","description":"Read existing evidence","inputSchema":{"type":"object"}}],
        "hostedTools":[]});
    let validate =
        |value: Value| validate_local_provider_request(&serde_json::from_value(value).unwrap());
    validate(base.clone()).unwrap();
    let mut final_request = base.clone();
    final_request["responseConstraint"] = json!("answerOnly");
    final_request["tools"] = json!([]);
    assert!(
        validate(final_request.clone()).is_err(),
        "a final review needs structured output"
    );
    final_request["responseFormat"] = json!({"name":"execution_permission_decision", "schema":{
        "type":"object", "additionalProperties":false, "required":["decision","reason"],
        "properties":{"decision":{"enum":["allow","deny","needsUser"]},"reason":{"type":"string"}}}});
    validate(final_request.clone()).unwrap();
    final_request["tools"] = base["tools"].clone();
    assert!(validate(final_request).is_err());
    let mut no_tools = base.clone();
    no_tools["tools"] = json!([]);
    assert!(validate(no_tools).is_err());
    let mut hosted = base.clone();
    hosted["hostedTools"] = json!([{"type":"webSearch","providerToolType":"web_search"}]);
    assert!(validate(hosted).is_err());
    for field in ["providerItems", "providerOutputBlocks"] {
        let mut replay = base.clone();
        replay["messages"] = json!([{"role":"assistant","content":"",field: if field == "providerItems" {
            json!([{"type":"web_search_call","id":"search:one","status":"completed"}])
        } else { json!([{"kind":"providerHosted","outputIndex":0,"providerToolType":"web_search",
            "providerCallId":"search:one","activityId":"activity:search", "item":{"type":"web_search_call","id":"search:one","status":"completed"}}]) }}]);
        assert!(
            validate(replay).is_err(),
            "review must not replay hosted search"
        );
    }
}

#[test]
fn search_owner_is_frozen_from_provider_permission_and_kernel_adapter() {
    let responses = provider_runtime("responses", "web_search");
    let chat = provider_runtime("chatCompletions", "none");

    assert_eq!(
        prepare_web_search_binding(&responses, permission_policy("allow"), true),
        json!({ "owner": "providerHosted", "providerToolType": "web_search" })
    );
    assert_eq!(
        prepare_web_search_binding(&responses, permission_policy("ask"), true),
        json!({ "owner": "kernelAdapter", "toolName": "web.search" })
    );
    assert_eq!(
        prepare_web_search_binding(&responses, permission_policy("review"), true),
        json!({ "owner": "kernelAdapter", "toolName": "web.search" })
    );
    assert_eq!(
        prepare_web_search_binding(&responses, permission_policy("review"), false),
        json!({ "owner": "unavailable" })
    );
    assert_eq!(
        prepare_web_search_binding(&chat, permission_policy("allow"), true),
        json!({ "owner": "kernelAdapter", "toolName": "web.search" })
    );
    assert_eq!(
        prepare_web_search_binding(&responses, permission_policy("ask"), false),
        json!({ "owner": "unavailable" })
    );
    assert_eq!(
        prepare_web_search_binding(&responses, permission_policy("deny"), true),
        json!({ "owner": "unavailable" })
    );
}

#[test]
fn provider_search_binding_allows_stage_narrowing_but_never_expansion() {
    let mut runtime = RunProviderRuntime {
        reasoning_effort_override: None,
        provider_runtime_ref: "provider-runtime:test".to_string(),
        profile_id: "profile:test".to_string(),
        context_window_tokens: 4_096,
        max_output_tokens: 512,
        api_surface: "responses".to_string(),
        hosted_web_search: "web_search".to_string(),
        web_search_owner: "providerHosted".to_string(),
        file_input_media_types: vec![],
    };
    let hosted_tool = LocalProviderHostedTool {
        tool_type: "webSearch".to_string(),
        provider_tool_type: "web_search".to_string(),
    };

    for purpose in ["agent", "contextCompaction"] {
        assert!(validate_provider_search_binding(&runtime, purpose, &[]).is_ok());
        assert!(validate_provider_search_binding(
            &runtime,
            purpose,
            std::slice::from_ref(&hosted_tool),
        )
        .is_ok());
        let wrong_tool = LocalProviderHostedTool {
            tool_type: "webSearch".to_string(),
            provider_tool_type: "other_tool".to_string(),
        };
        assert!(validate_provider_search_binding(&runtime, purpose, &[wrong_tool]).is_err());
    }
    assert!(validate_provider_search_binding(&runtime, "approvalReview", &[]).is_ok());
    assert!(validate_provider_search_binding(
        &runtime,
        "approvalReview",
        std::slice::from_ref(&hosted_tool),
    )
    .is_err());
    assert!(validate_provider_search_binding(&runtime, "unknown", &[]).is_err());

    for owner in ["kernelAdapter", "unavailable"] {
        runtime.web_search_owner = owner.to_string();
        assert!(validate_provider_search_binding(&runtime, "agent", &[]).is_ok());
        assert!(validate_provider_search_binding(
            &runtime,
            "agent",
            std::slice::from_ref(&hosted_tool),
        )
        .is_err());
    }
    runtime.web_search_owner = "providerHosted".to_string();
    runtime.api_surface = "chatCompletions".to_string();
    assert!(validate_provider_search_binding(&runtime, "agent", &[]).is_err());
    runtime.api_surface = "responses".to_string();
    runtime.hosted_web_search = "none".to_string();
    assert!(validate_provider_search_binding(&runtime, "agent", &[]).is_err());
}

#[test]
fn native_pdf_references_must_be_user_inputs_in_the_frozen_workspace_set() {
    let mut request = json!({"protocolVersion":"achbit.local-agent", "requestId":"request:pdf", "sessionId":"session:pdf",
        "runId":"run:pdf", "providerRuntimeRef":"provider-runtime:pdf", "profileId":"profile:pdf", "purpose":"agent",
        "responseConstraint":"normal", "maxOutputTokens":512, "workspaceBindings":[{"workspaceId":"workspace:pdf", "displayName":"PDF"}],
        "messages":[{"role":"user", "content":"Read this PDF", "files":[{"workspaceId":"workspace:pdf", "logicalPath":"source.pdf", "mediaType":"application/pdf", "displayName":"source.pdf"}]}],
        "tools":[], "hostedTools":[]});
    let validate =
        |value: Value| validate_local_provider_request(&serde_json::from_value(value).unwrap());
    validate(request.clone()).unwrap();
    request["messages"][0]["files"][0]["workspaceId"] = json!("workspace:other");
    assert!(validate(request.clone()).is_err());
    request["messages"][0]["files"][0]["workspaceId"] = json!("workspace:pdf");
    request["messages"][0]["role"] = json!("assistant");
    assert!(validate(request.clone()).is_err());
    request["messages"][0]["role"] = json!("user");
    request["messages"][0]["files"][0]["mediaType"] = json!("text/plain");
    assert!(validate(request).is_err());
}
