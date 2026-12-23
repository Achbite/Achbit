use super::*;

#[test]
fn explicit_cancel_can_retry_only_the_failed_release_among_terminal_outcomes() {
    assert!(is_terminal_run_status("releaseFailed"));
    assert!(can_cancel_run("releaseFailed"));
    for status in ["running", "waiting", "releasing"] {
        assert!(!is_terminal_run_status(status));
        assert!(can_cancel_run(status));
    }
    for status in ["completed", "failed", "cancelled", "indeterminate"] {
        assert!(is_terminal_run_status(status));
        assert!(!can_cancel_run(status));
    }
    assert!(!can_cancel_run("unknown"));
}

#[test]
fn session_subagent_settings_decode_complete_snapshots_and_reject_invalid_fields() {
    let settings = json!({"enabled":true,"profileId":"","reasoningEffort":"high",
        "maxConcurrent":4,"maxCallsPerRun":8,"maxMembersPerSession":12,
        "allowMemberAnalysis":true,"allowFullConfiguration":false,"presets":"[]"});
    let mut value = projection_value();
    value["subagentSettings"] = settings.clone();
    let projection: SessionProjection = serde_json::from_value(value.clone()).unwrap();
    projection.validate().unwrap();
    assert_eq!(
        serde_json::to_value(projection.subagent_settings.unwrap()).unwrap(),
        settings
    );
    value["subagentSettings"]["maxConcurrent"] = json!(0);
    assert!(serde_json::from_value::<SessionProjection>(value.clone())
        .unwrap()
        .validate()
        .is_err());
    value["subagentSettings"] = settings;
    value["subagentSettings"]["unexpected"] = json!(true);
    assert!(serde_json::from_value::<SessionProjection>(value).is_err());
    let missing: SessionProjection = serde_json::from_value(projection_value()).unwrap();
    assert!(missing.subagent_settings.is_none());
}

#[test]
fn context_handoff_decodes_the_shared_contract_without_ignoring_invalid_facts() {
    let missing: SessionProjection = serde_json::from_value(projection_value()).unwrap();
    assert!(missing.context_handoff.is_none());
    let mut value = projection_value();
    for status in ["reading", "ready"] {
        value["contextHandoff"] = json!({
            "runId":"run:handoff", "historyThroughSequence":1,
            "previousProfileId":"profile:previous", "profileId":"profile:current", "status":status
        });
        let projection: SessionProjection = serde_json::from_value(value.clone()).unwrap();
        projection.validate().unwrap();
        let handoff = projection.context_handoff.unwrap();
        assert_eq!(handoff.run_id, "run:handoff");
        assert_eq!(handoff.history_through_sequence, 1);
        assert_eq!(handoff.previous_profile_id, "profile:previous");
        assert_eq!(handoff.profile_id, "profile:current");
        assert_eq!(handoff.status, status);
    }
    for (field, invalid) in [
        ("historyThroughSequence", json!(0)),
        ("status", json!("unknown")),
    ] {
        let mut invalid_value = value.clone();
        invalid_value["contextHandoff"][field] = invalid;
        assert!(serde_json::from_value::<SessionProjection>(invalid_value)
            .unwrap()
            .validate()
            .is_err());
    }
    let mut incomplete = value.clone();
    incomplete["contextHandoff"]
        .as_object_mut()
        .unwrap()
        .remove("profileId");
    assert!(serde_json::from_value::<SessionProjection>(incomplete).is_err());
    value["contextHandoff"]["unexpected"] = json!(true);
    assert!(serde_json::from_value::<SessionProjection>(value).is_err());
}

#[test]
fn pending_child_decisions_preserve_the_original_session_and_references() {
    let mut value = projection_value();
    value["pendingAgentDecisions"] = json!([{
        "agentSessionId":"session:descendant", "displayName":"Writer", "runId":"run:child",
        "plan":{"planId":"plan:child","revision":2}, "interactionIds":["interaction:child"],
        "approval":{"approvalId":"approval:child","callId":"call:child"}
    }]);
    let projection: SessionProjection = serde_json::from_value(value.clone()).unwrap();
    projection.validate().unwrap();
    let child = &projection.pending_agent_decisions.as_ref().unwrap()[0];
    assert_eq!(child.agent_session_id, "session:descendant");
    assert_eq!(child.plan.as_ref().unwrap().revision, 2);
    assert_eq!(child.approval.as_ref().unwrap().call_id, "call:child");
    value["pendingAgentDecisions"][0]["plan"]["revision"] = json!(0);
    assert!(serde_json::from_value::<SessionProjection>(value)
        .unwrap()
        .validate()
        .is_err());
}

#[test]
fn child_picker_groups_routes_but_keeps_the_first_child_decision() {
    let mut value = projection_value();
    value["pendingAgentDecisions"] = json!([
        {"agentSessionId":"session:a","runId":"run:a","displayName":"A","interactionIds":["question:a"],"approval":{"approvalId":"first","callId":"call:1"}},
        {"agentSessionId":"session:a","runId":"run:a","displayName":"A","interactionIds":[],"approval":{"approvalId":"second","callId":"call:2"}},
        {"agentSessionId":"session:b","runId":"run:b","displayName":"B","interactionIds":["question:b"]}
    ]);
    let projection: SessionProjection = serde_json::from_value(value).unwrap();
    projection.validate().unwrap();
    let members: Vec<_> = projection.pending_decision_children().collect();
    assert_eq!(members.len(), 2);
    assert_eq!(members[0].approval.as_ref().unwrap().approval_id, "first");
    assert_eq!(members[1].agent_session_id, "session:b");
    assert_eq!(
        projection.pending_agent_decisions.as_ref().unwrap().len(),
        3
    );
}

