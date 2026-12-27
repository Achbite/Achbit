use super::*;

#[test]
fn reassessment_links_a_new_run_without_reusing_a_provider_retry_or_authority() {
    let mut command = json!({"schemaVersion":COMMAND_VERSION,"type":"run.reassess",
        "sessionId":"session:test","commandId":"command:test","runId":"run:old"});
    validate_command(&command).unwrap();
    command["authorityId"] = json!("authority:old");
    assert!(validate_command(&command).is_err());

    let start = json!({"type":"run.started","sessionId":"session:test","runId":"run:new",
        "payload":{"inputMessageId":"message:original","workspaceBindings":[],
            "runtimeSnapshot":runtime_snapshot(),"reassessedRunId":"run:old"}});
    validate_new_event(&start, false).unwrap();
    for (field, value) in [
        (
            "continuation",
            json!({"runId":"run:old","providerRequestId":"request:old","retryAt":0}),
        ),
        (
            "contextStart",
            json!({"historyThroughSequence":3,"previousProfileId":"profile:old"}),
        ),
    ] {
        let mut conflict = start.clone();
        conflict["payload"][field] = value;
        assert!(validate_new_event(&conflict, false).is_err());
    }
    validate_run_settlement(&json!({"outcome":"cancelled","reassess":true})).unwrap();
    assert!(validate_run_settlement(&json!({"outcome":"cancelled","reassess":false})).is_err());
    assert!(validate_run_settlement(&json!({
        "outcome":"completed","finalMessageId":"message:result","reassess":true
    }))
    .is_err());
}

#[test]
fn first_replay_index_waits_for_the_catalog_transaction() {
    let store = Store::new();
    let path = store.path();
    let reader = SessionCatalogReader::open(&path).unwrap();
    let mut connection = reader.lock().unwrap();
    let tx = connection.transaction().unwrap();
    tx.query_row("SELECT count(*) FROM session_events", [], |row| {
        row.get::<_, i64>(0)
    })
    .unwrap();
    let other = reader.clone();
    let (done, completed) = std::sync::mpsc::channel();
    let writer = std::thread::spawn(move || {
        done.send(LocalAgentJournal::open_with_catalog(&path, Some(&other)).map(|_| ()))
            .unwrap();
    });
    // Hold the old read past SQLite's five-second busy timeout.
    assert!(matches!(
        completed.recv_timeout(std::time::Duration::from_millis(5200)),
        Err(std::sync::mpsc::RecvTimeoutError::Timeout)
    ));
    tx.commit().unwrap();
    drop(connection);
    completed
        .recv_timeout(std::time::Duration::from_secs(5))
        .unwrap()
        .unwrap();
    writer.join().unwrap();
}

