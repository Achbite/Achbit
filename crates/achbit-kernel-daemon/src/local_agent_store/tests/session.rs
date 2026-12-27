use super::*;

#[test]
fn session_identities_round_trip_setup_and_unicode_through_sqlite() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("sessions.sqlite3");
    let journal = LocalAgentJournal::open(&path).unwrap();
    let setup = "session:agent-setup:7d0e880e-2e67-4528-b531-126be2b850c9";
    let unicode = "资料员🧪".repeat(384);
    for session in [setup, unicode.as_str()] {
        let run = format!("{session}:run:mq21yoj1:2");
        let runtime_ref = format!("run-runtime:{session}:{run}");
        if session == setup {
            assert_eq!(runtime_ref.len(), 140);
        }
        journal
            .create_session(session, "Setup", &json!([]), None, None)
            .unwrap();
        let mut runtime = runtime_snapshot();
        runtime["runRuntimeSnapshotRef"] = json!(runtime_ref);
        journal.append(&json!({"type":"run.started","sessionId":session,"runId":run,
            "payload":{"inputMessageId":"message:setup","workspaceBindings":[],"runtimeSnapshot":runtime}})).unwrap();
        let command = format!("command:{session}");
        let mut batch = settings_commit(&command);
        batch["command"]["sessionId"] = json!(session);
        batch["events"][0]["sessionId"] = json!(session);
        batch["reply"]["sessionId"] = json!(session);
        journal.commit_command(&batch).unwrap();
        assert_eq!(
            journal.commit_command(&batch).unwrap_err().code,
            "session_command_already_recorded"
        );
    }
    drop(journal);
    let journal = LocalAgentJournal::open(&path).unwrap();
    for session in [setup, unicode.as_str()] {
        let run = format!("{session}:run:mq21yoj1:2");
        let events = journal.read_events(session, 0).unwrap();
        assert_eq!(events.len(), 3);
        assert_eq!(events[1]["sessionId"], session);
        assert_eq!(events[1]["runId"], run);
        assert_eq!(
            events[1]["payload"]["runtimeSnapshot"]["runRuntimeSnapshotRef"],
            format!("run-runtime:{session}:{run}")
        );
        let command = format!("command:{session}");
        let record = journal.read_command(session, &command).unwrap().unwrap();
        assert_eq!(record["reply"]["commandId"], command);
        assert_eq!(record["command"]["sessionId"], session);
    }
    for invalid in ["", "bad\u{0085}id", "bad\0id"] {
        assert_eq!(
            journal.read_events(invalid, 0).unwrap_err().code,
            "local_agent_identity_invalid"
        );
    }
    let mut runtime = runtime_snapshot();
    runtime["runRuntimeSnapshotRef"] = json!(" trailing ");
    assert_eq!(
        validate_run_runtime_snapshot(&runtime).unwrap_err().code,
        "local_agent_identity_invalid"
    );
}

#[test]
fn coordinator_output_audience_survives_journal_validation() {
    let mut event = json!({"type":"provider.turn.settled","sessionId":"session:main","runId":"run:background",
        "payload":{"providerRequestId":"request:one","purpose":"agent","providerRuntimeRef":"runtime:one",
            "outcome":"completed","orderedCallIds":[],"outputAudience":"internal"}});
    validate_new_event(&event, false).unwrap();
    for audience in ["user", "progress", "acceptance"] {
        event["payload"]["outputAudience"] = json!(audience);
        validate_new_event(&event, false).unwrap();
    }
    event["payload"]["outputAudience"] = json!("unknown");
    assert!(validate_new_event(&event, false).is_err());
}

