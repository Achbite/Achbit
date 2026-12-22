use super::*;

#[test]
fn windows_owner_uses_only_the_latest_active_revision_in_this_run() {
    let journal = LocalAgentJournal::open(Path::new(":memory:")).unwrap();
    journal
        .create_session("s", "test", &json!([]), None, None)
        .unwrap();
    journal.append(&json!({"type":"run.started","sessionId":"s","runId":"r",
        "payload":{"inputMessageId":"message:start","workspaceBindings":[],"runtimeSnapshot":runtime_snapshot()}})).unwrap();
    journal
        .append(
            &json!({"type":"tool.requested","sessionId":"s","runId":"r","callId":"c",
        "payload":{"providerCallId":"provider:original","toolName":"process","attemptId":"a","input":{"action":"start"}}}),
        )
        .unwrap();
    let append = |status: &str, revision: u64| {
        journal
            .append(
                &json!({"type":"process.updated","sessionId":"s","runId":"r","callId":"c",
            "payload":{"job":{"sessionId":"s","runId":"r","callId":"c","attemptId":"a",
                "jobId":"j","status":status,"revision":revision}}}),
            )
            .unwrap();
    };
    append("active", 1);
    append("active", 7);
    assert_eq!(
        journal
            .active_workspace_revisions("s", "r")
            .unwrap()
            .values()
            .copied()
            .collect::<Vec<_>>(),
        vec![7]
    );
    assert!(journal
        .active_workspace_revisions("s", "other")
        .unwrap()
        .is_empty());
    append("cancelled", 8);
    assert!(journal
        .active_workspace_revisions("s", "r")
        .unwrap()
        .is_empty());
}

#[test]
fn lifecycle_batch_preserves_individual_revisions_duplicates_cursors_and_missing_errors() {
    let journal = LocalAgentJournal::open(Path::new(":memory:")).unwrap();
    let a = "session:lifecycle-a";
    let b = "session:lifecycle-b";
    journal
        .create_session(a, "A", &json!([]), None, None)
        .unwrap();
    journal
        .create_session(b, "B", &json!([]), None, None)
        .unwrap();
    journal.append(&json!({"type":"run.started","sessionId":a,"runId":"run:first",
        "payload":{"inputMessageId":"message:start","workspaceBindings":[],"runtimeSnapshot":runtime_snapshot()}})).unwrap();
    let cursor = |id: &str, after| RunLifecycleCursor {
        session_id: id.into(),
        after,
    };
    let reads = journal
        .read_run_lifecycles(&[cursor(b, 0), cursor(a, 1), cursor(a, u64::MAX)])
        .unwrap();
    assert_eq!(reads[0], json!({"sessionId":b,"revision":1,"events":[]}));
    assert_eq!(
        reads[1],
        json!({"sessionId":a,"revision":2,"events":[{
        "type":"run.started","sessionId":a,"sequence":2,"runId":"run:first","payload":{}}]})
    );
    assert_eq!(reads[2], json!({"sessionId":a,"revision":2,"events":[]}));
    assert!(journal.read_run_lifecycles(&[]).unwrap().is_empty());
    assert_eq!(
        journal
            .read_run_lifecycles(&[cursor(a, 0), cursor("session:missing", 0)])
            .unwrap_err()
            .code,
        "session_not_found"
    );
    journal.lock().unwrap().execute_batch(
        "PRAGMA ignore_check_constraints=ON; UPDATE session_events SET event_type='run.waiting',payload_json='{' WHERE sequence=2;"
    ).unwrap();
    assert_eq!(
        journal
            .read_run_lifecycles(&[cursor(b, 0), cursor(a, 0)])
            .unwrap_err()
            .code,
        "session_lifecycle_read_failed"
    );
}

#[test]
fn history_keeps_internal_audience_without_copying_provider_output() {
    let store = Store::new();
    let journal = LocalAgentJournal::open(&store.path()).unwrap();
    let id = "session:audience";
    journal
        .create_session(id, "Initial", &json!([]), None, None)
        .unwrap();
    let db = Connection::open(store.path()).unwrap();
    for (sequence, audience) in [(2, "internal"), (3, "public")] {
        let payload = json!({"providerRequestId":format!("p{sequence}"),"outputAudience":audience,"toolCallInputs":["private"]});
        db.execute("INSERT INTO session_events VALUES(?1,?2,?3,'provider.turn.settled','run:one',NULL,?4,'10')",
            params![id, sequence, format!("event:{sequence}"), payload.to_string()]).unwrap();
    }
    let selected = serde_json::to_value(journal.read_message_history(id).unwrap()).unwrap();
    let events = &selected["value"];
    assert_eq!(selected["revision"], 3);
    assert_eq!(events.as_array().unwrap().len(), 2);
    assert_eq!(events[1]["sequence"], 2);
    assert_eq!(events[1]["runId"], "run:one");
    assert_eq!(
        events[1]["payload"],
        json!({"providerRequestId":"p2","outputAudience":"internal"})
    );
    let raw = serde_json::to_value(journal.read_events_publication(id, 0).unwrap()).unwrap();
    assert_eq!(raw["value"][1]["payload"]["toolCallInputs"][0], "private");
}

