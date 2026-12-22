use super::*;

#[test]
fn local_context_target_survives_replay_without_replacing_model_capacity() {
    let journal = LocalAgentJournal::open(Path::new(":memory:")).unwrap();
    journal
        .create_session("session:window", "Window", &json!([]), None, None)
        .unwrap();
    let mut runtime = runtime_snapshot();
    let provider = &mut runtime["provider"];
    provider["contextWindowTokens"] = json!(1_000_000);
    provider["maxOutputTokens"] = json!(384_000);
    validate_provider_runtime_snapshot(provider).unwrap();
    for invalid in [
        Value::Null,
        json!(384_000),
        json!(512_000.5),
        json!(1_000_000),
    ] {
        provider["contextTargetTokens"] = invalid;
        assert!(validate_provider_runtime_snapshot(provider).is_err());
    }
    provider["contextTargetTokens"] = json!(512_000);
    for invalid in [Value::Null, json!(0), json!(384_001), json!(1.25)] {
        provider["minimumOutputTokens"] = invalid;
        assert!(validate_provider_runtime_snapshot(provider).is_err());
    }
    provider["minimumOutputTokens"] = json!(1025);
    for invalid in [Value::Null, json!(0), json!(1_000_001), json!(1.25)] {
        provider["maxInputTokens"] = invalid;
        assert!(validate_provider_runtime_snapshot(provider).is_err());
    }
    provider["maxInputTokens"] = json!(922_000);
    journal.append(&json!({"type":"run.started", "sessionId":"session:window", "runId":"run:window",
        "payload":{"inputMessageId":"message:window", "workspaceBindings":[], "runtimeSnapshot":runtime}})).unwrap();
    let events = journal.read_events("session:window", 0).unwrap();
    let saved = &events.last().unwrap()["payload"]["runtimeSnapshot"]["provider"];
    assert_eq!(saved["contextTargetTokens"], 512_000);
    assert_eq!(saved["minimumOutputTokens"], 1025);
    assert_eq!(saved["maxInputTokens"], 922_000);
    let frozen = journal
        .run_provider_runtime("session:window", "run:window", "agent")
        .unwrap();
    assert_eq!(frozen.context_window_tokens, 1_000_000);
    assert_eq!(frozen.max_output_tokens, 384_000);
}

#[test]
fn input_token_calibration_key_is_validated_and_preserved_in_the_run_journal() {
    let journal = LocalAgentJournal::open(Path::new(":memory:")).unwrap();
    journal
        .create_session("session:calibration", "Calibration", &json!([]), None, None)
        .unwrap();
    let mut runtime = runtime_snapshot();
    runtime["provider"]["inputTokenCalibrationKey"] = json!("input-token-calibration:fixture");
    validate_run_runtime_snapshot(&runtime).unwrap();
    journal.append(&json!({"type":"run.started", "sessionId":"session:calibration", "runId":"run:calibration",
        "payload":{"inputMessageId":"message:calibration", "workspaceBindings":[], "runtimeSnapshot":runtime}})).unwrap();
    let events = journal.read_events("session:calibration", 0).unwrap();
    assert_eq!(
        events.last().unwrap()["payload"]["runtimeSnapshot"]["provider"]
            ["inputTokenCalibrationKey"],
        "input-token-calibration:fixture"
    );
    for invalid in [
        Value::Null,
        json!(""),
        json!("invalid key"),
        json!("invalid\n"),
        json!(42),
    ] {
        runtime["provider"]["inputTokenCalibrationKey"] = invalid;
        assert!(validate_run_runtime_snapshot(&runtime).is_err());
    }
}

#[test]
fn native_pdf_capability_is_frozen_in_the_run_journal() {
    let journal = LocalAgentJournal::open(Path::new(":memory:")).unwrap();
    journal
        .create_session("session:pdf", "PDF", &json!([]), None, None)
        .unwrap();
    let mut runtime = runtime_snapshot();
    assert!(validate_provider_runtime_snapshot(&runtime["provider"])
        .unwrap()
        .file_input_media_types
        .is_empty());
    runtime["provider"]["fileInputMediaTypes"] = json!(["application/pdf"]);
    journal.append(&json!({"type":"run.started", "sessionId":"session:pdf", "runId":"run:pdf",
        "payload":{"inputMessageId":"message:pdf", "workspaceBindings":[], "runtimeSnapshot":runtime}})).unwrap();
    runtime["provider"]["fileInputMediaTypes"] = json!([]);
    assert_eq!(
        journal
            .run_provider_runtime("session:pdf", "run:pdf", "agent")
            .unwrap()
            .file_input_media_types,
        vec!["application/pdf"]
    );
    runtime["provider"]["apiSurface"] = json!("responses");
    runtime["provider"]["fileInputMediaTypes"] = json!(["application/pdf"]);
    assert_eq!(
        validate_provider_runtime_snapshot(&runtime["provider"])
            .unwrap_err()
            .code,
        "session_event_invalid"
    );
}