#[test]
fn session_subagent_settings_preserve_creation_and_isolate_updates() {
    let store = Store::new();
    let journal = LocalAgentJournal::open(&store.path()).unwrap();
    let settings = json!({"enabled":true,"profileId":"","reasoningEffort":"",
        "maxConcurrent":4,"maxCallsPerRun":8,"maxMembersPerSession":12,
        "allowMemberAnalysis":true,"allowFullConfiguration":false,"presets":"[]"});
    for id in ["session:first", "session:second"] {
        journal
            .create_session_with_recipe(id, id, &json!([]), None, None, None, Some(&settings))
            .unwrap();
    }
    let mut changed = settings.clone();
    changed["enabled"] = json!(false);
    let commit = json!({"command":{"schemaVersion":COMMAND_VERSION,"type":"session.subagent-settings.set",
        "sessionId":"session:first","commandId":"command:subagent-settings","settings":changed},
        "events":[{"type":"session.subagent-settings.updated","sessionId":"session:first",
            "payload":{"commandId":"command:subagent-settings","settings":changed}}],
        "reply":{"schemaVersion":REPLY_VERSION,"sessionId":"session:first","commandId":"command:subagent-settings",
            "status":"accepted","revision":0}});
    journal.commit_command(&commit).unwrap();
    let first = journal.read_events("session:first", 0).unwrap();
    let second = journal.read_events("session:second", 0).unwrap();
    assert_eq!(first.len(), 2);
    assert_eq!(first[0]["payload"]["subagentSettings"], settings);
    assert_eq!(first[1]["payload"]["settings"], changed);
    assert_eq!(second.len(), 1);
    assert_eq!(second[0]["payload"]["subagentSettings"], settings);

    let mut invalid = commit;
    invalid["command"]["commandId"] = json!("command:invalid");
    invalid["command"]["settings"]["maxConcurrent"] = json!(0);
    assert!(journal.commit_command(&invalid).is_err());
    assert_eq!(journal.read_events("session:first", 0).unwrap().len(), 2);
    journal
        .create_session("session:missing", "Missing", &json!([]), None, None)
        .unwrap();
    assert!(
        journal.read_events("session:missing", 0).unwrap()[0]["payload"]
            .get("subagentSettings")
            .is_none()
    );
}

#[test]
fn subagent_settings_freeze_each_run_and_keep_sessions_isolated_after_reopen() {
    let store = Store::new();
    let a = json!({"enabled":false,"profileId":"gpt","reasoningEffort":"max",
        "maxConcurrent":4,"maxCallsPerRun":8,"maxMembersPerSession":12,
        "allowMemberAnalysis":true,"allowFullConfiguration":false,"presets":"[]"});
    let mut b = a.clone();
    b["enabled"] = json!(true);
    b["profileId"] = json!("deepseek");
    b["reasoningEffort"] = json!("medium");
    {
        let journal = LocalAgentJournal::open(&store.path()).unwrap();
        for session in ["session:a", "session:b"] {
            journal
                .create_session_with_recipe(
                    session,
                    session,
                    &json!([]),
                    None,
                    None,
                    None,
                    Some(&a),
                )
                .unwrap();
        }
        let start = |session: &str, run: &str, selected: Option<&Value>| {
            let mut runtime = runtime_snapshot();
            if let Some(selected) = selected {
                runtime["subagentSettings"] = selected.clone();
            }
            journal.append(&json!({"type":"run.started","sessionId":session,"runId":run,
                "payload":{"inputMessageId":"message:fixture","workspaceBindings":[],"runtimeSnapshot":runtime}})).unwrap();
        };
        let change = |session: &str| {
            journal
                .append(
                    &json!({"type":"session.subagent-settings.updated","sessionId":session,
                "payload":{"commandId":"command:change","settings":b}}),
                )
                .unwrap();
        };
        start("session:b", "run:b-active", Some(&a));
        change("session:b");
        journal
            .create_session_with_recipe("session:c", "C", &json!([]), None, None, None, Some(&b))
            .unwrap();

        // Sessions from the per-run-only version need no migration. A later
        // update cannot change a started run which omitted this optional field.
        journal
            .create_session("session:legacy", "Legacy", &json!([]), None, None)
            .unwrap();
        assert!(journal
            .subagent_settings_for_run("session:legacy", "run:new")
            .unwrap()
            .is_none());
        start("session:legacy", "run:legacy-one", Some(&a));
        start("session:legacy", "run:legacy-two", Some(&b));
        assert_eq!(
            journal
                .subagent_settings_for_run("session:legacy", "run:new")
                .unwrap(),
            Some(b.clone())
        );
        start("session:legacy", "run:legacy-omitted", None);
        journal
            .append(
                &json!({"type":"session.subagent-settings.updated","sessionId":"session:legacy",
            "payload":{"commandId":"command:legacy","settings":a}}),
            )
            .unwrap();
    }
    let restored = LocalAgentJournal::open(&store.path()).unwrap();
    for (session, run, expected) in [
        ("session:a", "run:new", &a),
        ("session:b", "run:b-active", &a),
        ("session:b", "run:new", &b),
        ("session:c", "run:new", &b),
        ("session:legacy", "run:legacy-omitted", &b),
        ("session:legacy", "run:new", &a),
    ] {
        assert_eq!(
            restored
                .subagent_settings_for_run(session, run)
                .unwrap()
                .as_ref(),
            Some(expected),
            "{session} {run}"
        );
    }
}