#[test]
fn message_history_selects_real_facts_and_keeps_original_corruption_and_revision_diagnostics() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("session.sqlite3");
    let journal = LocalAgentJournal::open(&path).unwrap();
    let id = "session:message-window";
    assert_eq!(
        journal.read_message_history(id).err().unwrap().code,
        "session_not_found"
    );
    journal
        .create_session(id, "Initial", &json!([]), None, None)
        .unwrap();
    journal
        .append(
            &json!({"type":"message.committed","sessionId":id,"payload":{
        "role":"user","messageId":"message:original","content":"original"}}),
        )
        .unwrap();
    journal.append(&json!({"type":"session.model-settings.updated","sessionId":id,
        "payload":{"commandId":"command:model","settings":{"profileId":"profile:one","reasoningEffortOverride":null}}})).unwrap();
    let selected = serde_json::to_value(journal.read_message_history(id).unwrap()).unwrap();
    let complete = serde_json::to_value(journal.read_events_publication(id, 0).unwrap()).unwrap();
    assert_eq!(selected["revision"], 3);
    assert_eq!(
        selected["value"],
        json!([complete["value"][0], complete["value"][1]])
    );
    assert_eq!(selected["permissions"], complete["permissions"]);

    let external = Connection::open(path).unwrap();
    external.execute_batch("PRAGMA ignore_check_constraints=ON; UPDATE session_events SET sequence=4,payload_json='{' WHERE sequence=3;").unwrap();
    let original = journal.read_events_publication(id, 0).err().unwrap();
    let failure = journal.read_message_history(id).err().unwrap();
    assert_eq!(
        (failure.code, failure.message),
        (original.code, original.message)
    );
    external
        .execute_batch("UPDATE session_events SET payload_json='{}' WHERE sequence=4;")
        .unwrap();
    assert_eq!(
        journal.read_message_history(id).err().unwrap().code,
        "session_event_sequence_gap"
    );
    external.execute_batch("DELETE FROM session_events WHERE sequence=4; UPDATE session_events SET event_type='narrative.committed' WHERE sequence=1;").unwrap();
    assert_eq!(
        journal.read_message_history(id).err().unwrap().code,
        "session_creation_event_missing"
    );
    external
        .execute_batch("DELETE FROM session_events;")
        .unwrap();
    assert_eq!(
        journal.read_message_history(id).err().unwrap().code,
        "session_not_found"
    );
}

#[test]
fn history_version_tracks_same_sequence_external_edits_local_writes_and_reopen() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("session.sqlite3");
    let journal = LocalAgentJournal::open(&path).unwrap();
    let id = "session:history-version";
    let empty = journal.history_version().unwrap();
    journal
        .create_session(id, "Original", &json!([]), None, None)
        .unwrap();
    let created = journal.history_version().unwrap();
    assert_ne!(created, empty);
    assert_eq!(journal.read_events(id, 0).unwrap()[0]["sequence"], 1);
    assert_eq!(journal.clone().history_version().unwrap(), created);
    let external = Connection::open(&path).unwrap();
    external.execute("UPDATE session_events SET payload_json=json_set(payload_json,'$.displayTitle','Replaced') WHERE session_id=?1 AND sequence=1", [id]).unwrap();
    let replaced = journal.history_version().unwrap();
    assert_ne!(replaced, created);
    let facts = journal.read_events(id, 0).unwrap();
    assert_eq!(facts[0]["sequence"], 1);
    assert_eq!(facts[0]["payload"]["displayTitle"], "Replaced");
    drop(journal);
    let reopened = LocalAgentJournal::open(&path).unwrap();
    assert_ne!(reopened.history_version().unwrap(), replaced);
}