#[test]
fn unified_agent_projection_preserves_explicit_capabilities() {
    let capabilities = json!({"messaging":true,"continuation":false,"delegation":false});
    let mut value = projection_value();
    value["agentContext"] = json!({
        "capabilities":capabilities,"ownerSessionId":"session:owner","parentSessionId":"session:parent",
        "parentRunId":"run:parent","parentCallId":"call:spawn",
        "configuration":{"context":{"id":"journal"},"compaction":{"id":"summary"},"controls":{"id":"standard","parameters":{"optionalTools":[]}}},
        "model":{"profileId":"profile:chosen","model":"chosen-model","reasoningEffort":"high","thinking":"enabled","parameters":{"adapterId":"openai","kind":"responses","providerFlavor":null,"contextWindowTokens":100000,"maxOutputTokens":4096,"imageInput":false,"temperature":null,"hostedWebSearch":null}}
    });
    value["agentTasks"] = json!([{
        "taskId":"task:child","agentSessionId":"session:child","capabilities":capabilities,
        "displayName":"Child","text":"Analyze","delivery":"async","parentRunId":"run:parent","status":"running"
    }]);
    value["agentChildren"] = json!([{
        "agentSessionId":"session:child","displayName":"Child","capabilities":capabilities,"closed":false
    }]);
    let projection: SessionProjection = serde_json::from_value(value.clone()).unwrap();
    projection.validate().unwrap();
    let expected = AgentCapabilities {
        messaging: AgentMessaging::Enabled(true),
        continuation: false,
        delegation: false,
    };
    let context = projection.agent_context.unwrap();
    assert_eq!(context.capabilities, expected);
    assert_eq!(
        context.configuration.unwrap().controls.parameters.unwrap()["optionalTools"],
        json!([])
    );
    assert_eq!(context.model.unwrap().model, "chosen-model");
    assert_eq!(projection.agent_tasks.unwrap()[0].capabilities, expected);
    assert_eq!(projection.agent_children.unwrap()[0].capabilities, expected);
    let mut missing = value.clone();
    missing["agentChildren"][0]
        .as_object_mut()
        .unwrap()
        .remove("capabilities");
    assert!(serde_json::from_value::<SessionProjection>(missing).is_err());
    let mut invalid = value.clone();
    invalid["agentContext"]["capabilities"]["messaging"] = json!("true");
    assert!(serde_json::from_value::<SessionProjection>(invalid).is_err());
    value["agentTasks"][0]["role"] = json!("analysis");
    assert!(serde_json::from_value::<SessionProjection>(value).is_err());
}

#[test]
fn member_message_activity_has_no_task_settlement() {
    let mut value = projection_value();
    value["agentChildren"] = json!([{
        "agentSessionId":"session:child","displayName":"Child","closed":false,
        "capabilities":{"messaging":true,"continuation":true,"delegation":false}
    }]);
    value["activities"].as_array_mut().unwrap().push(json!({
        "activityId":"agent:message:7","kind":"agent","status":"completed","label":"Child",
        "runId":"run:test","sequence":7,
        "agent":{"agentSessionId":"session:child","phase":"updated"}
    }));
    value["timeline"].as_array_mut().unwrap().insert(
        3,
        json!({
            "kind":"toolGroup","timelineId":"agent:message:7","sequence":7,
            "activityIds":["agent:message:7"]
        }),
    );
    let projection: SessionProjection = serde_json::from_value(value.clone()).unwrap();
    projection.validate().unwrap();
    assert_eq!(
        projection.activities[1].agent.as_ref().unwrap().task_id,
        None
    );
    value["activities"][1]["agent"]["phase"] = json!("completed");
    assert!(serde_json::from_value::<SessionProjection>(value)
        .unwrap()
        .validate()
        .is_err());
}

#[test]
fn projection_preserves_unexecuted_dispositions_and_approval_collection() {
    for (status, disposition) in [
        ("rejected", json!({"reason":"approvalRequired"})),
        ("cancelled", json!({"reason":"cancelled"})),
        (
            "rejected",
            json!({"reason":"dependencyFailed","predecessorCallId":"call:earlier"}),
        ),
    ] {
        let mut value = projection_value();
        value["pendingApprovals"] = json!([]);
        value["activities"][0]
            .as_object_mut()
            .unwrap()
            .remove("tool");
        value["activities"][0]["status"] = json!(status);
        value["activities"][0]["notExecuted"] = disposition.clone();
        let projection: SessionProjection = serde_json::from_value(value.clone()).unwrap();
        projection.validate().unwrap();
        assert_eq!(projection.pending_approvals.unwrap().len(), 0);
        assert_eq!(
            projection.activities[0]
                .not_executed
                .as_ref()
                .unwrap()
                .reason,
            disposition["reason"]
        );
        value["activities"][0]["startedAt"] = json!("1");
        assert!(serde_json::from_value::<SessionProjection>(value)
            .unwrap()
            .validate()
            .is_err());
    }
}

#[test]
fn scoped_reads_only_accept_the_requested_session_projection() {
    let reply = json!({"ok": true, "data": projection_value()});
    let id = "session:test";
    for expected in [None, Some(id)] {
        assert_eq!(
            crate::decode_projection(reply.clone(), expected)
                .unwrap()
                .session_id,
            id
        );
    }
    let err = crate::decode_projection(reply, Some("session:other")).unwrap_err();
    assert!(
        matches!(err, crate::KernelClientError::Api(code) if code == "session_projection_identity_mismatch")
    );
}

#[test]
fn committed_input_command_is_optional_and_user_scoped() {
    let mut value = projection_value();
    let decode = |data: &Value| crate::decode_projection(json!({"ok": true, "data": data}), None);
    assert!(decode(&value).unwrap().messages[0].command_id.is_none());
    value["messages"][0]["commandId"] = json!("command:first");
    assert_eq!(
        decode(&value).unwrap().messages[0].command_id.as_deref(),
        Some("command:first")
    );
    value["messages"][1]["commandId"] = json!("command:first");
    assert!(decode(&value).is_err());
}

#[test]
fn assigned_input_remains_decodable_and_user_scoped() {
    let mut value = projection_value();
    let decode = |data: &Value| crate::decode_projection(json!({"ok": true, "data": data}), None);
    assert!(decode(&value).is_ok());
    value["messages"][0]["assignmentTaskId"] = json!("task:assigned");
    assert_eq!(
        decode(&value).unwrap().messages[0]
            .assignment_task_id
            .as_deref(),
        Some("task:assigned")
    );
    for invalid in ["", " task:assigned", "task:assigned "] {
        value["messages"][0]["assignmentTaskId"] = json!(invalid);
        assert!(decode(&value).is_err());
    }
    value["messages"][0]["assignmentTaskId"] = json!("task:assigned");
    value["messages"][1]["assignmentTaskId"] = json!("task:assigned");
    assert!(decode(&value).is_err());
    value["messages"][1]
        .as_object_mut()
        .unwrap()
        .remove("assignmentTaskId");
    value["messages"][0]["unknownAssignmentField"] = json!(true);
    assert!(decode(&value).is_err());
}