#[test]
fn permission_commits_update_existing_descendants_atomically_and_restore_without_tools() {
    let store = Store::new();
    let journal = LocalAgentJournal::open(&store.path()).unwrap();
    let broad = json!({"agent.permissions.workspaceMutation":"allow", "agent.permissions.shell":"allow",
        "agent.permissions.shellAccess":"full", "agent.permissions.external":"allow"});
    for (id, parent) in [
        ("root", None),
        ("child", Some("root")),
        ("grandchild", Some("child")),
    ] {
        let context = parent.map(|parent| {
            json!({"ownerSessionId":"session:root", "parentSessionId":format!("session:{parent}"),
            "parentRunId":"run:parent", "parentCallId":"call:spawn",
            "capabilities":{"messaging":true,"continuation":true,"delegation":true}})
        });
        journal
            .create_session_with_recipe(
                &format!("session:{id}"),
                id,
                &json!([]),
                None,
                context.as_ref(),
                Some(&json!({"permissions":broad})),
                None,
            )
            .unwrap();
    }
    let old_child = journal.effective_permissions("session:child").unwrap();
    assert_eq!(
        old_child.settings["agent.permissions.workspaceMutation"],
        "allow"
    );
    let patches = json!({"agent.permissions.workspaceMutation":"plan", "agent.permissions.shell":"ask",
        "agent.permissions.shellAccess":"workspace"});
    let event = json!({"type":"session.permissions.updated","sessionId":"session:root",
        "payload":{"commandId":"command:tighten", "patches":patches}});
    let commit = json!({"command":{"schemaVersion":COMMAND_VERSION,"type":"session.permissions.set",
        "sessionId":"session:root", "commandId":"command:tighten", "patches":patches},
        "events":[event], "reply":{"schemaVersion":REPLY_VERSION,"sessionId":"session:root",
            "commandId":"command:tighten","status":"accepted","revision":0}});
    let mut invalid = commit.clone();
    invalid["events"]
        .as_array_mut()
        .unwrap()
        .push(json!({"type":"run.finishing", "sessionId":"session:root",
        "runId":"run:missing", "payload":{"outcome":"cancelled"}}));
    assert!(journal.commit_command(&invalid).is_err());
    assert!(Arc::ptr_eq(
        &old_child,
        &journal.effective_permissions("session:child").unwrap()
    ));
    assert_eq!(journal.read_events("session:root", 0).unwrap().len(), 1);

    journal.commit_command(&commit).unwrap();
    for id in ["session:root", "session:child", "session:grandchild"] {
        let current = journal.effective_permissions(id).unwrap();
        assert_eq!(
            current.settings["agent.permissions.workspaceMutation"],
            "plan"
        );
        assert_eq!(
            current.settings["agent.permissions.shellAccess"],
            "workspace"
        );
    }
    assert!(!Arc::ptr_eq(
        &old_child,
        &journal.effective_permissions("session:child").unwrap()
    ));
    // A child update and a stale prepared run cannot restore the old ceiling.
    journal
        .append(
            &json!({"type":"session.permissions.updated","sessionId":"session:child",
        "payload":{"commandId":"command:child", "patches":broad}}),
        )
        .unwrap();
    let mut runtime = runtime_snapshot();
    runtime["permissions"] = crate::settings_api::permission_settings(&broad);
    journal.append(&json!({"type":"run.started","sessionId":"session:child","runId":"run:child",
        "payload":{"inputMessageId":"message:child","workspaceBindings":[],"runtimeSnapshot":runtime}})).unwrap();
    assert_eq!(
        journal
            .run_permission_settings("session:child", "run:child")
            .unwrap()["agent.permissions.workspaceMutation"],
        "plan"
    );
    assert_eq!(
        journal
            .permissions_for_run("session:grandchild", &broad)
            .unwrap()["agent.permissions.shell"],
        "ask"
    );

    drop(journal);
    let restored = LocalAgentJournal::open(&store.path()).unwrap();
    assert_eq!(
        restored
            .effective_permissions("session:grandchild")
            .unwrap()
            .settings["agent.permissions.workspaceMutation"],
        "plan"
    );
    assert_eq!(
        restored
            .effective_permissions("session:child")
            .unwrap()
            .settings["agent.permissions.shellAccess"],
        "workspace"
    );
}

#[test]
fn startup_restores_all_catalog_generations_only_for_unfinished_runs() {
    let store = Store::new();
    let journal = LocalAgentJournal::open(&store.path()).unwrap();
    for (session, terminal) in [
        ("unfinished", None),
        ("released", Some("run.runtime.released")),
        ("settled", Some("run.settled")),
        ("running", None),
    ] {
        journal
            .create_session(session, session, &json!([]), None, None)
            .unwrap();
        let db = journal.lock().unwrap();
        let mut kinds = vec!["run.started", "run.tools.prepared"];
        if session != "running" {
            kinds.push("run.finishing");
        }
        if let Some(kind) = terminal {
            kinds.push(kind);
        }
        for (sequence, kind) in (2_i64..).zip(kinds) {
            let payload = match kind {
                "run.started" => {
                    json!({"runtimeSnapshot":{"kernelCatalogSnapshotRef":"initial"}})
                }
                "run.tools.prepared" => json!({"toolView":{"kernelCatalogSnapshotRef":"next"}}),
                _ => json!({}),
            };
            db.execute(
                "INSERT INTO session_events (session_id,sequence,event_id,event_type,run_id,payload_json,occurred_at)
                 VALUES (?1,?2,?3,?4,'shared-run',?5,'now')",
                params![session, sequence, format!("{session}-{sequence}"), kind, payload.to_string()],
            ).unwrap();
        }
    }
    let mut restored = journal.unfinished_catalogs().unwrap();
    restored.sort();
    assert_eq!(
        restored,
        vec![
            (
                "running".into(),
                "shared-run".into(),
                "initial".into(),
                false
            ),
            ("running".into(), "shared-run".into(), "next".into(), false),
            (
                "unfinished".into(),
                "shared-run".into(),
                "initial".into(),
                true
            ),
            (
                "unfinished".into(),
                "shared-run".into(),
                "next".into(),
                true
            ),
        ]
    );
}