#[test]
fn native_replay_journal_preserves_blocks_and_rejects_mixed_or_mismatched_facts() {
    let event = json!({"type":"provider.turn.settled", "sessionId":"session:native", "runId":"run:native",
        "payload":{"providerRequestId":"request:native", "purpose":"agent", "providerRuntimeRef":"runtime:native",
            "outcome":"completed", "orderedCallIds":["call:one"],
            "toolCallInputs":[{"callId":"call:one","providerCallId":"native:one","toolName":"fs.read","arguments":"{}"}],
            "providerReplay":{"apiSurface":"anthropicMessages","content":[
                {"type":"thinking","thinking":"first","signature":"opaque-a"},
                {"type":"redacted_thinking","data":"opaque-b"},
                {"type":"tool_use","id":"native:one","name":"read","input":{}}]}}});
    validate_new_event(&event, false).unwrap();
    for (field, value) in [
        ("reasoningSignature", json!("flat")),
        ("orderedOutputBlocks", json!([])),
        ("hostedWebSearchCalls", json!([])),
    ] {
        let mut invalid = event.clone();
        invalid["payload"][field] = value;
        assert!(validate_new_event(&invalid, false).is_err());
    }
    let mut invalid = event.clone();
    invalid["payload"]["providerReplay"]["content"][2]["id"] = json!("native:other");
    assert!(validate_new_event(&invalid, false).is_err());
    invalid = event;
    invalid["payload"]["providerReplay"]["apiSurface"] = json!("responses");
    assert!(validate_new_event(&invalid, false).is_err());
}

#[test]
fn reasoning_usage_journal_retains_unknown_zero_and_reported_subset() {
    let event = json!({"type":"context.updated", "sessionId":"session:usage", "runId":"run:usage",
        "payload":{"providerRequestId":"request:usage", "providerRuntimeRef":"runtime:usage",
            "inputTokens":10,"outputTokens":6,"contextWindowTokens":1024}});
    validate_new_event(&event, false).unwrap();
    for reasoning in [json!(0), json!(4), json!(6)] {
        let mut reported = event.clone();
        reported["payload"]["reasoningOutputTokens"] = reasoning;
        validate_new_event(&reported, false).unwrap();
    }
    for reasoning in [json!(7), json!(-1), json!(null), json!(1.5)] {
        let mut invalid = event.clone();
        invalid["payload"]["reasoningOutputTokens"] = reasoning;
        assert!(validate_new_event(&invalid, false).is_err());
    }
}

#[test]
fn truncated_provider_turn_keeps_only_rejected_calls_and_original_failure() {
    let event = json!({"type":"provider.turn.settled", "sessionId":"session:truncated", "runId":"run:truncated",
        "payload":{"providerRequestId":"request:truncated", "purpose":"agent", "providerRuntimeRef":"runtime:truncated",
            "outcome":"failed", "error":{"code":"provider_output_truncated","message":"max_output_tokens"},
            "toolCallInputs":[{"callId":"call:truncated","providerCallId":"native:truncated","toolName":"fs.write","arguments":"{",
                "error":{"code":"provider_output_truncated","message":"Not executed", "issues":[{"path":"$","rule":"outputTruncated","message":"Re-issue"}]}}]}});
    validate_new_event(&event, false).unwrap();
    let mut invalid = event.clone();
    invalid["payload"]["toolCallInputs"][0]
        .as_object_mut()
        .unwrap()
        .remove("error");
    assert!(validate_new_event(&invalid, false).is_err());
    invalid = event.clone();
    invalid["payload"]["outcome"] = json!("indeterminate");
    assert!(validate_new_event(&invalid, false).is_err());
    invalid = event.clone();
    invalid["payload"]["error"]["code"] = json!("provider_http_failed");
    assert!(validate_new_event(&invalid, false).is_err());
    invalid = event;
    invalid["payload"]["purpose"] = json!("approvalReview");
    assert!(validate_new_event(&invalid, false).is_err());
}

#[test]
fn cancelled_provider_turn_has_no_error_or_completed_call_facts() {
    let event = json!({"type":"provider.turn.settled", "sessionId":"session:cancel",
        "runId":"run:cancel", "payload":{"providerRequestId":"request:cancel", "purpose":"agent",
        "providerRuntimeRef":"provider-runtime:cancel", "outcome":"cancelled"}});
    validate_new_event(&event, false).unwrap();
    let mut invalid = event.clone();
    invalid["payload"]["error"] = json!({"code":"cancelled", "message":"Not a failure"});
    assert!(validate_new_event(&invalid, false).is_err());
    let mut invalid = event.clone();
    invalid["payload"]["orderedCallIds"] = json!([]);
    assert!(validate_new_event(&invalid, false).is_err());
    let mut failed = event;
    failed["payload"]["outcome"] = json!("failed");
    assert!(validate_new_event(&failed, false).is_err());
    failed["payload"]["error"] = json!({"code":"provider_failed", "message":"Original failure"});
    validate_new_event(&failed, false).unwrap();
}