#[test]
fn long_timeline_checks_each_message_and_rejects_missing_or_reused_ids() {
    let mut projection: SessionProjection = serde_json::from_value(projection_value()).unwrap();
    let template = projection.messages[0].clone();
    for n in 0..8192 {
        let mut message = template.clone();
        message.message_id = format!("message:long-{n}");
        projection.revision += 1;
        message.sequence = projection.revision;
        projection.timeline.push(SessionTimelineItem::Message {
            timeline_id: format!("entry:{n}"),
            sequence: message.sequence,
            message_id: message.message_id.clone(),
            stream_id: None,
            output_index: None,
        });
        projection.messages.push(message);
    }
    let started = std::time::Instant::now();
    projection.validate().unwrap();
    eprintln!("validate 8192 extra messages in {:?}", started.elapsed());
    projection.timeline.pop();
    assert!(projection.validate().unwrap_err().contains("incomplete"));
    projection.timeline.push(SessionTimelineItem::Message {
        timeline_id: "replacement".into(),
        sequence: projection.revision,
        message_id: "message:long-0".into(),
        stream_id: None,
        output_index: None,
    });
    assert!(projection
        .validate()
        .unwrap_err()
        .contains("invalid canonical timeline"));
    projection.messages.last_mut().unwrap().message_id = "message:long-0".into();
    assert!(projection.validate().is_err());
}

#[test]
fn collaboration_publication_has_a_typed_assistant_message() {
    let decode = |value: &Value| crate::decode_projection(json!({"ok":true,"data":value}), None);
    for kind in ["progress", "acceptance"] {
        let mut value = projection_value();
        value["messages"][1]["publicationKind"] = json!(kind);
        assert!(decode(&value).unwrap().messages[1]
            .publication_kind
            .is_some());
        value["messages"][0]["publicationKind"] = json!(kind);
        assert!(decode(&value).is_err());
    }
    let mut value = projection_value();
    value["messages"][1]["publicationKind"] = json!("internal");
    assert!(decode(&value).is_err());
}

#[test]
fn collaboration_output_audience_matches_agent_context_contract() {
    for audience in ["user", "internal", "progress", "acceptance"] {
        let mut value = projection_value();
        value["contextCompositions"][0]["outputAudience"] = json!(audience);
        let projection: SessionProjection = serde_json::from_value(value.clone()).unwrap();
        projection.validate().unwrap();
        value["contextCompositions"][0]["purpose"] = json!("approvalReview");
        let invalid: SessionProjection = serde_json::from_value(value).unwrap();
        assert!(invalid.validate().is_err());
    }
    for invalid in [Value::Null, json!("unknown")] {
        let mut value = projection_value();
        value["contextCompositions"][0]["outputAudience"] = invalid;
        assert!(serde_json::from_value::<SessionProjection>(value).is_err());
    }
}

fn projection_value() -> Value {
    let mut value = json!({
        "schemaVersion": SESSION_PROJECTION_VERSION, "permissionOverrides":{}, "effectivePermissions":null, "shellAuthorizations":[],
        "sessionId": "session:test",
        "revision": 8,
        "display": { "creationTitle": "测试" },
        "workspaceBindings": [{
            "workspaceId": "workspace:test",
            "displayName": "Test"
        }],
        "sessionDirectoryIndexes": [],
        "messages": [
            {
                "messageId": "message:input",
                "role": "user",
                "content": "分析项目",
                "filesystemReferences": [],
                "pluginSelections": [],
                "feedback": null,
                "sequence": 1,
                "createdAt": "2026-08-25T00:00:00.000Z"
            },
            {
                "messageId": "message:answer",
                "runId": "run:test",
                "providerRequestId": "provider-request:test",
                "role": "assistant",
                "content": "分析完成",
                "filesystemReferences": [],
                "pluginSelections": [],
                "feedback": "up",
                "sequence": 8,
                "createdAt": "2026-08-25T00:00:07.000Z"
            }
        ],
        "narratives": [],
        "assistantDraft": null,
        "pendingInteraction": null,
        "pendingApproval": null,
        "plans": [{
            "planId": "plan:test",
            "revision": 1,
            "runId": "run:test",
            "callId": "call:plan",
            "title": "分析项目",
            "summary": "读取入口并形成结论。",
            "steps": [{
                "stepId": "step:read",
                "title": "读取入口",
                "details": "读取 README。"
            }],
            "mutationManifest": [],
            "status": "confirmed",
            "decisionId": "decision:plan",
            "sequence": 2,
            "createdAt": "2026-08-25T00:00:01.000Z",
            "updatedAt": "2026-08-25T00:00:06.000Z"
        }],
        "activePlanRef": null,
        "pendingPlan": null,
        "todoList": {
            "runId": "run:test",
            "revision": 1,
            "items": [{
                "text": "读取入口",
                "status": "completed"
            }],
            "sequence": 3,
            "updatedAt": "2026-08-25T00:00:00.000Z"
        },
        "contextUsage": {
            "providerRequestId": "provider-request:test",
            "providerRuntimeRef": "provider-runtime:test",
            "runId": "run:test",
            "sequence": 5,
            "updatedAt": "2026-08-25T00:00:04.000Z",
            "inputTokens": 80,
            "outputTokens": 10,
            "contextWindowTokens": 1000,
            "cacheReadInputTokens": 50,
            "cacheMissInputTokens": 30
        },
        "contextCompositions": [{
            "providerRequestId": "provider-request:test",
            "purpose": "agent",
            "runId": "run:test",
            "responseConstraint": "normal",
            "dynamicInstructionBytes": 128,
            "messages": [{
                "messageIndex": 0,
                "contributionId": "instruction:agent",
                "contributionKind": "instructions",
                "label": "achbit.coding-agent",
                "role": "system",
                "blocks": [{ "blockIndex": 0, "kind": "text" }],
                "filesystemReferences": []
            }],
            "workspaceBindings": [{ "itemId": "workspace:test", "label": "Test" }],
            "tools": [{
                "itemId": "fs.read",
                "label": "fs_read",
                "canonicalName": "fs.read",
                "wireName": "fs_read",
                "origin": "coreBuiltin",
                "availability": "callable"
            }],
            "partitions": [
                { "kind": "instructions", "itemCount": 1, "requestShapeUnits": 30,
                  "estimatedInputTokens": 30, "tokenSource": "sessionEstimated" },
                { "kind": "sessionControls", "itemCount": 3, "requestShapeUnits": 20,
                  "estimatedInputTokens": 20, "tokenSource": "sessionEstimated" },
                { "kind": "tools", "itemCount": 1, "requestShapeUnits": 10,
                  "estimatedInputTokens": 10, "tokenSource": "sessionEstimated" },
                { "kind": "workspaceBindings", "itemCount": 1, "requestShapeUnits": 8,
                  "estimatedInputTokens": 8, "tokenSource": "sessionEstimated" },
                { "kind": "contextProviders", "itemCount": 0, "requestShapeUnits": 0,
                  "estimatedInputTokens": 0, "tokenSource": "sessionEstimated" },
                { "kind": "journalMessages", "itemCount": 1, "requestShapeUnits": 10,
                  "estimatedInputTokens": 10, "tokenSource": "sessionEstimated" },
                { "kind": "filesystemReferences", "itemCount": 0, "requestShapeUnits": 2,
                  "estimatedInputTokens": 2, "tokenSource": "sessionEstimated" }
            ],
            "sequence": 4,
            "createdAt": "2026-08-25T00:00:03.000Z"
        }],
        "tokenUsage": {
            "providerCallCount": 1,
            "reportedCallCount": 1,
            "inputTokens": 80,
            "outputTokens": 10,
            "cacheReadInputTokens": 50,
            "cacheMissInputTokens": 30,
            "cacheAvailable": true,
            "cacheComplete": true,
            "cacheHitRatio": 0.625
        },
        "tokenUsageHistory": [{
            "runId": "run:test",
            "inputMessageId": "message:input",
            "title": "分析项目",
            "sequence": 2,
            "startedAt": "2026-08-25T00:00:01.000Z",
            "completedAt": "2026-08-25T00:00:06.000Z",
            "outcome": "completed",
            "providerCallCount": 1,
            "reportedCallCount": 1,
            "inputTokens": 80,
            "outputTokens": 10,
            "cacheReadInputTokens": 50,
            "cacheMissInputTokens": 30,
            "cacheAvailable": true,
            "cacheComplete": true,
            "cacheHitRatio": 0.625
        }],
        "run": {
            "runId": "run:test",
            "profileId": "profile:test",
            "status": "completed",
            "workspaceBindings": [{
                "workspaceId": "workspace:test",
                "displayName": "Test"
            }]
        },
        "activities": [{
            "activityId": "tool:read",
            "kind": "tool",
            "status": "completed",
            "label": "fs.read",
            "runId": "run:test",
            "callId": "call:read",
            "sequence": 6,
            "tool": {
                "operation": "fs.read",
                "resources": [{
                    "kind": "workspacePath",
                    "label": "README.md",
                    "workspaceId": "workspace:test",
                    "logicalPath": "README.md"
                }]
            }
        }],
        "artifacts": [],
        "deliverables": [],
        "terminalError": null
    });
    value["totalTokenUsage"] = value["tokenUsage"].clone();
    value["interactions"] = json!([]);
    value["queuedInputs"] = json!([]);
    value["timeline"] = json!([
        {
            "kind": "message",
            "timelineId": "message:message:input",
            "sequence": 1,
            "messageId": "message:input"
        },
        {
            "kind": "plan",
            "timelineId": "provider-turn:provider-request:test:plan:call:plan",
            "sequence": 2,
            "providerRequestId": "provider-request:test",
            "planId": "plan:test",
            "revision": 1
        },
        {
            "kind": "toolGroup",
            "timelineId": "provider-turn:provider-request:test:tools",
            "sequence": 6,
            "providerRequestId": "provider-request:test",
            "activityIds": ["tool:read"]
        },
        {
            "kind": "message",
            "timelineId": "message:message:answer",
            "sequence": 8,
            "messageId": "message:answer",
            "streamId": "stream:answer"
        }
    ]);
    value
}