#[test]
fn journal_persists_events_and_command_receipts_without_duplicate_commits() {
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
    append_model_settings_and_rejected_call(&journal);
    let events = journal.read_events("session:loop", 0).unwrap();
    let command = journal
        .read_command("session:loop", "command:settings")
        .unwrap();
    assert_eq!(
        journal
            .commit_command(&settings_commit("command:settings"))
            .unwrap_err()
            .code,
        "session_command_already_recorded"
    );
    assert_eq!(journal.read_events("session:loop", 0).unwrap(), events);
    assert_eq!(
        events
            .iter()
            .map(|event| event["sequence"].as_u64().unwrap())
            .collect::<Vec<_>>(),
        (1..=events.len() as u64).collect::<Vec<_>>()
    );
    let ids = events
        .iter()
        .map(|event| event["eventId"].as_str().unwrap())
        .collect::<std::collections::HashSet<_>>();
    assert_eq!(ids.len(), events.len());
    let through = events[1]["sequence"].as_u64().unwrap();
    assert_eq!(
        journal.read_events("session:loop", through).unwrap(),
        events[2..]
    );
    drop(journal);
    let reopened = LocalAgentJournal::open(&store.path()).unwrap();
    assert_eq!(reopened.read_events("session:loop", 0).unwrap(), events);
    assert_eq!(
        reopened
            .read_command("session:loop", "command:settings")
            .unwrap(),
        command
    );
}

#[test]
fn failed_event_and_command_batches_do_not_partially_write_or_consume_sequence() {
    let journal = LocalAgentJournal::open(Path::new(":memory:")).unwrap();
    journal
        .create_session("session:loop", "Loop", &json!([]), None, None)
        .unwrap();
    let before = journal.read_events("session:loop", 0).unwrap();
    let missing_run = json!({"type":"run.finishing","sessionId":"session:loop","runId":"run:missing","payload":{"outcome":"cancelled"}});
    let commit = settings_commit("command:atomic");
    let mut invalid = commit.clone();
    invalid["events"]
        .as_array_mut()
        .unwrap()
        .push(missing_run.clone());
    assert_eq!(
        journal.commit_command(&invalid).unwrap_err().code,
        "session_event_run_missing"
    );
    assert_eq!(journal.read_events("session:loop", 0).unwrap(), before);
    assert!(journal
        .read_command("session:loop", "command:atomic")
        .unwrap()
        .is_none());
    assert!(journal
        .append_batch(&[commit["events"][0].clone(), missing_run])
        .is_err());
    assert_eq!(journal.read_events("session:loop", 0).unwrap(), before);
    let saved = journal.commit_command(&commit).unwrap();
    assert_eq!(
        saved["revision"],
        before.last().unwrap()["sequence"].as_u64().unwrap() + 1
    );
}

#[test]
fn store_rejects_unknown_calls_and_duplicate_terminal_records() {
    let journal = LocalAgentJournal::open(Path::new(":memory:")).unwrap();
    journal
        .create_session("session:loop", "Loop", &json!([]), None, None)
        .unwrap();
    journal.append(&json!({"type":"run.started","sessionId":"session:loop","runId":"run:loop",
        "payload":{"inputMessageId":"message:loop","workspaceBindings":[],"runtimeSnapshot":runtime_snapshot()}})).unwrap();
    let started = json!({"type":"tool.started","sessionId":"session:loop","runId":"run:loop","callId":"call:missing",
        "payload":{"attemptId":"attempt:missing","startedAt":"1"}});
    assert_eq!(
        journal.append(&started).unwrap_err().code,
        "session_event_call_missing"
    );
    let finishing = json!({"type":"run.finishing","sessionId":"session:loop","runId":"run:loop","payload":{"outcome":"cancelled"}});
    journal.append(&finishing).unwrap();
    let before = journal.read_events("session:loop", 0).unwrap();
    assert!(journal.append(&finishing).is_err());
    assert_eq!(journal.read_events("session:loop", 0).unwrap(), before);
}