#[test]
fn catalog_reader_uses_creation_facts_without_skipping_execution_validation() {
    let store = Store::new();
    let reader = SessionCatalogReader::open(&store.path()).unwrap();
    assert_eq!(
        reader
            .visible_sessions(&["session:missing"])
            .unwrap_err()
            .code,
        "session_not_found"
    );
    let journal = LocalAgentJournal::open(&store.path()).unwrap();
    let context = json!({"capabilities":{"messaging":true,"continuation":false,"delegation":false},
        "ownerSessionId":"session:owner", "parentSessionId":"session:parent",
        "parentRunId":"run:parent", "parentCallId":"call:spawn"});
    journal
        .create_session("session:parent", "Parent", &json!([]), None, None)
        .unwrap();
    journal
        .create_session("session:child", "Child", &json!([]), None, Some(&context))
        .unwrap();
    assert_eq!(journal.agent_context("session:parent").unwrap(), None);
    assert_eq!(
        journal.agent_context("session:child").unwrap(),
        Some(context)
    );
    assert_eq!(
        reader
            .visible_sessions(&["session:child", "session:parent"])
            .unwrap(),
        ["session:parent"]
    );
    let event = journal
        .append(
            &json!({"type":"message.committed", "sessionId":"session:parent",
        "payload":{"messageId":"message:bad", "role":"user", "content":"history"}}),
        )
        .unwrap();
    let connection = Connection::open(store.path()).unwrap();
    connection
        .execute_batch("PRAGMA ignore_check_constraints=ON;")
        .unwrap();
    connection
        .execute(
            "UPDATE session_events SET payload_json='{' WHERE event_id=?1",
            [event["eventId"].as_str().unwrap()],
        )
        .unwrap();
    assert_eq!(
        reader.visible_sessions(&["session:parent"]).unwrap(),
        ["session:parent"]
    );
    assert_eq!(
        LocalAgentJournal::open(&store.path()).err().unwrap().code,
        "permission_model_restore_failed"
    );
    connection.execute("UPDATE session_events SET payload_json='{' WHERE session_id='session:child' AND event_type='session.created'", []).unwrap();
    let error = reader.visible_sessions(&["session:child"]).unwrap_err();
    assert_eq!(error.code, "session_creation_corrupt");
    assert_eq!(
        error.message,
        journal.agent_context("session:child").unwrap_err().message
    );
}

#[test]
fn history_read_preserves_payloads_cursor_and_corrupt_journal_errors() {
    let store = Store::new();
    let journal = LocalAgentJournal::open(&store.path()).unwrap();
    let session_id = "session:owned-history";
    let created = journal
        .create_session(session_id, "History", &json!([]), None, None)
        .unwrap();
    let committed = journal
        .append(&json!({
            "type": "message.committed", "sessionId": session_id,
            "payload": {"messageId": "message:history", "role": "user",
                "content": "历史 \\\"quoted\\\"\n".repeat(1024)}
        }))
        .unwrap();
    assert_eq!(
        journal.read_events(session_id, 0).unwrap(),
        vec![created, committed.clone()]
    );
    assert_eq!(journal.read_events(session_id, 1).unwrap(), vec![committed]);
    assert!(journal.read_events(session_id, 2).unwrap().is_empty());
    assert_eq!(
        journal.read_events("session:missing", 0).unwrap_err().code,
        "session_not_found"
    );
    // A later read still consults the journal, including corruption without
    // a revision change. Optimization must not turn this into a cached success.
    {
        let connection = journal.lock().unwrap();
        connection
            .execute_batch("PRAGMA ignore_check_constraints = ON;")
            .unwrap();
        connection
            .execute(
                "UPDATE session_events SET payload_json='{' WHERE session_id=?1 AND sequence=2",
                [session_id],
            )
            .unwrap();
    }
    assert_eq!(
        journal.read_events(session_id, 0).unwrap_err().code,
        "session_event_corrupt"
    );
}

#[test]
fn journal_publication_moves_owned_payload_without_changing_envelope() {
    let store = Store::new();
    let journal = LocalAgentJournal::open(&store.path()).unwrap();
    let session_id = "session:publication-move";
    let created = journal
        .create_session(session_id, "Publication", &json!([]), None, None)
        .unwrap();
    let permissions = journal
        .permission_model()
        .unwrap()
        .publication(session_id, true);
    // Exercise both bootstrap and ordinary event publication. Pointer
    // identity verifies the intended ownership transfer, not a timing budget.
    for bootstrap in [false, true] {
        let payload = json!([{"body": "nested history payload".repeat(1024),
            "values": [null, true, 123, {"text": "原始记录"}]}]);
        let expected = payload.clone();
        let body = payload[0]["body"].as_str().unwrap().as_ptr();
        let events = if bootstrap {
            vec![created.clone()]
        } else {
            vec![]
        };
        let publication = journal.event_publication(payload, &events).unwrap();
        assert_eq!(publication["value"], expected);
        assert_eq!(
            publication["value"][0]["body"].as_str().unwrap().as_ptr(),
            body,
            "an owned journal payload must not be deeply serialized again"
        );
        assert_eq!(
            publication["permissions"],
            if bootstrap {
                permissions.clone()
            } else {
                json!({})
            }
        );
        assert_eq!(publication.as_object().unwrap().len(), 2);
    }
}

