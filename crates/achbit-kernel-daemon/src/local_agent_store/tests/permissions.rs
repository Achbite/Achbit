use super::*;

#[test]
fn projection_permissions_report_a_session_deleted_after_the_snapshot() {
    let store = Store::new();
    let journal = LocalAgentJournal::open(&store.path()).unwrap();
    let tools = store.0.join("tool-record.sqlite3");
    Connection::open(&tools)
        .unwrap()
        .execute_batch(include_str!(
            "../../../../../contracts/agent-runtime/tool-record.sql"
        ))
        .unwrap();
    let id = "session:deleted";
    journal
        .create_session(id, "Deleted", &json!([]), None, None)
        .unwrap();
    let mut snapshot = json!({"run":{"runId":"run:deleted"}});
    journal.project_permissions(id, &mut snapshot).unwrap();
    journal
        .delete_archive(&store.path(), &tools, id, &[])
        .unwrap();
    assert_eq!(
        journal
            .project_permissions(id, &mut snapshot)
            .unwrap_err()
            .code,
        "session_not_found"
    );
}

#[test]
fn projection_permissions_preserve_model_errors_without_confirmed_deletion() {
    let journal = LocalAgentJournal::open(Path::new(":memory:")).unwrap();
    let id = "session:retained";
    journal
        .create_session(id, "Retained", &json!([]), None, None)
        .unwrap();
    journal.permissions.write().unwrap().remove(id).unwrap();
    let mut snapshot = json!({"run":{"runId":"run:retained"}});
    let original = journal.project_permissions(id, &mut snapshot).unwrap_err();
    assert_eq!(original.code, "kernel_permission_model_invalid");

    // Simulate an unreadable archive without depending on filesystem permissions.
    *journal.lock().unwrap() = Connection::open_in_memory().unwrap();
    let failed_check = journal.project_permissions(id, &mut snapshot).unwrap_err();
    assert_eq!(failed_check.code, original.code);
    assert!(failed_check.message.starts_with(&original.message));
    assert!(failed_check.message.contains("session_archive_read_failed"));
}

#[test]
fn approval_review_journal_preserves_read_calls_and_rejects_executable_controls() {
    let mut event = json!({"type":"provider.turn.settled", "sessionId":"session:review", "runId":"run:review",
        "payload":{"providerRequestId":"request:review", "purpose":"approvalReview",
        "providerRuntimeRef":"provider-runtime:test", "outcome":"completed", "orderedCallIds":["call:read"],
        "toolCallInputs":[{"callId":"call:read","providerCallId":"provider:read","toolName":"fs.read","arguments":"{}"}]}});
    validate_new_event(&event, false).unwrap();
    event["payload"]["toolCallInputs"][0]["toolName"] = json!("session.read");
    validate_new_event(&event, false).unwrap();
    event["payload"]["toolCallInputs"][0]["toolName"] = json!("bash");
    assert_eq!(
        validate_new_event(&event, false).unwrap_err().code,
        "approval_review_tool_invalid"
    );
    event["payload"]["orderedCallIds"] = json!([]);
    event["payload"]["toolCallInputs"][0]["error"] = json!({"code":"unknown_tool", "message":"Not admitted",
        "issues":[{"path":"$.name","rule":"tool","message":"Not a review read tool"}]});
    validate_new_event(&event, false).unwrap();
    event["payload"]
        .as_object_mut()
        .unwrap()
        .remove("toolCallInputs");
    event["payload"]["orderedCallIds"] = json!(["call:read"]);
    event["payload"]["orderedOutputBlocks"] = json!([{"kind":"toolCall","outputIndex":0,
        "callId":"call:read","providerCallId":"provider:read","toolName":"fs.read",
        "item":{"type":"function_call","call_id":"provider:read","name":"frozen_read_alias","arguments":"{}"}}]);
    validate_new_event(&event, false).unwrap();
    event["payload"]["orderedOutputBlocks"][0]["toolName"] = json!("session.control");
    assert_eq!(
        validate_new_event(&event, false).unwrap_err().code,
        "approval_review_tool_invalid"
    );
    event["payload"]["orderedOutputBlocks"][0]["kind"] = json!("providerHosted");
    assert_eq!(
        validate_new_event(&event, false).unwrap_err().code,
        "approval_review_tool_invalid"
    );
}