#[test]
fn unified_agent_capabilities_preserve_lineage_and_require_explicit_facts() {
    let capabilities = json!({"messaging":true,"continuation":false,"delegation":false});
    let context = json!({
        "capabilities":capabilities,
        "ownerSessionId":"session:owner", "parentSessionId":"session:parent",
        "parentRunId":"run:parent", "parentCallId":"call:spawn"
    });
    let journal = LocalAgentJournal::open(Path::new(":memory:")).unwrap();
    journal
        .create_session("session:child", "Child", &json!([]), None, Some(&context))
        .unwrap();
    assert_eq!(
        journal.agent_context("session:child").unwrap(),
        Some(context.clone())
    );
    let mut missing = context.clone();
    missing["capabilities"]
        .as_object_mut()
        .unwrap()
        .remove("messaging");
    assert!(validate_agent_context(&missing, "session:child").is_err());
    let mut invalid = context.clone();
    invalid["capabilities"]["delegation"] = json!("false");
    assert_eq!(
        validate_agent_context(&invalid, "session:child")
            .unwrap_err()
            .code,
        "agent_capabilities_invalid"
    );
    let mut role = context;
    role["role"] = json!("analysis");
    assert!(validate_agent_context(&role, "session:child").is_err());

    let created = json!({
        "type":"agent.task.created", "sessionId":"session:owner", "runId":"run:parent", "callId":"call:spawn",
        "payload":{"taskId":"task:child","agentSessionId":"session:child","capabilities":capabilities,
            "createsAgent":false,"displayName":"Child","text":"Continue analysis","delivery":"async"}
    });
    validate_new_event(&created, false).unwrap();
    let mut missing_creation = created.clone();
    missing_creation["payload"]
        .as_object_mut()
        .unwrap()
        .remove("createsAgent");
    assert!(validate_new_event(&missing_creation, false).is_err());
    let mut invalid_creation = created;
    invalid_creation["payload"]["capabilities"]["continuation"] = json!(1);
    assert!(validate_new_event(&invalid_creation, false).is_err());
    validate_new_event(&json!({"type":"agent.closed","sessionId":"session:owner","payload":{"agentSessionId":"session:child"}}), false).unwrap();

    let mut runtime = runtime_snapshot();
    validate_run_runtime_snapshot(&runtime).unwrap();
    runtime["agentCapabilities"] = capabilities;
    validate_run_runtime_snapshot(&runtime).unwrap();
    let mut missing_runtime = runtime.clone();
    missing_runtime
        .as_object_mut()
        .unwrap()
        .remove("agentCapabilities");
    assert!(validate_run_runtime_snapshot(&missing_runtime).is_err());
    runtime["agentCapabilities"]["messaging"] = Value::Null;
    assert!(validate_run_runtime_snapshot(&runtime).is_err());
}

#[test]
fn unavailable_reviewer_preserves_the_error_without_blocking_the_conversation() {
    let journal = LocalAgentJournal::open(Path::new(":memory:")).unwrap();
    journal
        .create_session(
            "session:review-error",
            "Review error",
            &json!([]),
            None,
            None,
        )
        .unwrap();
    let mut runtime = runtime_snapshot();
    let error = json!({"code":"approval_reviewer_prepare_failed", "message":"Missing selected review profile"});
    runtime["approvalReviewerError"] = error.clone();
    journal.append(&json!({"type":"run.started", "sessionId":"session:review-error", "runId":"run:review-error",
        "payload":{"inputMessageId":"message:review-error","workspaceBindings":[],"runtimeSnapshot":runtime}})).unwrap();
    assert_eq!(
        journal
            .run_provider_runtime("session:review-error", "run:review-error", "agent")
            .unwrap()
            .profile_id,
        "profile:test"
    );
    let failure = journal
        .run_provider_runtime("session:review-error", "run:review-error", "approvalReview")
        .err()
        .unwrap();
    assert_eq!(failure.code, error["code"].as_str().unwrap());
    assert_eq!(failure.message, error["message"].as_str().unwrap());
    runtime["approvalReviewer"] = runtime["provider"].clone();
    runtime["approvalReviewer"]["providerRuntimeRef"] = json!("provider-runtime:separate-review");
    assert!(validate_run_runtime_snapshot(&runtime).is_err());
}