#[test]
fn agent_lifecycle_reads_relationships_without_task_or_conversation_bodies() {
    let journal = LocalAgentJournal::open(Path::new(":memory:")).unwrap();
    let session_id = "session:agent-lifecycle";
    journal
        .create_session(session_id, "Owner", &json!([]), None, None)
        .unwrap();
    journal
        .append(&json!({"type":"message.committed","sessionId":session_id,
        "payload":{"messageId":"message:input","role":"user","content":"Large request body"}}))
        .unwrap();
    journal.append(&json!({"type":"run.started","sessionId":session_id,"runId":"run:owner",
        "payload":{"inputMessageId":"message:input","workspaceBindings":[],"runtimeSnapshot":runtime_snapshot()}})).unwrap();
    let created = json!({"type":"agent.task.created","sessionId":session_id,"runId":"run:owner","callId":"call:spawn",
        "payload":{"taskId":"task:child","agentSessionId":"session:child","displayName":"Child",
        "capabilities":{"messaging":false,"continuation":false,"delegation":false},"createsAgent":true,
        "delivery":"async","text":"Large task body"}});
    journal.append(&created).unwrap();
    journal
        .append(
            &json!({"type":"agent.task.started","sessionId":session_id,"runId":"run:owner",
        "payload":{"taskId":"task:child","childRunId":"run:child"}}),
        )
        .unwrap();
    journal.append(&json!({"type":"agent.task.completed","sessionId":session_id,"runId":"run:owner",
        "payload":{"taskId":"task:child","result":{"outcome":"completed","content":"Large result body","finalMessageId":"message:child"}}})).unwrap();
    journal
        .append(&json!({"type":"message.committed","sessionId":session_id,
        "payload":{"messageId":"message:owner","role":"user","content":"Large conversation body"}}))
        .unwrap();
    let read = journal.reader.read_agent_lifecycle(session_id).unwrap();
    assert_eq!(read["revision"], 7);
    assert_eq!(read["events"].as_array().unwrap().len(), 4);
    assert_eq!(
        read["events"][1]["payload"]["agentSessionId"],
        "session:child"
    );
    assert_eq!(read["events"][2]["payload"]["childRunId"], "run:child");
    assert_eq!(
        read["events"][3]["payload"]["result"],
        json!({"outcome":"completed"})
    );
    for excluded in [
        "Large",
        "\"text\"",
        "\"content\"",
        "finalMessageId",
        "occurredAt",
        "eventId",
    ] {
        assert!(
            !read.to_string().contains(excluded),
            "unexpected body field: {excluded}"
        );
    }
    assert_eq!(
        journal.read_events(session_id, 0).unwrap()[3]["payload"],
        created["payload"]
    );
    assert_eq!(
        journal
            .reader
            .read_agent_lifecycle("session:missing")
            .unwrap_err()
            .code,
        "session_not_found"
    );
}