#[test]
fn projection_preserves_session_provider_and_draft_timing_contract() {
    let mut value = projection_value();
    value["runTimings"] = json!([{
        "runId":"run:test", "clockDomain":"session:clock", "acceptedAt":"2026-10-17T00:00:00Z",
        "startedAt":"2026-10-17T00:00:00Z", "firstResponseAt":"2026-10-17T00:00:01Z",
        "firstResponseKind":"tool", "firstResponseMs":1000.25,
        "firstTextAt":"2026-10-17T00:00:02Z", "firstTextMs":2000.5,
        "settledAt":"2026-10-17T00:00:03Z", "totalMs":3000.75,
        "responseElapsedMs":2000.5, "coverage":"complete"
    }]);
    value["providerAttempts"] = json!([{
        "providerRequestId":"request:test", "providerAttemptId":"attempt:test", "attempt":1,
        "purpose":"agent", "phase":"completed", "runId":"run:test", "updatedAt":"2026-10-17T00:00:03Z",
        "timing":{
            "clockDomain":"provider:clock", "startedAt":"2026-10-17T00:00:00Z",
            "completedAt":"2026-10-17T00:00:03Z", "durationMs":3000.5,
            "firstContentAt":"2026-10-17T00:00:01Z", "firstContentMs":1000.25, "firstContentKind":"tool",
            "firstTextAt":"2026-10-17T00:00:02Z", "firstTextMs":2000.25,
            "textSegments":[{"outputItemId":"output:1", "outputIndex":1, "startedAt":"2026-10-17T00:00:02Z",
                "endedAt":"2026-10-17T00:00:03Z", "durationMs":1000.25, "characters":12, "outcome":"completed"}]
        }
    }]);
    value["assistantDraft"] = json!({
        "runId":"run:test", "turnId":"turn:test", "providerAttemptId":"attempt:test", "blocks":[]
    });
    let projection: SessionProjection = serde_json::from_value(value.clone()).unwrap();
    projection.validate().unwrap();
    assert_eq!(projection.run_timings[0].response_elapsed_ms, Some(2000.5));
    assert_eq!(
        projection.run_timings[0].first_response_kind.as_deref(),
        Some("tool")
    );
    let timing = projection.provider_attempts[0].timing.as_ref().unwrap();
    assert_eq!(timing.duration_ms, Some(3000.5));
    assert_eq!(
        timing.text_segments.as_ref().unwrap()[0].duration_ms,
        Some(1000.25)
    );
    assert_eq!(
        projection
            .assistant_draft
            .unwrap()
            .provider_attempt_id
            .as_deref(),
        Some("attempt:test")
    );
    let mut unknown = value.clone();
    unknown["providerAttempts"][0]["timing"]["inventedField"] = json!(1);
    assert!(serde_json::from_value::<SessionProjection>(unknown).is_err());
    value["runTimings"][0]["firstResponseMs"] = json!(-1);
    assert!(serde_json::from_value::<SessionProjection>(value)
        .unwrap()
        .validate()
        .is_err());
}

#[test]
fn validates_shared_identity_cache_and_activity_facts() {
    let projection: SessionProjection =
        serde_json::from_value(projection_value()).expect("projection decodes");
    assert_eq!(projection.validate(), Ok(()));
    assert_eq!(
        projection.messages[1].provider_request_id.as_deref(),
        Some("provider-request:test")
    );
    assert_eq!(projection.token_usage.cache_hit_ratio, Some(0.625));
    assert!(projection.token_usage.cache_complete);
    assert_eq!(
        projection.activities[0].call_id.as_deref(),
        Some("call:read")
    );
}