#[test]
fn journal_preserves_addressed_member_name_in_review_delivery() {
    let journal = LocalAgentJournal::open(Path::new(":memory:")).unwrap();
    journal
        .create_session("session:lead", "Lead", &json!([]), None, None)
        .unwrap();
    journal.append(&json!({"type":"run.started","sessionId":"session:lead","runId":"run:review",
        "payload":{"inputMessageId":"message:review","workspaceBindings":[],"runtimeSnapshot":runtime_snapshot()}})).unwrap();
    let mut event = json!({"type":"agent.message.received","sessionId":"session:lead","runId":"run:review",
        "payload":{"sourceMemberId":"pi","sourceMemberName":"Pi 复核员","deliveryId":"d1","messageId":"m1","text":"Ready for review"}});
    let saved = journal.append(&event).unwrap();
    assert_eq!(saved["payload"]["sourceMemberName"], "Pi 复核员");
    event["payload"]["messageType"] = json!("ready");
    event["payload"]["senderAwaitingReply"] = json!(true);
    let saved = journal.append(&event).unwrap();
    assert_eq!(saved["payload"]["senderAwaitingReply"], true);
    for invalid in [json!(false), json!("true")] {
        event["payload"]["senderAwaitingReply"] = invalid;
        assert!(journal.append(&event).is_err());
    }
    event["payload"]
        .as_object_mut()
        .unwrap()
        .remove("senderAwaitingReply");
    event["payload"]["sourceMemberName"] = json!("");
    assert!(journal.append(&event).is_err());
}

#[test]
fn journal_persists_explicit_delivery_and_accepts_task_sized_plugin_selection() {
    let journal = LocalAgentJournal::open(Path::new(":memory:")).unwrap();
    journal
        .create_session("session:delivery", "Delivery", &json!([]), None, None)
        .unwrap();
    journal.append(&json!({"type":"run.started", "sessionId":"session:delivery", "runId":"run:delivery",
        "payload":{"inputMessageId":"message:delivery","workspaceBindings":[],"runtimeSnapshot":runtime_snapshot()}})).unwrap();
    let event = json!({"type":"artifacts.presented", "sessionId":"session:delivery", "runId":"run:delivery", "callId":"call:delivery",
        "payload":{"providerCallId":"provider:delivery","items":[{"artifactId":"artifact:report","deliveryId":"delivery:report","label":"Review report"}]}});
    let committed = journal.append(&event).unwrap();
    assert_eq!(
        journal.read_events("session:delivery", 2).unwrap(),
        vec![committed]
    );
    let mut duplicate = event.clone();
    duplicate["payload"]["items"]
        .as_array_mut()
        .unwrap()
        .push(event["payload"]["items"][0].clone());
    assert_eq!(
        journal.append(&duplicate).unwrap_err().code,
        "session_event_invalid"
    );
    let rejected = json!({"type":"session.control.rejected", "sessionId":"session:delivery", "runId":"run:delivery", "callId":"call:invalid",
        "payload":{"providerCallId":"provider:invalid","toolName":"artifact.present","input":{},"error":{"code":"artifact_not_found","message":"Unknown resource"}}});
    journal.append(&rejected).unwrap();
    let rejected_session = json!({"type":"session.control.rejected", "sessionId":"session:delivery", "runId":"run:delivery", "callId":"call:invalid-schedule",
        "payload":{"providerCallId":"provider:invalid-schedule","toolName":"session","input":{"action":"cancelSchedule","scheduleId":"schedule:missing"},"error":{"code":"schedule_not_pending","message":"The schedule is not pending"}}});
    let recorded = journal.append(&rejected_session).unwrap();
    assert_eq!(recorded["payload"], rejected_session["payload"]);
    let selections: Vec<Value> = (0..17).map(|index| json!({"selectionId":format!("selection:{index}"),"uri":format!("plugin://tool-{index}@local"),"label":format!("Tool {index}")})).collect();
    validate_plugin_selection_list(&json!(selections)).unwrap();
    let mut selected = selections[0].clone();
    selected["label"] = json!("😀".repeat(160));
    validate_plugin_selection_list(&json!([selected])).unwrap();
    for invalid in ["a".repeat(161), "a\nb".into(), "   ".into()] {
        selected["label"] = json!(invalid);
        assert!(validate_plugin_selection_list(&json!([selected])).is_err());
    }
    journal.append(&json!({"type":"session.plugins.activated", "sessionId":"session:delivery", "runId":"run:delivery", "callId":"call:plugins",
        "payload":{"providerCallId":"provider:plugins","kernelCatalogSnapshotRef":"catalog:plugins","pluginUris":selections.iter().map(|item|item["uri"].clone()).collect::<Vec<_>>()}})).unwrap();
}