#[test]
fn provider_usage_read_keeps_receipts_without_provider_or_conversation_bodies() {
    let journal = LocalAgentJournal::open(Path::new(":memory:")).unwrap();
    let session_id = "session:provider-usage";
    journal
        .create_session(session_id, "Usage", &json!([]), None, None)
        .unwrap();
    journal
        .append(&json!({"type":"message.committed","sessionId":session_id,
        "payload":{"messageId":"message:input","role":"user","content":"Large conversation body"}}))
        .unwrap();
    journal.append(&json!({"type":"run.started","sessionId":session_id,"runId":"run:usage",
        "payload":{"inputMessageId":"message:input","workspaceBindings":[],"runtimeSnapshot":runtime_snapshot()}})).unwrap();
    journal.append(&json!({"type":"provider.turn.settled","sessionId":session_id,"runId":"run:usage",
        "payload":{"providerRequestId":"provider-request:usage","purpose":"agent",
            "providerRuntimeRef":"provider-runtime:test","outcome":"completed","orderedCallIds":[],
            "reasoningContent":"Large reasoning body","orderedOutputBlocks":[{"outputIndex":0,"kind":"reasoning",
                "item":{"type":"reasoning","summary":[{"type":"summary_text","text":"Large output block"}]}},
                {"outputIndex":1,"kind":"finalMessage","messageId":"message:final",
                "item":{"type":"message","content":[{"type":"output_text","text":"Large final body"}]}}]}})).unwrap();
    let usage = json!({"providerRequestId":"provider-request:usage","providerRuntimeRef":"provider-runtime:test",
        "inputTokens":100,"outputTokens":20,"contextWindowTokens":128000});
    journal.append(&json!({"type":"context.updated","sessionId":session_id,"runId":"run:usage","payload":usage})).unwrap();
    let read = journal.read_provider_usage(session_id).unwrap();
    assert_eq!(read["revision"], 5);
    assert_eq!(read["events"].as_array().unwrap().len(), 2);
    assert_eq!(read["events"][0]["sequence"], 4);
    assert_eq!(
        read["events"][0]["payload"],
        json!({"providerRequestId":"provider-request:usage"})
    );
    assert_eq!(read["events"][1]["payload"], usage);
    for excluded in [
        "Large",
        "orderedOutputBlocks",
        "reasoningContent",
        "runtimeSnapshot",
        "occurredAt",
        "eventId",
    ] {
        assert!(
            !read.to_string().contains(excluded),
            "unexpected body field: {excluded}"
        );
    }
    assert_eq!(
        journal
            .read_provider_usage("session:missing")
            .unwrap_err()
            .code,
        "session_not_found"
    );
}

#[test]
fn resource_read_selects_fields_and_requested_records_without_context_bodies() {
    let journal = LocalAgentJournal::open(Path::new(":memory:")).unwrap();
    let id = "session:resource-fields";
    journal
        .create_session(id, "Resource fields", &json!([]), None, None)
        .unwrap();
    // This adapter test exercises stored JSON field selection; Session tests
    // separately validate resource lifecycle semantics against full replay.
    let wanted = json!({"record":{"recordId":"record:wanted","input":{"body":"selected input"},
        "output":{"fileChanges":[{"path":"a.txt"}],"body":"selected output"}}});
    let rows = [
        (
            "message.committed",
            json!({"content":"MESSAGE_BODY_NOT_NEEDED","filesystemReferences":[]}),
        ),
        ("tool.completed", wanted.clone()),
        (
            "tool.completed",
            json!({"record":{"recordId":"record:other","output":{"body":"UNRELATED_TOOL_BODY"}}}),
        ),
        (
            "context.composed",
            json!({"messages":"CONTEXT_BODY_NOT_NEEDED".repeat(1024)}),
        ),
        (
            "approval.requested",
            json!({"approvalId":"approval:files","preview":{"summary":"Read files", "authorizationContext":{"fileAccess":{"read":["/reference"],"write":[]}},"unrelated":"PREVIEW_BODY_NOT_NEEDED"}}),
        ),
    ];
    {
        let connection = journal.lock().unwrap();
        for (index, (kind, payload)) in rows.iter().enumerate() {
            connection.execute("INSERT INTO session_events(session_id,sequence,event_id,event_type,run_id,call_id,payload_json,occurred_at)
                VALUES (?1,?2,?3,?4,'run:resource','call:resource',?5,'now')",
                params![id,index as i64+2,format!("event:resource:{index}"),kind,payload.to_string()]).unwrap();
        }
    }
    let roots = journal.reader.read_resources(id, &[]).unwrap();
    assert_eq!(roots["revision"], 6);
    assert_eq!(roots["events"].as_array().unwrap().len(), 5);
    assert_eq!(
        roots["events"][1]["payload"]["filesystemReferences"],
        json!([])
    );
    assert_eq!(roots["events"][2]["payload"], json!({}));
    assert_eq!(
        roots["events"][4]["payload"]["preview"]["authorizationContext"]["fileAccess"]["read"],
        json!(["/reference"])
    );
    let selected = journal
        .reader
        .read_resources(id, &["record:wanted".into()])
        .unwrap();
    assert_eq!(selected["events"][2]["payload"], wanted);
    assert_eq!(selected["events"][3]["payload"], json!({}));
    for marker in [
        "MESSAGE_BODY_NOT_NEEDED",
        "UNRELATED_TOOL_BODY",
        "CONTEXT_BODY_NOT_NEEDED",
        "PREVIEW_BODY_NOT_NEEDED",
    ] {
        assert!(!selected.to_string().contains(marker));
    }
    let artifact = json!({"record":{"recordId":"record:artifact","output":{"artifacts":[
        {"artifactId":"artifact:preview","contentType":"image/png","contentMode":"fixed"}
    ]}}});
    journal.lock().unwrap().execute(
        "INSERT INTO session_events(session_id,sequence,event_id,event_type,run_id,call_id,payload_json,occurred_at)
         VALUES (?1,7,'event:artifact','tool.completed','run:resource','call:artifact',?2,'now')",
        params![id,artifact.to_string()],
    ).unwrap();
    let with_artifact = journal.reader.read_resources(id, &[]).unwrap();
    assert_eq!(with_artifact["revision"], 7);
    assert_eq!(
        with_artifact["events"].as_array().unwrap().last().unwrap()["payload"],
        artifact
    );
    assert_eq!(with_artifact["events"][2]["payload"], json!({}));
    assert!(!with_artifact
        .to_string()
        .contains("CONTEXT_BODY_NOT_NEEDED"));
    assert_eq!(
        journal
            .reader
            .read_resources("session:missing", &[])
            .unwrap_err()
            .code,
        "session_not_found"
    );
    {
        let connection = journal.lock().unwrap();
        connection
            .execute_batch("PRAGMA ignore_check_constraints=ON;")
            .unwrap();
        connection
            .execute(
                "UPDATE session_events SET payload_json='{' WHERE session_id=?1 AND sequence=2",
                [id],
            )
            .unwrap();
    }
    let error = journal.reader.read_resources(id, &[]).unwrap_err();
    assert_eq!(error.code, "session_resource_read_failed");
    assert!(error.message.contains("malformed JSON"));
}