#[test]
fn explicit_deliverables_decode_without_reclassifying_archived_resources() {
    let mut value = projection_value();
    let resource = json!({
        "sessionId":"session:test", "runId":"run:test", "callId":"call:prepare", "recordId":"record:prepare",
        "artifactId":"artifact:report", "label":"Report", "uri":"artifact://artifact:report",
        "contentType":"text/markdown", "contentMode":"fixed", "createdAt":"2026-10-09T01:00:00Z",
        "modifiedAt":"2026-10-09T00:59:00Z", "resourceKey":"file:report"
    });
    value["artifacts"] = json!([resource]);
    let mut delivery = resource.clone();
    delivery.as_object_mut().unwrap().extend(
        json!({
            "deliveryId":"delivery:report", "presentationRunId":"run:test", "sequence":9,
            "presentedAt":"2026-10-09T01:01:00Z", "updatedAt":"2026-10-09T00:59:00Z"
        })
        .as_object()
        .unwrap()
        .clone(),
    );
    value["deliverables"] = json!([delivery]);
    let projection: SessionProjection = serde_json::from_value(value.clone()).unwrap();
    projection.validate().unwrap();
    assert_eq!(projection.deliverables[0].artifact, projection.artifacts[0]);
    assert_eq!(projection.deliverables[0].delivery_id, "delivery:report");
    value["deliverables"] = json!([]);
    let unpresented: SessionProjection = serde_json::from_value(value.clone()).unwrap();
    assert_eq!(unpresented.artifacts.len(), 1);
    assert!(unpresented.deliverables.is_empty());
    value.as_object_mut().unwrap().remove("deliverables");
    assert!(serde_json::from_value::<SessionProjection>(value).is_err());
}

#[test]
fn shell_plan_projection_uses_business_paths_without_model_authority() {
    for shell in ["bash", "powershell"] {
        let mut value = projection_value();
        value["plans"][0]["mutationManifest"] = json!([{
            "workspaceId": "workspace:test", "operation": shell,
            "writablePaths": [{"path":"build", "kind":"directory"}]
        }]);
        let projection: SessionProjection = serde_json::from_value(value.clone()).unwrap();
        assert_eq!(projection.validate(), Ok(()));
        let mut read_only = value.clone();
        read_only["plans"][0]["mutationManifest"][0]["writablePaths"] = json!([]);
        serde_json::from_value::<SessionProjection>(read_only)
            .unwrap()
            .validate()
            .unwrap();
        for paths in [Value::Null, json!([{"path":"../outside", "kind":"file"}])] {
            let mut invalid = value.clone();
            invalid["plans"][0]["mutationManifest"][0]["writablePaths"] = paths;
            assert!(serde_json::from_value::<SessionProjection>(invalid)
                .unwrap()
                .validate()
                .is_err());
        }
        for (field, authority) in [("workspaceMode", "write"), ("executionScope", "host")] {
            let mut invalid = value.clone();
            invalid["plans"][0]["mutationManifest"][0][field] = json!(authority);
            assert!(serde_json::from_value::<SessionProjection>(invalid).is_err());
        }
    }
}

#[test]
fn queued_input_and_original_tool_error_are_shared_facts() {
    let mut value = projection_value();
    value["queuedInputs"] = json!([{
        "commandId":"command:queued", "messageId":"message:queued", "runId":"run:test",
        "text":"未执行的补充🙂", "filesystemReferences":[], "pluginSelections":[],
        "sequence":5, "createdAt":"now", "status":"notApplied"
    }]);
    value["activities"][0]["status"] = json!("failed");
    value["activities"][0]["tool"]["error"] =
        json!({"code":"fs_read_failed", "message":"original read error"});
    let projection: SessionProjection = serde_json::from_value(value).unwrap();
    projection.validate().unwrap();
    assert_eq!(projection.queued_inputs[0].status, "notApplied");
    assert_eq!(projection.queued_inputs[0].text, "未执行的补充🙂");
    let error = projection.activities[0]
        .tool
        .as_ref()
        .unwrap()
        .error
        .as_ref()
        .unwrap();
    assert_eq!(error.code, "fs_read_failed");
    assert_eq!(error.message, "original read error");
}

#[test]
fn tool_progress_decodes_at_the_same_revision_and_settlement_removes_live_output() {
    let mut value = projection_value();
    value["activities"][0]["status"] = json!("active");
    value["activities"][0]["startedAt"] = json!("1789280000000");
    value["activities"][0]["liveOutput"] = json!({
        "stdout": "开始\n", "stderr": "", "stdoutBytes": 7, "stderrBytes": 0, "truncated": false
    });
    let active: SessionProjection = serde_json::from_value(value.clone()).unwrap();
    assert_eq!(active.validate(), Ok(()));
    assert_eq!(
        active.activities[0].started_at.as_deref(),
        Some("1789280000000")
    );
    assert_eq!(
        active.activities[0].live_output.as_ref().unwrap().stdout,
        "开始\n"
    );
    value["activities"][0]["liveOutput"]["stdout"] = json!("开始\n完成一项\n");
    value["activities"][0]["liveOutput"]["stdoutBytes"] = json!(20);
    let updated: SessionProjection = serde_json::from_value(value.clone()).unwrap();
    assert_eq!(active.revision, updated.revision);
    assert_ne!(active.activities[0], updated.activities[0]);
    assert_eq!(updated.validate(), Ok(()));
    value["activities"][0]["status"] = json!("completed");
    let invalid: SessionProjection = serde_json::from_value(value.clone()).unwrap();
    assert!(
        invalid.validate().is_err(),
        "terminal facts must not retain transient output"
    );
    value["activities"][0]
        .as_object_mut()
        .unwrap()
        .remove("liveOutput");
    let terminal: SessionProjection = serde_json::from_value(value.clone()).unwrap();
    assert_eq!(terminal.validate(), Ok(()));
    assert!(terminal.activities[0].live_output.is_none());
    value["activities"][0]["startedAt"] = json!("unknown");
    let invalid: SessionProjection = serde_json::from_value(value).unwrap();
    assert!(invalid.validate().is_err());
}