#[test]
fn kernel_retains_only_the_frozen_read_only_run_restriction_after_reopen() {
    let store = Store::new();
    let cases = [
        ("standard", "minimal", false, false, false),
        ("planner", "full", false, false, false),
        ("planner", "full", true, false, true),
        ("standard", "full", true, true, true),
        ("standard", "full", true, false, false),
        ("standard", "full", false, false, false),
    ];
    {
        let journal = LocalAgentJournal::open(&store.path()).unwrap();
        for (i, (role, mode, assigned, duty, restricted)) in cases.iter().enumerate() {
            let s = format!("session:{i}");
            journal
                .create_session(&s, "Run", &json!([]), None, None)
                .unwrap();
            let mut runtime = runtime_snapshot();
            runtime["mode"] = json!(mode);
            runtime["collaborationRole"] = json!(role);
            if *assigned {
                runtime["projectAssignment"] = json!(true);
            }
            if *duty {
                runtime["dutyReadOnly"] = json!(true);
            }
            journal.append(&json!({"type":"run.started","sessionId":s,"runId":"run:one",
                "payload":{"inputMessageId":"message:one","workspaceBindings":[],"runtimeSnapshot":runtime}})).unwrap();
            assert_eq!(
                journal.run_restricts_execution(&s, "run:one").unwrap(),
                *restricted
            );
        }
    }
    let reopened = LocalAgentJournal::open(&store.path()).unwrap();
    for (i, (_, _, _, _, restricted)) in cases.iter().enumerate() {
        assert_eq!(
            reopened
                .run_restricts_execution(&format!("session:{i}"), "run:one")
                .unwrap(),
            *restricted
        );
    }
}

#[test]
fn session_mode_round_trips_and_keeps_started_run_selection() {
    let store = Store::new();
    {
        let journal = LocalAgentJournal::open(&store.path()).unwrap();
        journal
            .create_session("session:mode", "Mode", &json!([]), None, None)
            .unwrap();
        assert_eq!(
            journal.mode_for_run("session:mode", "run:future").unwrap(),
            "full"
        );
        let mut runtime = runtime_snapshot();
        runtime["mode"] = json!("full");
        journal.append(&json!({"type":"run.started","sessionId":"session:mode","runId":"run:mode",
            "payload":{"inputMessageId":"message:mode","workspaceBindings":[],"runtimeSnapshot":runtime}})).unwrap();
        let command = json!({"schemaVersion":COMMAND_VERSION,"type":"session.mode.set","sessionId":"session:mode","commandId":"mode:one","mode":"minimal"});
        journal.commit_command(&json!({"command":command,"events":[{"type":"session.mode.updated","sessionId":"session:mode",
            "payload":{"commandId":"mode:one","mode":"minimal"}}],
            "reply":{"schemaVersion":REPLY_VERSION,"sessionId":"session:mode","commandId":"mode:one","status":"accepted","revision":0}})).unwrap();
        assert_eq!(
            journal.mode_for_run("session:mode", "run:mode").unwrap(),
            "full"
        );
        let mut invalid = command;
        invalid["mode"] = json!("fast");
        assert_eq!(
            validate_command(&invalid).unwrap_err().code,
            "session_mode_invalid"
        );
        runtime["mode"] = json!("fast");
        assert_eq!(
            validate_run_runtime_snapshot(&runtime).unwrap_err().code,
            "session_mode_invalid"
        );
    }
    let restored = LocalAgentJournal::open(&store.path()).unwrap();
    assert_eq!(
        restored.mode_for_run("session:mode", "run:new").unwrap(),
        "minimal"
    );
    assert_eq!(
        restored.mode_for_run("session:mode", "run:mode").unwrap(),
        "full"
    );
}