#[test]
fn approval_review_input_uses_the_request_budget_and_stays_purpose_scoped() {
    let partitions = [
        "instructions",
        "sessionControls",
        "tools",
        "workspaceBindings",
        "contextProviders",
        "journalMessages",
        "filesystemReferences",
    ]
    .map(|kind| json!({"kind":kind,"itemCount":0,"requestShapeUnits":usize::from(kind == "instructions")}));
    let mut event = json!({"type":"context.composed","sessionId":"session:review","runId":"run:review",
        "payload":{"providerRequestId":"request:review", "purpose":"approvalReview","responseConstraint":"normal",
        "dynamicInstructionBytes":0,"messages":[],"workspaceBindings":[],"tools":[],"partitions":partitions,
        "reviewInput":{"instructions":"Read evidence.","content":"evidence ".repeat(4000)}}});
    validate_new_event(&event, false).unwrap();
    event["payload"]["purpose"] = json!("agent");
    assert_eq!(
        validate_new_event(&event, false).unwrap_err().code,
        "approval_review_input_invalid"
    );
}

#[test]
fn approval_required_read_disposition_is_not_a_dependency_or_execution() {
    let mut event = json!({"type":"tool.not-executed","sessionId":"session:review","runId":"run:review","callId":"call:read",
        "payload":{"attemptId":"attempt:read","reason":"approvalRequired"}});
    validate_new_event(&event, false).unwrap();
    event["payload"]["predecessorCallId"] = json!("call:other");
    assert_eq!(
        validate_new_event(&event, false).unwrap_err().code,
        "tool_not_executed_invalid"
    );
    event["payload"]
        .as_object_mut()
        .unwrap()
        .remove("predecessorCallId");
    event["payload"]["reason"] = json!("dependencyFailed");
    assert_eq!(
        validate_new_event(&event, false).unwrap_err().code,
        "tool_not_executed_invalid"
    );
}

#[test]
fn approval_review_uses_its_frozen_model_without_changing_the_conversation_model() {
    let journal = LocalAgentJournal::open(Path::new(":memory:")).unwrap();
    journal
        .create_session("session:review", "Review", &json!([]), None, None)
        .unwrap();
    let mut runtime = runtime_snapshot();
    runtime["approvalReviewer"] = json!({
        "providerRuntimeRef": "provider-runtime:review",
        "profileId": "profile:review",
        "contextWindowTokens": 4096,
        "maxOutputTokens": 1024,
        "apiSurface": "anthropicMessages",
        "hostedWebSearch": "none"
    });
    journal.append(&json!({"type":"run.started", "sessionId":"session:review", "runId":"run:review",
        "payload":{"inputMessageId":"message:review","workspaceBindings":[],"runtimeSnapshot":runtime}})).unwrap();
    let conversation = journal
        .run_provider_runtime("session:review", "run:review", "agent")
        .unwrap();
    let reviewer = journal
        .run_provider_runtime("session:review", "run:review", "approvalReview")
        .unwrap();
    assert_eq!(conversation.profile_id, "profile:test");
    assert_eq!(reviewer.profile_id, "profile:review");
    assert_eq!(reviewer.max_output_tokens, 1024);
    assert_eq!(reviewer.web_search_owner, "unavailable");
    runtime["approvalReviewer"]["providerRuntimeRef"] =
        runtime["provider"]["providerRuntimeRef"].clone();
    assert!(validate_run_runtime_snapshot(&runtime).is_err());
}