#[test]
fn validates_provider_hosted_context_tool() {
    let mut value = projection_value();
    value["contextCompositions"][0]["tools"][0] = json!({
        "itemId": "web.search",
        "label": "web_search",
        "canonicalName": "web.search",
        "wireName": "web_search",
        "origin": "providerHosted",
        "availability": "callable"
    });
    value["contextCompositions"][0]["messages"]
        .as_array_mut()
        .expect("context messages")
        .push(json!({
            "messageIndex": 1,
            "contributionId": "journal:hosted-answer",
            "contributionKind": "journalMessages",
            "label": "assistant message",
            "role": "assistant",
            "blocks": [{
                "blockIndex": 0,
                "kind": "hostedWebSearch",
                "providerCallId": "ws_1"
            }],
            "filesystemReferences": []
        }));

    let projection: SessionProjection =
        serde_json::from_value(value).expect("provider-hosted tool projection decodes");
    assert_eq!(projection.validate(), Ok(()));
}

#[test]
fn hosted_search_projection_preserves_optional_action() {
    let activity = json!({
        "providerToolType": "web_search", "providerCallId": "ws_optional",
    });
    let draft = json!({
        "kind": "providerHosted", "outputIndex": 0,
        "providerToolType": "web_search", "providerCallId": "ws_optional",
        "status": "completed",
    });
    let decoded: ProviderHostedActivityProjection =
        serde_json::from_value(activity.clone()).unwrap();
    assert!(decoded.action.is_none());
    let decoded: AssistantDraftBlockProjection = serde_json::from_value(draft.clone()).unwrap();
    assert!(!decoded.invalid());
    assert!(matches!(
        decoded,
        AssistantDraftBlockProjection::ProviderHosted { action: None, .. }
    ));
    for action in [
        json!({"type": "search"}),
        json!(null),
        json!("search"),
        json!([]),
    ] {
        let mut with_activity = activity.clone();
        with_activity["action"] = action.clone();
        let mut with_draft = draft.clone();
        with_draft["action"] = action.clone();
        let decoded = serde_json::from_value::<ProviderHostedActivityProjection>(with_activity);
        let decoded_draft = serde_json::from_value::<AssistantDraftBlockProjection>(with_draft);
        if action.is_object() {
            assert_eq!(decoded.unwrap().action.as_ref(), action.as_object());
            assert!(!decoded_draft.unwrap().invalid());
        } else {
            assert!(decoded.is_err());
            assert!(decoded_draft.is_err());
        }
    }
}

#[test]
fn directory_reference_command_omits_file_only_metadata() {
    let reference = FilesystemReference {
        reference_id: "reference:directory".to_string(),
        workspace_id: "workspace:directory".to_string(),
        logical_path: ".".to_string(),
        display_name: "Fixture directory".to_string(),
        kind: "directory".to_string(),
        media_type: None,
        byte_length: None,
        source: None,
    };
    let command = message_command_with_profile_and_plugins(
        "session:test",
        "command:test",
        "Inspect directory",
        None,
        &[reference],
        &[],
    );
    let encoded = command["filesystemReferences"][0]
        .as_object()
        .expect("serialized directory reference");
    assert_eq!(encoded.len(), 5);
    assert!(!encoded.contains_key("mediaType"));
    assert!(!encoded.contains_key("byteLength"));
}

#[test]
fn directory_reference_rejects_file_only_fields_even_when_null() {
    let result = serde_json::from_value::<FilesystemReference>(json!({
        "referenceId": "reference:directory",
        "workspaceId": "workspace:directory",
        "logicalPath": ".",
        "displayName": "Fixture directory",
        "kind": "directory",
        "mediaType": null,
        "byteLength": null,
    }));
    assert!(result.is_err());
}

#[test]
fn validates_canonical_shell_command_and_result_projection() {
    let mut value = projection_value();
    let mut unreadable = value.clone();
    unreadable["activities"][0]["tool"] = json!({
        "operation": "bash", "resources": [], "recordId": "record:original",
        "projectionError": {"code":"bash_projection_environment_invalid", "message":"Tool details are unavailable."}
    });
    let readable: SessionProjection = serde_json::from_value(unreadable.clone()).unwrap();
    assert_eq!(readable.validate(), Ok(()));
    assert_eq!(readable.activities[0].status, "completed");
    assert_eq!(
        readable.activities[0]
            .tool
            .as_ref()
            .unwrap()
            .projection_error
            .as_ref()
            .unwrap()
            .code,
        "bash_projection_environment_invalid"
    );
    unreadable["activities"][0]["tool"]
        .as_object_mut()
        .unwrap()
        .remove("projectionError");
    assert!(serde_json::from_value::<SessionProjection>(unreadable)
        .unwrap()
        .validate()
        .is_err());
    value["activities"][0]["label"] = json!("bash");
    value["activities"][0]["tool"] = json!({
        "operation": "bash",
        "resources": [{
            "kind": "workspacePath",
            "label": ".",
            "workspaceId": "workspace:test",
            "logicalPath": "."
        }],
        "shell": {
            "command": "make build",
            "cwd": ".",
            "executionScope": "workspace",
            "terminal": false,
            "result": {
                "stdout": "built\n",
                "stderr": "",
                "exitCode": 0,
                "success": true,
                "timedOut": false,
                "truncated": false,
                "capturedBytes": 6,
                "durationMs": 420,
                "environment": {
                    "shell": "/bin/sh",
                    "interactive": false,
                    "executionScope": "workspace",
                    "terminal": false,
                    "pathSource": "hostPlusStandardDeveloperPaths",
                    "writeScope": "authorizedResources",
                    "homeWritable": true,
                    "networkAccess": false
                }
            }
        }
    });
    let projection: SessionProjection =
        serde_json::from_value(value.clone()).expect("shell projection decodes");
    assert_eq!(projection.validate(), Ok(()));
    assert_eq!(
        projection.activities[0]
            .tool
            .as_ref()
            .and_then(|tool| tool.shell.as_ref())
            .map(|shell| shell.command.as_str()),
        Some("make build")
    );

    for scope in [
        "workspaceAndKernelTemporary",
        "kernelTemporaryOnly",
        "recordedScope",
    ] {
        let mut recorded = value.clone();
        let environment = &mut recorded["activities"][0]["tool"]["shell"]["result"]["environment"];
        environment["writeScope"] = json!(scope);
        environment["homeWritable"] = json!(false);
        let projection: SessionProjection = serde_json::from_value(recorded).unwrap();
        assert_eq!(projection.validate(), Ok(()));
        let environment = &projection.activities[0]
            .tool
            .as_ref()
            .unwrap()
            .shell
            .as_ref()
            .unwrap()
            .result
            .as_ref()
            .unwrap()
            .environment;
        assert_eq!(environment.write_scope, scope);
        assert!(!environment.home_writable);
    }

    value["activities"][0]["tool"]["shell"]["result"]["environment"]["executionScope"] =
        json!("host");
    let read_projection: SessionProjection =
        serde_json::from_value(value.clone()).expect("read shell projection decodes");
    assert!(
        read_projection.validate().is_err(),
        "Recorded environment must match the invocation execution scope"
    );

    value["activities"][0]["tool"]["shell"]["executionScope"] = json!("host");
    value["activities"][0]["tool"]["shell"]["result"]["environment"]["executionScope"] =
        json!("host");
    value["activities"][0]["tool"]["shell"]["result"]["environment"]["writeScope"] =
        json!("hostUser");
    value["activities"][0]["tool"]["shell"]["result"]["environment"]["homeWritable"] = json!(true);
    value["activities"][0]["tool"]["shell"]["result"]["environment"]["networkAccess"] = json!(true);
    let host_projection: SessionProjection =
        serde_json::from_value(value.clone()).expect("host shell projection decodes");
    assert_eq!(host_projection.validate(), Ok(()));

    value["activities"][0]["tool"]["shell"]["result"]["environment"]["writeScope"] = json!("");
    let invalid_projection: SessionProjection =
        serde_json::from_value(value).expect("invalid shell projection still decodes");
    assert!(invalid_projection.validate().is_err());
}