#[test]
fn task_tool_selection_round_trips_through_run_journal() {
    let store = Store::new();
    let selection = json!({"kernel":["fs.read"],"controls":[],"plugins":false});
    {
        let journal = LocalAgentJournal::open(&store.path()).unwrap();
        journal
            .create_session("session:selection", "Read task", &json!([]), None, None)
            .unwrap();
        let mut runtime = runtime_snapshot();
        runtime["toolSelection"] = selection.clone();
        journal.append(&json!({"type":"run.started","sessionId":"session:selection","runId":"run:selection",
            "payload":{"inputMessageId":"message:selection","workspaceBindings":[],"runtimeSnapshot":runtime}})).unwrap();
        runtime["toolSelection"]["plugins"] = json!("false");
        assert!(validate_run_runtime_snapshot(&runtime).is_err());
    }
    let journal = LocalAgentJournal::open(&store.path()).unwrap();
    let events = journal.read_events("session:selection", 0).unwrap();
    assert_eq!(
        events[1]["payload"]["runtimeSnapshot"]["toolSelection"],
        selection
    );
}

#[test]
fn conversation_title_uses_only_the_first_accepted_input_identity() {
    let store = Store::new();
    let journal = LocalAgentJournal::open(&store.path()).unwrap();
    journal
        .create_session("session:title", "Title", &json!([]), None, None)
        .unwrap();
    assert_eq!(
        journal.first_input_command_id("session:title").unwrap(),
        None
    );
    for (command_id, message_id, text) in [
        (
            "command:first",
            "message:first",
            "Review the database product",
        ),
        ("command:next", "message:next", "Continue implementation"),
    ] {
        journal
            .append(
                &json!({"type":"input.accepted", "sessionId":"session:title",
            "payload":{"commandId":command_id,"messageId":message_id,"text":text}}),
            )
            .unwrap();
    }
    assert_eq!(
        journal
            .first_input_command_id("session:title")
            .unwrap()
            .as_deref(),
        Some("command:first")
    );
    drop(journal);
    let reopened = LocalAgentJournal::open(&store.path()).unwrap();
    assert_eq!(
        reopened
            .first_input_command_id("session:title")
            .unwrap()
            .as_deref(),
        Some("command:first")
    );
}

#[test]
fn interaction_resolution_uses_interaction_identity_without_a_tool_call() {
    let store = Store::new();
    let journal = LocalAgentJournal::open(&store.path()).unwrap();
    journal
        .create_session("session:loop", "Loop", &json!([]), None, None)
        .unwrap();
    journal.append(&json!({"type":"run.started","sessionId":"session:loop","runId":"run:loop",
        "payload":{"inputMessageId":"message:loop","workspaceBindings":[],"runtimeSnapshot":runtime_snapshot()}})).unwrap();
    journal.append(&json!({"type":"interaction.requested","sessionId":"session:loop","runId":"run:loop","callId":"call:question",
        "payload":{"interactionId":"interaction:destination","providerCallId":"provider:question","kind":"confirmation",
            "prompt":"Choose a working directory", "options":[{"id":"draft","label":"Session working directory"}],"allowFreeform":false}})).unwrap();
    let resolved = json!({"type":"interaction.resolved","sessionId":"session:loop","runId":"run:loop",
        "payload":{"interactionId":"interaction:destination","commandId":"command:answer","response":"Session working directory"}});
    let mut missing = resolved.clone();
    missing["payload"]["interactionId"] = json!("interaction:missing");
    let before = journal.read_events("session:loop", 0).unwrap();
    assert_eq!(
        journal.append(&missing).unwrap_err().code,
        "session_event_interaction_missing"
    );
    assert_eq!(journal.read_events("session:loop", 0).unwrap(), before);
    journal.append(&resolved).unwrap();
    drop(journal);
    let reopened = LocalAgentJournal::open(&store.path()).unwrap();
    let events = reopened.read_events("session:loop", 0).unwrap();
    assert_eq!(events.last().unwrap()["type"], "interaction.resolved");
    assert!(events.last().unwrap().get("callId").is_none());
    assert_eq!(events.last().unwrap()["payload"], resolved["payload"]);
}