#[test]
fn compact_run_lifecycle_projects_fields_and_preserves_journal_revision() {
    let journal = LocalAgentJournal::open(Path::new(":memory:")).unwrap();
    let session_id = "session:compact-status";
    let run_id = "run:compact-status";
    journal
        .create_session(session_id, "Stored title", &json!([]), None, None)
        .unwrap();
    journal
        .append(&json!({"type":"message.committed","sessionId":session_id,
        "payload":{"messageId":"message:compact","role":"user","content":"Stored body"}}))
        .unwrap();
    let runtime = runtime_snapshot();
    let mut expected = Vec::new();
    let mut append = |event: Value, payload: Value| {
        let stored = journal.append(&event).unwrap();
        let mut narrow = json!({"sessionId":session_id,"sequence":stored["sequence"],
            "type":event["type"],"payload":payload});
        for key in ["runId", "callId"] {
            if let Some(value) = event.get(key) {
                narrow[key] = value.clone();
            }
        }
        expected.push(narrow);
    };
    append(
        json!({"type":"run.started","sessionId":session_id,"runId":run_id,
        "payload":{"inputMessageId":"message:compact","workspaceBindings":[],"runtimeSnapshot":runtime}}),
        json!({}),
    );
    for (suffix, mode) in [("blocking", None), ("deferred", Some("continue"))] {
        let interaction_id = format!("interaction:{suffix}");
        let mut event = json!({"type":"interaction.requested","sessionId":session_id,"runId":run_id,
            "callId":format!("call:{suffix}"),"payload":{"interactionId":interaction_id,
            "providerCallId":format!("provider:{suffix}"),"kind":"question","prompt":"Stored prompt","allowFreeform":true}});
        let mut payload = json!({"interactionId":interaction_id});
        if let Some(mode) = mode {
            event["payload"]["mode"] = json!(mode);
            payload["mode"] = json!(mode);
        }
        append(event, payload);
    }
    append(
        json!({"type":"run.waiting","sessionId":session_id,"runId":run_id,
        "payload":{"reason":"userInput","detail":"Stored detail"}}),
        json!({"reason":"userInput"}),
    );
    append(
        json!({"type":"run.finishing","sessionId":session_id,"runId":run_id,
        "payload":{"outcome":"cancelled"}}),
        json!({}),
    );
    append(
        json!({"type":"run.runtime.released","sessionId":session_id,"runId":run_id,
        "payload":{"runRuntimeSnapshotRef":runtime["runRuntimeSnapshotRef"],
        "extensionGenerationRef":runtime["extensionGenerationRef"],"kernelCatalogSnapshotRef":runtime["kernelCatalogSnapshotRef"],
        "providerRuntimeRef":runtime["provider"]["providerRuntimeRef"],"pluginInstanceRefs":[],"alreadyReleased":false}}),
        json!({}),
    );
    append(
        json!({"type":"run.settled","sessionId":session_id,"runId":run_id,
        "payload":{"outcome":"cancelled"}}),
        json!({"outcome":"cancelled"}),
    );
    append(
        json!({"type":"conversation.revised","sessionId":session_id,
        "payload":{"commandId":"command:edit","messageId":"message:compact","fromSequence":2,"throughSequence":9}}),
        json!({"fromSequence":2,"throughSequence":9}),
    );
    journal.append(&json!({"type":"session.model-settings.updated","sessionId":session_id,
        "payload":{"commandId":"command:settings","settings":{"profileId":"profile:stored","reasoningEffortOverride":null}}})).unwrap();
    let read = journal.read_run_lifecycle(session_id, 0).unwrap();
    assert_eq!(
        read,
        json!({"sessionId":session_id,"revision":11,"events":expected})
    );
    let encoded = read.to_string();
    for excluded in [
        "Stored",
        "runtimeSnapshot",
        "kernelCatalogSnapshotRef",
        "occurredAt",
        "eventId",
        "profileId",
    ] {
        assert!(
            !encoded.contains(excluded),
            "unexpected full payload field: {excluded}"
        );
    }
    assert_eq!(
        journal.read_run_lifecycle(session_id, 8).unwrap(),
        json!({"sessionId":session_id,"revision":11,"events":expected[6..]})
    );
    assert_eq!(
        journal.read_run_lifecycle(session_id, 11).unwrap(),
        json!({"sessionId":session_id,"revision":11,"events":[]})
    );
    assert_eq!(
        journal
            .read_run_lifecycle("session:missing", 0)
            .unwrap_err()
            .code,
        "session_not_found"
    );
}