#[test]
fn project_role_decodes_independently_for_session_and_frozen_run() {
    let mut input = projection_value();
    assert!(serde_json::from_value::<SessionProjection>(input.clone())
        .unwrap()
        .collaboration_role
        .is_none());
    input["collaborationRole"] = json!("standard");
    input["run"] = json!({"runId":"run:role","profileId":"profile:test","status":"completed","workspaceBindings":[], "collaborationRole":"planner"});
    let projection: SessionProjection = serde_json::from_value(input.clone()).unwrap();
    assert_eq!(
        projection.collaboration_role,
        Some(CollaborationRole::Standard)
    );
    assert_eq!(
        projection.run.unwrap().collaboration_role,
        Some(CollaborationRole::Planner)
    );
    input["collaborationRole"] = json!("other");
    assert!(serde_json::from_value::<SessionProjection>(input).is_err());
}

#[test]
fn context_target_is_optional_and_does_not_reduce_the_physical_window() {
    let mut value = projection_value();
    let without_target: SessionProjection = serde_json::from_value(value.clone()).unwrap();
    assert_eq!(without_target.validate(), Ok(()));
    assert_eq!(
        without_target.context_usage.unwrap().context_target_tokens,
        None
    );

    // Observed usage (80 input + 10 output) may exceed the configured target.
    value["contextUsage"]["contextTargetTokens"] = json!(85);
    let targeted: SessionProjection = serde_json::from_value(value).unwrap();
    assert_eq!(targeted.validate(), Ok(()));
    assert_eq!(
        targeted.context_usage.unwrap().context_target_tokens,
        Some(85)
    );
}

#[test]
fn context_target_rejects_invalid_values() {
    for invalid in [json!(null), json!(-1), json!(1.5), json!("80")] {
        let mut value = projection_value();
        value["contextUsage"]["contextTargetTokens"] = invalid;
        assert!(serde_json::from_value::<SessionProjection>(value).is_err());
    }
    for invalid in [0, 1000, 1001] {
        let mut value = projection_value();
        value["contextUsage"]["contextTargetTokens"] = json!(invalid);
        let projection: SessionProjection = serde_json::from_value(value).unwrap();
        assert!(projection.validate().is_err());
    }
}

fn reported_reasoning_projection_value() -> Value {
    let mut value = projection_value();
    value["contextUsage"]["reasoningOutputTokens"] = json!(4);
    for pointer in ["/tokenUsage", "/totalTokenUsage", "/tokenUsageHistory/0"] {
        value.pointer_mut(pointer).unwrap()["reasoningUsage"] =
            json!({"outputTokens":4,"reportedCallCount":1,"complete":true});
    }
    value
}

#[test]
fn reasoning_usage_accepts_reported_missing_and_partial_coverage() {
    let reported: SessionProjection = serde_json::from_value(reported_reasoning_projection_value())
        .expect("reported reasoning fields decode through the shared shell client");
    assert_eq!(reported.validate(), Ok(()));
    assert_eq!(
        reported
            .context_usage
            .as_ref()
            .unwrap()
            .reasoning_output_tokens,
        Some(4)
    );
    let expected = ReasoningUsageProjection {
        output_tokens: 4,
        reported_call_count: 1,
        complete: true,
    };
    assert_eq!(
        reported.token_usage.reasoning_usage.as_ref(),
        Some(&expected)
    );
    assert_eq!(
        reported.total_token_usage.reasoning_usage.as_ref(),
        Some(&expected)
    );
    assert_eq!(
        reported.token_usage_history[0].reasoning_usage.as_ref(),
        Some(&expected)
    );

    let absent: SessionProjection = serde_json::from_value(projection_value()).unwrap();
    assert_eq!(absent.validate(), Ok(()));
    assert!(absent
        .context_usage
        .as_ref()
        .unwrap()
        .reasoning_output_tokens
        .is_none());
    assert!(absent.token_usage.reasoning_usage.is_none());
    assert!(absent.total_token_usage.reasoning_usage.is_none());
    assert!(absent.token_usage_history[0].reasoning_usage.is_none());

    let mut partial = reported_reasoning_projection_value();
    partial["contextUsage"]["reasoningOutputTokens"] = json!(0);
    for pointer in ["/tokenUsage", "/totalTokenUsage", "/tokenUsageHistory/0"] {
        let usage = partial.pointer_mut(pointer).unwrap();
        usage["providerCallCount"] = json!(2);
        usage["cacheComplete"] = json!(false);
        usage["reasoningUsage"] = json!({"outputTokens":0,"reportedCallCount":1,"complete":false});
    }
    let partial: SessionProjection = serde_json::from_value(partial).unwrap();
    assert_eq!(partial.validate(), Ok(()));
    assert_eq!(
        partial
            .context_usage
            .as_ref()
            .unwrap()
            .reasoning_output_tokens,
        Some(0)
    );
    assert_eq!(
        partial
            .token_usage
            .reasoning_usage
            .as_ref()
            .unwrap()
            .output_tokens,
        0
    );
    assert!(
        !partial
            .token_usage
            .reasoning_usage
            .as_ref()
            .unwrap()
            .complete
    );
}