#[test]
fn deferred_question_reply_keeps_its_identity_through_the_queue_and_storage() {
    let store = Store::new();
    let journal = LocalAgentJournal::open(&store.path()).unwrap();
    journal
        .create_session("session:loop", "Loop", &json!([]), None, None)
        .unwrap();
    journal.append(&json!({"type":"run.started","sessionId":"session:loop","runId":"run:loop",
        "payload":{"inputMessageId":"message:loop","workspaceBindings":[],"runtimeSnapshot":runtime_snapshot()}})).unwrap();
    journal.append(&json!({"type":"interaction.requested","sessionId":"session:loop","runId":"run:loop","callId":"call:question",
        "payload":{"interactionId":"interaction:format","providerCallId":"provider:question","kind":"question","mode":"continue",
            "prompt":"Report format?","allowFreeform":true}})).unwrap();
    let queued = json!({"type":"input.queued","sessionId":"session:loop","runId":"run:loop",
        "payload":{"commandId":"command:answer","messageId":"message:answer","text":"Brief",
            "interactionId":"interaction:format"}});
    let mut missing = queued.clone();
    missing["payload"]["interactionId"] = json!("interaction:missing");
    assert_eq!(
        journal.append(&missing).unwrap_err().code,
        "session_event_interaction_missing"
    );
    let resolved = json!({"type":"interaction.resolved","sessionId":"session:loop","runId":"run:loop",
        "payload":{"interactionId":"interaction:format","commandId":"command:answer","response":"Brief"}});
    journal
        .append_batch(&[queued.clone(), resolved.clone()])
        .unwrap();
    drop(journal);
    let reopened = LocalAgentJournal::open(&store.path()).unwrap();
    let events = reopened.read_events("session:loop", 0).unwrap();
    assert_eq!(events[events.len() - 2]["payload"], queued["payload"]);
    assert_eq!(events.last().unwrap()["payload"], resolved["payload"]);
}

#[test]
fn journal_uses_required_fields_instead_of_a_version_gate() {
    let store = Store::new();
    let path = store.path();
    let journal = LocalAgentJournal::open(&path).unwrap();
    journal
        .create_session("session:shape", "History", &json!([]), None, None)
        .unwrap();
    let before = journal.read_events("session:shape", 0).unwrap();
    assert_eq!(
        journal
            .lock()
            .unwrap()
            .query_row("PRAGMA user_version", [], |row| row.get::<_, u32>(0))
            .unwrap(),
        0
    );
    journal
        .lock()
        .unwrap()
        .execute_batch("PRAGMA user_version=8;")
        .unwrap();
    drop(journal);
    let reopened = LocalAgentJournal::open(&path)
        .expect("required fields remain readable independently of the informational marker");
    assert_eq!(reopened.read_events("session:shape", 0).unwrap(), before);
    assert_eq!(
        reopened
            .lock()
            .unwrap()
            .query_row("PRAGMA user_version", [], |row| row.get::<_, u32>(0))
            .unwrap(),
        8
    );
    reopened
        .lock()
        .unwrap()
        .execute_batch(
            "ALTER TABLE session_events RENAME COLUMN payload_json TO unavailable_payload;",
        )
        .unwrap();
    drop(reopened);
    let error = LocalAgentJournal::open(&path)
        .err()
        .expect("missing required column");
    assert_eq!(error.code, "session_store_schema_incomplete");
    assert!(error.message.contains("payload_json"));
}