#[test]
fn encoded_history_publication_matches_decoded_events_and_preserves_read_errors() {
    let store = Store::new();
    let journal = LocalAgentJournal::open(&store.path()).unwrap();
    let id = "session:encoded-history";
    journal
        .create_session(id, "History", &json!([]), None, None)
        .unwrap();
    journal
        .append(&json!({"type":"message.committed", "sessionId":id,
        "payload":{"messageId":"message:text", "role":"user",
            "content":"引用 \\\"value\\\"\n🖼 ".repeat(1024)}}))
        .unwrap();
    for after in [0, 1, 2, u64::MAX] {
        let expected = journal
            .publication(
                Value::Array(journal.read_events(id, after).unwrap()),
                id,
                true,
            )
            .unwrap();
        let encoded =
            serde_json::to_vec(&journal.read_events_publication(id, after).unwrap()).unwrap();
        assert_eq!(serde_json::from_slice::<Value>(&encoded).unwrap(), expected);
    }
    assert_eq!(
        journal
            .read_events_publication("session:missing", 0)
            .err()
            .unwrap()
            .code,
        journal.read_events("session:missing", 0).unwrap_err().code
    );
    let connection = Connection::open(store.path()).unwrap();
    connection
        .execute_batch("PRAGMA ignore_check_constraints=ON;")
        .unwrap();
    for payload in ["{", "[1,]", "{\"content\":\"broken\\q\"}"] {
        connection
            .execute(
                "UPDATE session_events SET payload_json=?1 WHERE session_id=?2 AND sequence=2",
                params![payload, id],
            )
            .unwrap();
        let decoded = journal.read_events(id, 0).unwrap_err();
        let encoded = journal.read_events_publication(id, 0).err().unwrap();
        assert_eq!(encoded.code, decoded.code);
        assert_eq!(encoded.message, decoded.message);
    }
}