#[test]
fn restored_file_grants_preserve_allowed_paths_revocation_and_journal_errors() {
    let store = Store::new();
    let journal = LocalAgentJournal::open(&store.path()).unwrap();
    let id = "session:loop";
    let run = "run:loop";
    let call = "call:files";
    journal
        .create_session(id, "Loop", &json!([]), None, None)
        .unwrap();
    append_model_settings_and_rejected_call(&journal);
    let environment = json!({"workspaceId":"workspace:test"});
    let paths = json!({"read":["/fixture/read"],"write":["/fixture/write"]});
    journal.append(&json!({"type":"tool.requested","sessionId":id,"runId":run,"callId":call,
        "payload":{"providerCallId":"provider:files","attemptId":"attempt:files","toolName":"fs.read","input":{}}})).unwrap();
    journal.append(&json!({"type":"approval.requested","sessionId":id,"runId":run,"callId":call,
        "payload":{"approvalId":call,"preview":{"summary":"Fixture paths","effects":["read","write"],"logicalTargets":["fixture"],
        "authorizationScopes":["sessionFiles"],"authorizationContext":{"fileEnvironment":environment,"fileAccess":paths}}}})).unwrap();
    journal.append(&json!({"type":"approval.resolved","sessionId":id,"runId":run,"callId":call,
        "payload":{"approvalId":call,"commandId":call,"authorityId":call,"decision":"allow","authorizationScope":"sessionFiles"}})).unwrap();
    assert_eq!(
        journal.file_authorizations(id, run, &environment).unwrap(),
        [paths.clone()]
    );
    drop(journal);
    let journal = LocalAgentJournal::open(&store.path()).unwrap();
    assert_eq!(
        journal.file_authorizations(id, run, &environment).unwrap(),
        [paths]
    );
    journal
        .append(
            &json!({"type":"approval.revoked","sessionId":id,"runId":run,
        "payload":{"authorityId":call,"commandId":"command:revoke"}}),
        )
        .unwrap();
    assert!(journal
        .file_authorizations(id, run, &environment)
        .unwrap()
        .is_empty());
    drop(journal);
    let journal = LocalAgentJournal::open(&store.path()).unwrap();
    assert!(journal
        .file_authorizations(id, run, &environment)
        .unwrap()
        .is_empty());
    drop(journal);
    let corrupt = Connection::open(store.path()).unwrap();
    corrupt.execute_batch("PRAGMA ignore_check_constraints=ON; UPDATE session_events SET payload_json='{' WHERE event_type='approval.resolved' AND call_id='call:files';").unwrap();
    drop(corrupt);
    let error = LocalAgentJournal::open(&store.path())
        .err()
        .expect("corrupt middle event must fail recovery");
    assert_eq!(error.code, "permission_model_restore_failed");
}

#[test]
fn cold_cleanup_excludes_only_unanswered_legacy_github_login_probes() {
    let store = Store::new();
    let journal = LocalAgentJournal::open(&store.path()).unwrap();
    journal
        .create_session("s", "Login", &json!([]), None, None)
        .unwrap();
    journal.append(&json!({"type":"run.started","sessionId":"s","runId":"r",
        "payload":{"inputMessageId":"message:start","workspaceBindings":[],"runtimeSnapshot":runtime_snapshot()}})).unwrap();
    let append = |call: &str, kind: &str, payload: Value| {
        journal
            .append(
                &json!({"sessionId":"s","runId":"r","callId":call,"type":kind,"payload":payload}),
            )
            .unwrap();
    };
    let github = "github.actions.logs";
    let start = json!({"attemptId":"attempt","startedAt":"100"});
    for call in [
        "waiting",
        "cancelled",
        "adjacent",
        "wrong",
        "ordinary",
        "nonbool",
        "answered",
        "restarted",
    ] {
        let tool = if call == "ordinary" { "bash" } else { github };
        append(
            call,
            "tool.requested",
            json!({"providerCallId":format!("provider:{call}"),
            "attemptId":"attempt","toolName":tool,"input":{}}),
        );
        append(call, "tool.started", start.clone());
        if call == "adjacent" {
            continue;
        }
        let operation = if call == "wrong" { "github.read" } else { tool };
        let flag = if call == "nonbool" {
            json!(1)
        } else {
            json!(true)
        };
        append(
            call,
            "approval.requested",
            json!({"approvalId":call, "preview":{
            "operation":{"toolName":operation,"arguments":{}}, "reviewPolicy":{"githubConnection":flag}}}),
        );
    }
    append(
        "cancelled",
        "tool.not-executed",
        json!({"attemptId":"attempt","reason":"cancelled"}),
    );
    append(
        "answered",
        "approval.resolved",
        json!({"approvalId":"answered","decision":"allow",
        "commandId":"command:allow","authorityId":"authority:write"}),
    );
    append("restarted", "tool.started", start);
    drop(journal);

    let journal = LocalAgentJournal::open(&store.path()).unwrap();
    let mut remaining: Vec<_> = journal
        .run_cleanup_facts("s", "r")
        .unwrap()
        .attempts
        .into_iter()
        .map(|(call, _, _)| call)
        .collect();
    remaining.sort();
    assert_eq!(
        remaining,
        [
            "adjacent",
            "answered",
            "nonbool",
            "ordinary",
            "restarted",
            "restarted",
            "wrong"
        ]
    );
}