#[test]
fn activation_phases_validate_exact_payloads_and_round_trip_through_sqlite() {
    let store = Store::new();
    let journal = LocalAgentJournal::open(&store.path()).unwrap();
    let session_id = "session:activation";
    let run_id = "run:activation";
    journal
        .create_session(session_id, "Activation", &json!([]), None, None)
        .unwrap();
    journal.append(&json!({"type":"run.started", "sessionId":session_id, "runId":run_id,
        "payload":{"inputMessageId":"message:one", "workspaceBindings":[], "runtimeSnapshot":runtime_snapshot()}})).unwrap();
    let event = |kind: &str, payload: Value| json!({"type":kind, "sessionId":session_id, "runId":run_id, "callId":"call:activation", "payload":payload});
    let request = event(
        "session.plugins.requested",
        json!({"providerRequestId":"request:plugin", "providerCallId":"native:plugin",
        "pluginUris":["plugin://one@local", "plugin://two@local"], "workspaceBindingIds":[]}),
    );
    let start = event("session.plugins.preparing", json!({}));
    let failed = event(
        "session.plugins.failed",
        json!({"outcome":"indeterminate", "error":{"code":"activation_unknown", "message":"No receipt."}}),
    );
    assert_eq!(
        journal.append(&request).unwrap_err().code,
        "session_event_request_missing"
    );
    assert_eq!(
        journal.append(&start).unwrap_err().code,
        "session_event_call_missing"
    );
    for fact in [&request, &start, &failed] {
        for key in ["callId", "runId"] {
            let mut malformed = fact.clone();
            malformed.as_object_mut().unwrap().remove(key);
            assert!(validate_new_event(&malformed, false).is_err());
        }
        let mut extra = fact.clone();
        extra["payload"]["extra"] = json!(true);
        assert!(validate_new_event(&extra, false).is_err());
    }
    for (field, value) in [
        ("pluginUris", json!([])),
        (
            "pluginUris",
            json!(["plugin://one@local", "plugin://one@local"]),
        ),
        ("pluginUris", json!(["plugin://missing-source"])),
        ("pluginUris", json!(["plugin://-one@local"])),
        ("workspaceBindingIds", json!(["work:one", "work:one"])),
        ("workspaceBindingIds", json!([false])),
        ("providerCallId", json!("call:activation")),
        ("providerRequestId", json!("")),
    ] {
        let mut malformed = request.clone();
        malformed["payload"][field] = value;
        assert!(
            validate_new_event(&malformed, false).is_err(),
            "{malformed}"
        );
    }
    for (field, value) in [
        ("outcome", json!("completed")),
        ("error", json!({"message":"missing code"})),
        (
            "error",
            json!({"message":"wrong diagnostics", "code":"err", "diagnostics":{}}),
        ),
    ] {
        let mut malformed = failed.clone();
        malformed["payload"][field] = value;
        assert!(
            validate_new_event(&malformed, false).is_err(),
            "{malformed}"
        );
    }
    let parts: Vec<_> = [
        "instructions",
        "sessionControls",
        "tools",
        "workspaceBindings",
        "contextProviders",
        "journalMessages",
        "filesystemReferences",
    ]
    .iter()
    .map(|kind| json!({"kind":kind,"itemCount":1,"requestShapeUnits":1}))
    .collect();
    journal.append(&json!({"type":"context.composed", "sessionId":session_id, "runId":run_id, "payload":{
        "providerRequestId":"request:plugin", "purpose":"agent", "responseConstraint":"normal", "dynamicInstructionBytes":0,
        "messages":[], "workspaceBindings":[], "partitions":parts, "modelView":{"throughSequence":2,"additions":[]},
        "tools":[{"itemId":"plugin.activate", "label":"plugin_activate", "canonicalName":"plugin.activate", "wireName":"plugin_activate", "origin":"sessionControl", "availability":"callable"}]}})).unwrap();
    let turn = json!({"type":"provider.turn.settled", "sessionId":session_id, "runId":run_id, "payload":{
        "providerRequestId":"request:plugin", "providerRuntimeRef":"provider-runtime:test", "purpose":"agent", "outcome":"completed", "orderedCallIds":["call:activation"],
        "toolCallInputs":[{"callId":"call:activation","providerCallId":"native:plugin","toolName":"plugin.activate", "arguments":json!({"pluginUris":request["payload"]["pluginUris"]}).to_string()}]}});
    let mut missing_parent = start.clone();
    missing_parent["callId"] = json!("call:other");
    assert!(journal
        .append_batch(&[request.clone(), missing_parent])
        .is_err());
    assert!(
        journal.read_events(session_id, 3).unwrap().is_empty(),
        "failed append must roll back registration"
    );
    let mut committed = journal.append_batch(&[request, turn]).unwrap();
    committed.push(journal.append(&start).unwrap());
    committed.push(journal.append(&failed).unwrap());
    drop(journal);
    assert_eq!(
        LocalAgentJournal::open(&store.path())
            .unwrap()
            .read_events(session_id, 3)
            .unwrap(),
        committed
    );
}