#[test]
fn hosted_response_usage_round_trips_through_the_journal() {
    let journal = LocalAgentJournal::open(Path::new(":memory:")).unwrap();
    let session_id = "session:hosted-usage";
    journal
        .create_session(session_id, "Hosted", &json!([]), None, None)
        .unwrap();
    journal
        .append(&json!({"type":"message.committed","sessionId":session_id,
        "payload":{"messageId":"message:input","role":"user","content":"Search the project."}}))
        .unwrap();
    journal.append(&json!({"type":"run.started","sessionId":session_id,"runId":"run:usage",
        "payload":{"inputMessageId":"message:input","workspaceBindings":[],"runtimeSnapshot":runtime_snapshot()}})).unwrap();
    journal.append(&json!({"type":"provider.turn.settled","sessionId":session_id,"runId":"run:usage",
        "payload":{"providerRequestId":"request:search","providerRuntimeRef":"provider-runtime:test","purpose":"agent",
            "outcome":"completed","orderedCallIds":[],"orderedOutputBlocks":[{"outputIndex":0,"kind":"providerHosted",
                "activityId":"activity:search","providerCallId":"ws_1","providerToolType":"web_search",
                "item":{"type":"web_search_call","id":"ws_1","status":"completed"}},
            {"outputIndex":1,"kind":"finalMessage","messageId":"message:answer",
                "item":{"type":"message","content":[{"type":"output_text","text":"Found."}]}}]}})).unwrap();
    let usage = json!({"providerRequestId":"request:search","providerRuntimeRef":"provider-runtime:test",
        "inputTokens":1144538,"outputTokens":2415,"contextWindowTokens":1024000,
        "cacheReadInputTokens":883712,"cacheMissInputTokens":260826,"reasoningOutputTokens":1266});
    journal.append(&json!({"type":"context.updated","sessionId":session_id,"runId":"run:usage","payload":usage})).unwrap();
    let history = journal.read_provider_usage(session_id).unwrap();
    assert_eq!(history["events"][1]["payload"], usage);
}

#[test]
fn shared_core_interface_is_optional_and_validated_on_replay() {
    let mut runtime = runtime_snapshot();
    assert!(validate_run_runtime_snapshot(&runtime).is_ok());
    runtime["coreToolInterface"] = json!("shared");
    assert!(validate_run_runtime_snapshot(&runtime).is_ok());
    runtime["coreToolInterface"] = json!("unknown");
    assert!(validate_run_runtime_snapshot(&runtime).is_err());
}

#[test]
fn runtime_snapshot_requires_tool_prompt_to_match_a_callable_prepared_binding() {
    let mut runtime = runtime_snapshot();
    runtime["tools"] = json!([{
        "toolBindingRef": "tool-binding:read:test",
        "name": "fs.read",
        "description": "Read UTF-8 workspace text.",
        "inputSchema": {"type": "object"},
        "possibleEffects": ["workspaceRead"],
        "availability": "callable",
        "origin": "coreBuiltin"
    }]);
    runtime["providerToolAliases"]
        .as_array_mut()
        .expect("provider aliases")
        .push(json!({"canonicalName":"fs.read","wireName":"fs_read"}));
    runtime["toolPromptContributions"] = json!([{
        "contributionRef": "tool-prompt-contribution:read:test",
        "preparedToolBindingRef": "tool-binding:read:test",
        "canonicalToolName": "fs.read",
        "origin": "coreBuiltin",
        "promptSnippet": "Read known text files directly.",
        "usageGuidelines": ["Use bounded offsets when only a segment is needed."]
    }]);

    validate_run_runtime_snapshot(&runtime).expect("valid prepared prompt contribution");

    let mut stale_binding = runtime.clone();
    stale_binding["toolPromptContributions"][0]["preparedToolBindingRef"] =
        json!("tool-binding:read:stale");
    let error =
        validate_run_runtime_snapshot(&stale_binding).expect_err("stale prompt binding must fail");
    assert_eq!(error.code, "session_event_invalid");

    let mut blocked = runtime;
    blocked["tools"][0]["availability"] = json!("blocked");
    let error = validate_run_runtime_snapshot(&blocked)
        .expect_err("blocked tools must not retain prepared prompt contributions");
    assert_eq!(error.code, "session_event_invalid");
}

#[test]
fn provider_call_identity_is_required_and_distinct_from_logical_call_identity() {
    let event = json!({
        "type": "tool.requested",
        "sessionId": "session:identity",
        "runId": "run:identity",
        "callId": "call:logical",
        "payload": {
            "providerCallId": "provider-call:native",
            "attemptId": "attempt:one",
            "toolName": "fs.read",
            "input": {"workspaceId": "workspace:one", "path": "README.md"}
        }
    });
    validate_new_event(&event, false).expect("accept separated call identities");

    let mut missing = event.clone();
    missing["payload"]
        .as_object_mut()
        .expect("payload object")
        .remove("providerCallId");
    assert!(validate_new_event(&missing, false).is_err());

    let mut reused = event;
    reused["payload"]["providerCallId"] = json!("call:logical");
    let error = validate_new_event(&reused, false).expect_err("identity reuse must fail");
    assert_eq!(error.code, "session_event_invalid");
    assert!(error.message.contains("cannot reuse providerCallId"));
}