#[test]
fn plan_authority_lasts_through_todo_updates_and_expires_on_run_finishing() {
    let journal = LocalAgentJournal::open(Path::new(":memory:")).unwrap();
    journal
        .create_session("session:scope", "Scope", &json!([]), None, None)
        .unwrap();
    journal.append(&json!({"type":"run.started", "sessionId":"session:scope", "runId":"run:scope",
        "payload":{"inputMessageId":"message:scope","workspaceBindings":[],"runtimeSnapshot":runtime_snapshot()}})).unwrap();
    journal.append(&json!({"type":"plan.published", "sessionId":"session:scope", "runId":"run:scope", "callId":"call:plan",
        "payload":{"providerCallId":"provider:plan", "planId":"plan:scope", "revision":1,
            "title":"Write result", "summary":"Write the approved file.",
            "steps":[{"stepId":"write","title":"Write result","details":"Write result.txt"}],
            "mutationManifest":[{"workspaceId":"workspace:scope","operation":"fs.write","target":"result.txt"}]}})).unwrap();
    let confirmed = json!({
        "type":"plan.confirmed", "sessionId":"session:scope", "runId":"run:scope", "callId":"call:plan",
        "payload":{"planId":"plan:scope", "revision":1, "commandId":"command:confirm", "decisionId":"decision:scope", "authorities":[{
            "authorityId":"authority:scope", "planId":"plan:scope", "revision":1, "decisionId":"decision:scope",
            "sessionId":"session:scope", "runId":"run:scope", "workspaceId":"workspace:scope",
            "coveredOperations":[{"workspaceId":"workspace:scope", "operation":"fs.write", "target":"result.txt"}]
        }]}
    });
    journal.append(&confirmed).unwrap();
    let authorities = journal.active_plan_authorities("session:scope").unwrap();
    assert_eq!(
        authorities,
        Some(
            confirmed["payload"]["authorities"]
                .as_array()
                .unwrap()
                .clone()
        )
    );
    journal
        .append(
            &json!({"type":"todo.updated", "sessionId":"session:scope", "runId":"run:scope",
        "payload":{"revision":1,"items":[{"text":"Done","status":"completed"}]}}),
        )
        .unwrap();
    assert_eq!(
        journal.active_plan_authorities("session:scope").unwrap(),
        authorities
    );
    journal
        .append(
            &json!({"type":"run.finishing", "sessionId":"session:scope", "runId":"run:scope",
        "payload":{"outcome":"cancelled"}}),
        )
        .unwrap();
    assert_eq!(
        journal.active_plan_authorities("session:scope").unwrap(),
        None
    );
    assert!(validate_todo_items(&json!([{"text":"Task","status":"invented"}])).is_err());
    validate_todo_items(&json!([])).unwrap();
    validate_todo_items(&json!([{"text":"Task","status":"blocked"}])).unwrap();
}

#[test]
fn journal_records_explicit_gui_rebind_with_its_tool_view() {
    let journal = LocalAgentJournal::open(Path::new(":memory:")).unwrap();
    journal
        .create_session("session:rebind", "Rebind", &json!([]), None, None)
        .unwrap();
    let runtime = runtime_snapshot();
    journal.append(&json!({"type":"run.started","sessionId":"session:rebind","runId":"run:rebind",
        "payload":{"inputMessageId":"message:rebind","workspaceBindings":[],"runtimeSnapshot":runtime}})).unwrap();
    let binding = |host: &str| json!({"hostInstanceId":host,"windowLabel":"main"});
    let mut tool_view = serde_json::Map::new();
    for key in [
        "extensionGenerationRef",
        "kernelCatalogSnapshotRef",
        "instructions",
        "tools",
        "toolPromptContributions",
        "providerToolAliases",
        "selectedPlugins",
    ] {
        tool_view.insert(key.to_string(), runtime[key].clone());
    }
    let command = json!({"schemaVersion":COMMAND_VERSION,"type":"run.host.rebind","commandId":"command:rebind",
        "sessionId":"session:rebind","runId":"run:rebind","expectedHostBinding":binding("gui:old"),"hostBinding":binding("gui:new")});
    let event = json!({"type":"run.host.rebound","sessionId":"session:rebind","runId":"run:rebind",
        "payload":{"commandId":"command:rebind","previousBinding":binding("gui:old"),"hostBinding":binding("gui:new"),"toolView":tool_view}});
    let commit = json!({"command":command,"events":[event],"reply":{"schemaVersion":REPLY_VERSION,
        "commandId":"command:rebind","sessionId":"session:rebind","status":"accepted","revision":0}});
    assert_eq!(
        journal.commit_command(&commit).unwrap()["status"],
        "accepted"
    );
    assert_eq!(
        journal.read_events("session:rebind", 2).unwrap()[0]["payload"],
        event["payload"]
    );
    assert_eq!(
        journal.commit_command(&commit).unwrap_err().code,
        "session_command_already_recorded"
    );
}