#[test]
fn reasoning_usage_rejects_invalid_subsets_and_coverage() {
    let mut value = reported_reasoning_projection_value();
    value["contextUsage"]["reasoningOutputTokens"] = json!(11);
    assert!(serde_json::from_value::<SessionProjection>(value)
        .unwrap()
        .validate()
        .is_err());

    for pointer in ["/tokenUsage", "/totalTokenUsage", "/tokenUsageHistory/0"] {
        for invalid in [
            json!({"outputTokens":11,"reportedCallCount":1,"complete":true}),
            json!({"outputTokens":4,"reportedCallCount":0,"complete":false}),
            json!({"outputTokens":4,"reportedCallCount":2,"complete":false}),
            json!({"outputTokens":4,"reportedCallCount":1,"complete":false}),
        ] {
            let mut value = reported_reasoning_projection_value();
            value.pointer_mut(pointer).unwrap()["reasoningUsage"] = invalid;
            assert!(serde_json::from_value::<SessionProjection>(value)
                .unwrap()
                .validate()
                .is_err());
        }
    }
}

#[test]
fn reasoning_usage_keeps_strict_field_decoding() {
    for invalid in [json!(null), json!(-1), json!("4")] {
        let mut value = reported_reasoning_projection_value();
        value["contextUsage"]["reasoningOutputTokens"] = invalid;
        assert!(serde_json::from_value::<SessionProjection>(value).is_err());
    }
    let mut unknown = reported_reasoning_projection_value();
    unknown["contextUsage"]["unexpected"] = json!(true);
    assert!(serde_json::from_value::<SessionProjection>(unknown).is_err());

    for pointer in ["/tokenUsage", "/totalTokenUsage", "/tokenUsageHistory/0"] {
        for invalid in [
            json!(null),
            json!({"outputTokens":4,"reportedCallCount":1}),
            json!({"outputTokens":4,"reportedCallCount":1,"complete":true,"unexpected":0}),
            json!({"outputTokens":"4","reportedCallCount":1,"complete":true}),
        ] {
            let mut value = reported_reasoning_projection_value();
            value.pointer_mut(pointer).unwrap()["reasoningUsage"] = invalid;
            assert!(serde_json::from_value::<SessionProjection>(value).is_err());
        }
    }
}

#[test]
fn partial_cache_aggregate_uses_all_reported_input_tokens() {
    let mut value = projection_value();
    value["tokenUsage"]["providerCallCount"] = json!(2);
    value["tokenUsage"]["inputTokens"] = json!(130);
    value["tokenUsage"]["cacheComplete"] = json!(false);
    value["tokenUsage"]["cacheHitRatio"] = json!(50.0 / 130.0);
    let projection: SessionProjection =
        serde_json::from_value(value.clone()).expect("partial cache projection decodes");
    assert_eq!(projection.validate(), Ok(()));

    value["tokenUsage"]["cacheHitRatio"] = json!(50.0 / 80.0);
    let reported_subset: SessionProjection =
        serde_json::from_value(value).expect("reported-subset ratio decodes");
    assert!(reported_subset.validate().is_err());
}

#[test]
fn rejects_cache_aggregate_that_disagrees_with_counters() {
    let mut value = projection_value();
    value["tokenUsage"]["cacheHitRatio"] = json!(0.5);
    let projection: SessionProjection = serde_json::from_value(value).expect("projection decodes");
    assert!(projection.validate().is_err());
}

#[test]
fn validates_descendant_total_usage_independently_of_own_usage() {
    let mut value = projection_value();
    value["totalTokenUsage"]["inputTokens"] = json!(180);
    value["totalTokenUsage"]["cacheReadInputTokens"] = json!(100);
    value["totalTokenUsage"]["cacheMissInputTokens"] = json!(80);
    value["totalTokenUsage"]["cacheHitRatio"] = json!(100.0 / 180.0);
    let projection: SessionProjection = serde_json::from_value(value.clone()).unwrap();
    assert_eq!(projection.validate(), Ok(()));
    assert_eq!(projection.token_usage.input_tokens, 80);
    value["totalTokenUsage"]["cacheHitRatio"] = json!(0.625);
    assert!(serde_json::from_value::<SessionProjection>(value)
        .unwrap()
        .validate()
        .is_err());
}

#[test]
fn rejects_context_usage_without_its_exact_request_receipt() {
    let mut value = projection_value();
    value["contextUsage"]["providerRequestId"] = json!("provider-request:other");
    let projection: SessionProjection = serde_json::from_value(value).expect("projection decodes");
    assert!(projection.validate().is_err());
}

#[test]
fn catalog_keeps_failed_deletions_separate_from_visible_sessions() {
    let mut value = json!({
        "projects": [],
        "sessions": [{
            "id": "session:kept", "title": "Visible", "workspaceBindings": [],
            "createdAt": "1", "updatedAt": "1"
        }]
    });
    let clean: ConversationCatalog = serde_json::from_value(value.clone()).unwrap();
    clean.validate().unwrap();
    assert!(clean.deletion_failures.is_empty());

    value["deletionFailures"] = json!([{
        "sessionId": "owner", "title": "Example", "message": "private directory changed"
    }]);
    let catalog: ConversationCatalog = serde_json::from_value(value).unwrap();
    catalog.validate().unwrap();
    assert_eq!(catalog.sessions, clean.sessions);
    assert_eq!(catalog.deletion_failures.len(), 1);
    let failure = &catalog.deletion_failures[0];
    assert_eq!(failure.session_id, "owner");
    assert_eq!(failure.title, "Example");
    assert_eq!(failure.message, "private directory changed");
}

#[test]
fn catalog_rejects_malformed_deletion_failures_and_unknown_fields() {
    let mut value = json!({"projects": [], "sessions": []});
    for malformed in [
        json!(null),
        json!({}),
        json!([{"sessionId": "owner", "title": "Example"}]),
        json!([{"sessionId": "owner", "title": "Example", "message": 42}]),
        json!([{"sessionId": "owner", "title": "Example", "message": "failed", "other": 1}]),
    ] {
        value["deletionFailures"] = malformed;
        assert!(serde_json::from_value::<ConversationCatalog>(value.clone()).is_err());
    }
    for field in ["sessionId", "title", "message"] {
        value["deletionFailures"] = json!([{
            "sessionId": "owner", "title": "Example", "message": "failed"
        }]);
        value["deletionFailures"][0][field] = json!(" ");
        let catalog: ConversationCatalog = serde_json::from_value(value.clone()).unwrap();
        assert!(catalog.validate().is_err(), "{field}");
    }
    value["deletionFailures"] = json!([]);
    value["workspaces"] = json!([]);
    assert!(serde_json::from_value::<ConversationCatalog>(value).is_err());
}