#[test]
fn startup_permission_replay_preserves_history_and_reports_unobserved_corruption() {
    let store = Store::new();
    let journal = LocalAgentJournal::open(&store.path()).unwrap();
    let id = "session:startup";
    journal
        .create_session(id, "Startup", &json!([]), None, None)
        .unwrap();
    let message = journal
        .append(&json!({"type":"message.committed", "sessionId":id,
            "payload":{"messageId":"message:large", "role":"user",
                "content":"历史正文 \\\"quoted\\\"\n".repeat(8192)}}))
        .unwrap();
    let permissions = journal
        .append(
            &json!({"type":"session.permissions.updated", "sessionId":id,
            "payload":{"commandId":"command:permissions", "patches":{
                "agent.permissions.shell":"ask", "agent.permissions.workspaceMutation":"plan"}}}),
        )
        .unwrap();
    let history = journal.read_events(id, 0).unwrap();
    let expected = journal.effective_permissions(id).unwrap().settings.clone();
    assert!(!KernelPermissionModel::observes(&message));
    assert!(KernelPermissionModel::observes(&permissions));
    for kind in KernelPermissionModel::observed_event_types() {
        assert!(KernelPermissionModel::observes(&json!({"type":kind})));
    }
    drop(journal);
    let restored = LocalAgentJournal::open(&store.path()).unwrap();
    assert_eq!(
        restored.effective_permissions(id).unwrap().settings,
        expected
    );
    assert_eq!(restored.read_events(id, 0).unwrap(), history);
    drop(restored);

    // Filtering is not permission to hide corrupt history: both ignored
    // bodies and permission events must retain the original decoder error.
    let connection = Connection::open(store.path()).unwrap();
    connection
        .execute_batch("PRAGMA ignore_check_constraints=ON;")
        .unwrap();
    let check_corrupt = |event: &Value, kind: &str| {
        let sequence = event["sequence"].as_i64().unwrap();
        connection
            .execute(
                "UPDATE session_events SET event_type=?3,payload_json='{' WHERE session_id=?1 AND sequence=?2",
                params![id, sequence, kind],
            )
            .unwrap();
        let error = LocalAgentJournal::open(&store.path())
            .err()
            .expect("corrupt history must fail startup");
        let original = decode_json("{", "permission_model_restore_failed").unwrap_err();
        assert_eq!(error.code, original.code);
        assert_eq!(error.message, original.message);
        connection
            .execute(
                "UPDATE session_events SET payload_json=?3,event_type=?4 WHERE session_id=?1 AND sequence=?2",
                params![id, sequence, event["payload"].to_string(),event["type"].as_str().unwrap()],
            )
            .unwrap();
    };
    let check_history = || {
        check_corrupt(&message, "message.committed");
        check_corrupt(&permissions, "session.permissions.updated");
    };
    check_history();

    // A broken context can predate the expression index on its JSON payload.
    connection
        .execute_batch("DROP INDEX session_context_request")
        .unwrap();
    check_corrupt(&message, "context.composed");
    check_history();
}

#[test]
fn history_writer_does_not_interrupt_journal_or_command_append() {
    for command in [true, false] {
        let store = Store::new();
        let journal = LocalAgentJournal::open(&store.path()).unwrap();
        journal
            .create_session("session:loop", "Loop", &json!([]), None, None)
            .unwrap();
        let mut other = Connection::open(store.path()).unwrap();
        let batch = other
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::scope(|scope| {
            scope.spawn(|| {
                let commit = settings_commit("command:concurrent");
                let result = if command {
                    journal.commit_command(&commit).map(|_| ())
                } else {
                    journal.append(&commit["events"][0]).map(|_| ())
                };
                tx.send(result).unwrap();
            });
            let early = rx.recv_timeout(std::time::Duration::from_millis(100));
            batch.commit().unwrap();
            assert!(
                matches!(early, Err(std::sync::mpsc::RecvTimeoutError::Timeout)),
                "{early:?}"
            );
            rx.recv_timeout(std::time::Duration::from_secs(6))
                .unwrap()
                .unwrap();
        });
        let facts = journal.read_events("session:loop", 0).unwrap();
        assert_eq!(facts.len(), 2);
        assert_eq!(facts[1]["sequence"], 2);
    }
}

#[test]
fn agent_lifecycle_rejects_a_gap_in_omitted_message_bodies() {
    let journal = LocalAgentJournal::open(Path::new(":memory:")).unwrap();
    let id = "session:missing-middle";
    journal
        .create_session(id, "Owner", &json!([]), None, None)
        .unwrap();
    for message in ["one", "two"] {
        journal
            .append(&json!({"type":"message.committed","sessionId":id,
          "payload":{"messageId":message,"role":"user","content":"body"}}))
            .unwrap();
    }
    journal
        .lock()
        .unwrap()
        .execute(
            "DELETE FROM session_events WHERE session_id=?1 AND sequence=2",
            [id],
        )
        .unwrap();
    assert_eq!(
        journal.reader.read_agent_lifecycle(id).unwrap_err().code,
        "session_event_sequence_gap"
    );
}

#[test]
fn directory_references_keep_malformed_payloads_visible_to_validation() {
    let journal = LocalAgentJournal::open(Path::new(":memory:")).unwrap();
    let id = "session:invalid-reference";
    journal
        .create_session(id, "A", &json!([]), None, None)
        .unwrap();
    journal.lock().unwrap().execute_batch(
        "PRAGMA ignore_check_constraints=ON;
         UPDATE session_events SET event_type='message.committed', payload_json='{' WHERE sequence=1;"
    ).unwrap();
    let error = journal
        .visit_directory_references(&Default::default(), |_, _, _| {})
        .unwrap_err();
    assert_eq!(error.code, "session_directory_reference_read_failed");
}