#[test]
fn request_resource_views_include_consumed_files_and_directories_and_keep_old_views() {
    let journal = LocalAgentJournal::open(Path::new(":memory:")).unwrap();
    journal
        .create_session("session:loop", "Resources", &json!([]), None, None)
        .unwrap();
    append_model_settings_and_rejected_call(&journal);
    let mut receipt = journal
        .read_events("session:loop", 0)
        .unwrap()
        .into_iter()
        .find(|event| event["type"] == "context.composed")
        .unwrap()["payload"]
        .clone();
    let reference = json!({"referenceId":"reference:image", "workspaceId":"workspace:image", "logicalPath":"screen.png",
        "displayName":"screen.png", "kind":"file", "mediaType":"image/png", "byteLength":8});
    let directory = json!({"referenceId":"reference:directory", "workspaceId":"workspace:directory", "logicalPath":".",
        "displayName":"Reference directory", "kind":"directory"});
    journal.append(&json!({"type":"input.queued", "sessionId":"session:loop", "runId":"run:loop",
        "payload":{"commandId":"command:image", "messageId":"message:image", "text":"", "filesystemReferences":[reference, directory]}})).unwrap();
    assert_eq!(
        journal
            .provider_workspace_binding_ids("session:loop", "run:loop", "provider-request:loop")
            .unwrap(),
        Vec::<String>::new()
    );
    assert!(!journal
        .has_workspace_binding_view("session:loop", "run:loop", &["workspace:image".into()])
        .unwrap());
    journal.append(&json!({"type":"message.committed", "sessionId":"session:loop", "runId":"run:loop",
        "payload":{"messageId":"message:image", "role":"user", "content":"", "filesystemReferences":[reference, directory]}})).unwrap();
    journal.append(&json!({"type":"session.directory-index.attached", "sessionId":"session:loop",
        "payload":{"commandId":"command:image", "workspaceBinding":{"workspaceId":"workspace:directory","displayName":"Reference directory"}}})).unwrap();
    assert_eq!(
        journal
            .run_workspace_binding_ids("session:loop", "run:loop")
            .unwrap(),
        vec!["workspace:directory"]
    );
    receipt["providerRequestId"] = json!("provider-request:image");
    receipt["workspaceBindings"] = json!([{"itemId":"workspace:image","label":"screen.png"}, {"itemId":"workspace:directory","label":"Reference directory"}]);
    journal.append(&json!({"type":"context.composed", "sessionId":"session:loop", "runId":"run:loop", "payload":receipt})).unwrap();
    assert_eq!(
        journal
            .provider_workspace_binding_ids("session:loop", "run:loop", "provider-request:image")
            .unwrap(),
        vec!["workspace:image", "workspace:directory"]
    );
    assert!(journal
        .has_workspace_binding_view(
            "session:loop",
            "run:loop",
            &["workspace:image".into(), "workspace:directory".into()]
        )
        .unwrap());
    assert!(journal
        .has_workspace_binding_view("session:loop", "run:loop", &[])
        .unwrap());
    assert_eq!(
        journal
            .provider_workspace_binding_ids("session:loop", "run:loop", "provider-request:loop")
            .unwrap(),
        Vec::<String>::new()
    );
    assert!(!journal
        .has_workspace_binding_view(
            "session:loop",
            "run:loop",
            &["workspace:other-project".into()]
        )
        .unwrap());
}

#[test]
fn directory_bindings_change_only_the_active_run_and_preserve_initial_facts() {
    let journal = LocalAgentJournal::open(Path::new(":memory:")).unwrap();
    journal
        .create_session("session:bindings", "Bindings", &json!([]), None, None)
        .unwrap();
    journal.append(&json!({"type":"run.started", "sessionId":"session:bindings", "runId":"run:bindings",
        "payload":{"inputMessageId":"message:bindings", "workspaceBindings":[{"workspaceId":"workspace:initial","displayName":"Initial"}],
        "runtimeSnapshot":runtime_snapshot()}})).unwrap();
    let added = journal.append(&json!({"type":"session.directory-index.attached", "sessionId":"session:bindings",
        "payload":{"commandId":"command:add", "workspaceBinding":{"workspaceId":"workspace:added","displayName":"Added"}}})).unwrap();
    let sequence = added["sequence"].as_i64().unwrap();
    assert_eq!(
        journal
            .run_workspace_binding_ids_at("session:bindings", "run:bindings", sequence - 1)
            .unwrap(),
        vec!["workspace:initial"]
    );
    assert_eq!(
        journal
            .run_workspace_binding_ids("session:bindings", "run:bindings")
            .unwrap(),
        vec!["workspace:initial", "workspace:added"]
    );
    journal
        .append(
            &json!({"type":"session.directory-index.detached", "sessionId":"session:bindings",
        "payload":{"commandId":"command:detach", "workspaceId":"workspace:added"}}),
        )
        .unwrap();
    assert_eq!(
        journal
            .run_workspace_binding_ids("session:bindings", "run:bindings")
            .unwrap(),
        vec!["workspace:initial"]
    );
    assert_eq!(
        journal
            .run_workspace_binding_ids_at("session:bindings", "run:bindings", sequence)
            .unwrap(),
        vec!["workspace:initial", "workspace:added"]
    );
    journal.append(&json!({"type":"run.finishing", "sessionId":"session:bindings", "runId":"run:bindings", "payload":{"outcome":"cancelled"}})).unwrap();
    journal.append(&json!({"type":"session.directory-index.attached", "sessionId":"session:bindings",
        "payload":{"commandId":"command:later", "workspaceBinding":{"workspaceId":"workspace:later","displayName":"Later"}}})).unwrap();
    assert_eq!(
        journal
            .run_workspace_binding_ids("session:bindings", "run:bindings")
            .unwrap(),
        vec!["workspace:initial"]
    );
    assert_eq!(
        journal.read_events("session:bindings", 0).unwrap()[1]["payload"]["workspaceBindings"],
        json!([{"workspaceId":"workspace:initial","displayName":"Initial"}])
    );
}

#[test]
fn revised_conversation_excludes_browser_grants_but_keeps_journal_facts() {
    let store = Store::new();
    let journal = LocalAgentJournal::open(&store.path()).unwrap();
    journal
        .create_session(
            "session:loop",
            "Loop",
            &json!([]),
            Some("profile:test"),
            None,
        )
        .unwrap();
    journal
        .append(&json!({"type":"input.accepted","sessionId":"session:loop",
        "payload":{"commandId":"command:first","messageId":"message:loop","text":"First message"}}))
        .unwrap();
    append_model_settings_and_rejected_call(&journal);
    let grant = |id: &str| {
        journal.append(&json!({"type":"tool.requested", "sessionId":"session:loop", "runId":"run:loop", "callId":id,
            "payload":{"providerCallId":format!("provider:{id}"),"attemptId":format!("attempt:{id}"),"toolName":"web.open","input":{}}})).unwrap();
        journal.append(&json!({"type":"approval.requested", "sessionId":"session:loop", "runId":"run:loop", "callId":id,
            "payload":{"approvalId":id,"preview":{"summary":"Use browser","effects":["external"],"logicalTargets":["browser:test"],"authorizationScope":"sessionBrowser"}}})).unwrap();
        journal.append(&json!({"type":"approval.resolved", "sessionId":"session:loop", "runId":"run:loop", "callId":id,
            "payload":{"approvalId":id,"commandId":id,"authorityId":id,"decision":"allow"}})).unwrap();
    };
    grant("call:before");
    let input = journal.append(&json!({"type":"input.accepted","sessionId":"session:loop",
        "payload":{"commandId":"command:input","messageId":"message:edit","text":"Edit this message"}})).unwrap();
    grant("call:after");
    assert_eq!(
        journal
            .session_browser_authority("session:loop")
            .unwrap()
            .as_deref(),
        Some("call:after")
    );
    let reopened = LocalAgentJournal::open(&store.path()).unwrap();
    assert_eq!(
        reopened
            .session_browser_authority("session:loop")
            .unwrap()
            .as_deref(),
        Some("call:after")
    );
    drop(reopened);
    let before = journal.read_events("session:loop", 0).unwrap();
    let edit_command = json!({"schemaVersion":COMMAND_VERSION,"type":"message.edit","sessionId":"session:loop",
        "commandId":"command:edit","messageId":"message:edit","expectedRevision":before.last().unwrap()["sequence"],"text":"Revised message"});
    journal.commit_command(&json!({"command":edit_command,
        "events":[{"type":"conversation.revised","sessionId":"session:loop",
            "payload":{"commandId":"command:edit","messageId":"message:edit","fromSequence":input["sequence"],"throughSequence":before.last().unwrap()["sequence"]}}],
        "reply":{"schemaVersion":REPLY_VERSION,"sessionId":"session:loop","commandId":"command:edit","status":"accepted","revision":0}
    })).unwrap();
    assert_eq!(
        journal
            .read_command("session:loop", "command:edit")
            .unwrap()
            .unwrap()["command"],
        edit_command
    );
    assert_eq!(
        journal
            .session_browser_authority("session:loop")
            .unwrap()
            .as_deref(),
        Some("call:before")
    );
    assert_eq!(
        &journal.read_events("session:loop", 0).unwrap()[..before.len()],
        before.as_slice()
    );
    let first_input = before
        .iter()
        .find(|event| event["type"] == "input.accepted")
        .unwrap();
    let latest = journal.read_events("session:loop", 0).unwrap();
    journal.append(&json!({"type":"conversation.revised","sessionId":"session:loop",
        "payload":{"commandId":"command:edit-first","messageId":first_input["payload"]["messageId"],"fromSequence":first_input["sequence"],"throughSequence":latest.last().unwrap()["sequence"]}})).unwrap();
    assert_eq!(
        journal.session_browser_authority("session:loop").unwrap(),
        None
    );
    drop(journal);
    let reopened = LocalAgentJournal::open(&store.path()).unwrap();
    assert_eq!(
        reopened.session_browser_authority("session:loop").unwrap(),
        None
    );
}

#[test]
fn workspace_binding_queries_revalidate_receipts_without_coercing_strings_or_null() {
    let journal = LocalAgentJournal::open(Path::new(":memory:")).unwrap();
    let session = "session:bindings";
    let run = "run:bindings";
    journal
        .create_session(session, "Bindings", &json!([]), None, None)
        .unwrap();
    journal
        .append(
            &json!({"type":"run.started", "sessionId":session, "runId":run,
        "payload":{"inputMessageId":"message:bindings", "workspaceBindings":[],
        "runtimeSnapshot":runtime_snapshot()}}),
        )
        .unwrap();
    let read = || journal.run_workspace_binding_ids(session, run);
    assert!(read().unwrap().is_empty());

    // Simulate a damaged old store without changing production write validation.
    journal
        .lock()
        .unwrap()
        .execute_batch("CREATE TEMP TABLE session_events AS SELECT * FROM main.session_events")
        .unwrap();
    let replace = |encoded: &str| {
        journal
            .lock()
            .unwrap()
            .execute(
                "UPDATE session_events SET payload_json=?1 WHERE event_type='run.started'",
                [encoded],
            )
            .unwrap();
    };
    for (encoded, code) in [
        ("{}", "session_run_workspace_snapshot_corrupt"),
        ("[[]]", "session_run_workspace_snapshot_corrupt"),
        (
            r#"{"workspaceBindings":[],"unrelated":1e9999}"#,
            "session_run_workspace_snapshot_corrupt",
        ),
        (
            r#"{"workspaceBindings":[],"unrelated":"\uD800"}"#,
            "session_run_workspace_snapshot_corrupt",
        ),
        (r#"{"workspaceBindings":null}"#, "session_binding_invalid"),
        (r#"{"workspaceBindings":"[]"}"#, "session_binding_invalid"),
        (
            r#"{"workspaceBindings":[],"unrelated":}"#,
            "session_run_workspace_snapshot_corrupt",
        ),
    ] {
        replace(encoded);
        assert_eq!(read().unwrap_err().code, code, "{encoded}");
    }
    let binding = json!({"workspaceId":"workspace:current","displayName":"Current"});
    replace(&json!({"workspaceBindings":[binding,binding]}).to_string());
    assert_eq!(read().unwrap_err().code, "session_binding_duplicate");
    replace(
        &json!({"workspaceBindings":[binding],"runtimeSnapshot":{"tools":"x".repeat(100_000)}})
            .to_string(),
    );
    assert_eq!(read().unwrap(), vec!["workspace:current"]);
}
