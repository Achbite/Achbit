use super::*;
use crate::collaboration::activity::{read, record_external, record_frame};

#[test]
fn legacy_activity_and_new_execution_history_replay_together_without_migration() {
    let st = Store::new();
    st.run_command(
        json!({"action":"registry.save","expectedRevision":0,
        "entity":{"id":"pi","kind":"pi","name":"Pi","enabled":true,"executable":"pi"}}),
        false,
    );
    st.save("worker", "pi", None, None);
    let t=st.run_command(json!({"action":"task.create","projectId":"p","requestId":"start","memberId":"worker","title":"fixture"}),false);
    let job = claimed_external(&st.c, &st.s).unwrap().unwrap();
    let query = json!({"action":"attempt.read","projectId":"p","taskId":t["id"],"attemptId":job.attempt_id});
    let last_old = transaction(&st.c, &st.s, |db| {
        let seq = append(
            db,
            "p",
            "attempt.activity",
            Some("worker"),
            Some(&job.task_id),
            Some(&job.attempt_id),
            &json!({"kind":"message","state":"completed"}),
        )?;
        db.execute(
            "INSERT INTO collab_attempt_activity VALUES(?,?,?,?)",
            params![
                "p",
                job.attempt_id,
                seq,
                json!({"kind":"message","state":"completed","text":"legacy update"}).to_string()
            ],
        )?;
        append(
            db,
            "p",
            "evidence.started",
            Some("worker"),
            Some(&job.task_id),
            Some(&job.attempt_id),
            &json!({"approvalId":"legacy","status":"executing"}),
        )
    })
    .unwrap();
    let old = st.run_command(query.clone(), false);
    record_external(
        &st.c,
        &st.s,
        &job,
        vec![json!({"kind":"message","state":"completed","text":"new output"})],
    )
    .unwrap();
    let new = st.run_command(query, false);
    assert_eq!(new["activity"][0]["text"], "legacy update");
    assert_eq!(new["activity"][1]["label"], "evidence.read");
    assert_eq!(new["activity"][2]["sequence"], last_old + 1);
    assert_eq!(new["activity"][2]["text"], "new output");
    assert_ne!(new["activityCursor"], old["activityCursor"]);
    transaction(&st.c, &st.s, |db| {
        assert_eq!(seq(db, "p")?, last_old);
        assert_eq!(
            db.query_row("SELECT count(*) FROM collab_attempt_activity", [], |row| {
                row.get::<_, i64>(0)
            })?,
            1
        );
        assert_eq!(
            db.query_row(
                "SELECT count(*) FROM collab_execution_activity",
                [],
                |row| row.get::<_, i64>(0)
            )?,
            1
        );
        db.execute(
            "DELETE FROM collab_attempts WHERE project='p' AND id=?",
            [&job.attempt_id],
        )?;
        assert_eq!(
            db.query_row(
                "SELECT count(*) FROM collab_execution_activity",
                [],
                |row| row.get::<_, i64>(0)
            )?,
            0
        );
        Ok(())
    })
    .unwrap();
}

#[test]
fn member_history_is_scoped_to_the_initiating_chat_across_reopens_and_shared_legacy_members() {
    let st = Store::new();
    for s in ["a", "b"] {
        st.fact(
            s,
            1,
            "message.committed",
            "",
            json!({"role":"user","messageId":"human","content":"Analyze the report"}),
        );
        st.fact(
            s,
            2,
            "run.started",
            "main",
            json!({"inputMessageId":"human","runtimeSnapshot":{"collaborationRole":"planner"}}),
        );
        st.cmd(
            json!({"action":"coordinator.bind","projectId":"p","sessionId":s,"runId":"main"}),
            true,
        )
        .unwrap();
    }
    st.save("worker", "native", Some("coordinator-a"), None);
    st.save("other-worker", "native", Some("coordinator-b"), None);
    let manual = |key: &str, member: &str, session: Option<&str>| {
        let mut cmd = json!({"action":"task.create","projectId":"p","requestId":key,"memberId":member,"title":key});
        if let Some(s) = session {
            cmd["scopeSessionId"] = json!(s);
        }
        st.cmd(cmd, false)
    };
    let a = manual("direct A", "worker", Some("a")).unwrap();
    let b = manual("direct B", "other-worker", Some("b")).unwrap();
    let global = manual("no origin", "worker", None).unwrap();
    let global_owned = manual("global A", "worker", None).unwrap();
    assert_eq!(global_owned["ownerSessionId"], "a");
    assert_eq!(
        global_owned["userRequest"],
        json!({"taskId":global_owned["id"]})
    );
    assert!(manual("cross team", "worker", Some("b")).is_err());
    assert!(manual("wrong project", "worker", Some("c")).is_err());
    let mut dependency = json!({"action":"task.create","projectId":"p","scopeSessionId":"a","requestId":"dependency",
        "memberId":"worker","title":"follow up","dependsOn":[b["id"]]});
    assert!(st.cmd(dependency.clone(), false).is_err());
    dependency["dependsOn"] = json!([a["id"]]);
    assert!(st.cmd(dependency, false).is_ok());
    let dispatched = st
        .cmd(
            json!({"action":"task.create","projectId":"p","sessionId":"a","runId":"main",
        "scopeSessionId":"b","member":"worker","requestId":"agent","title":"delegated"}),
            true,
        )
        .unwrap();
    assert_eq!(dispatched["userRequest"]["sessionId"], "a");
    assert_eq!(dispatched["userRequest"]["messageId"], "human");
    assert_eq!(a["userRequest"], json!({"taskId":a["id"],"sessionId":"a"}));
    transaction(&st.c, &st.s, |db| {
        assert_eq!(
            review::request_text(db, "p", &a["userRequest"])?.as_deref(),
            Some("direct A")
        );
        Ok(())
    })
    .unwrap();

    // Retained task from the earlier project-wide member model. Workers could be reused.
    let legacy = manual("legacy B", "worker", None).unwrap();
    transaction(&st.c, &st.s, |db| {
        db.execute("UPDATE collab_tasks SET data=json_remove(data,'$.ownerSessionId') WHERE project='p' AND id IN (?,?)",
             params![id(&legacy,"id")?,id(&global,"id")?])?;
        review::link_request(
            db,
            "p",
            legacy.clone(),
            Some(json!({"sessionId":"b","messageId":"human","runId":"main"})),
        )
    })
    .unwrap();
    let history = |session: &str, member: &str| {
        st.cmd(
            json!({"action":"member.history","projectId":"p",
        "scopeSessionId":session,"memberId":member}),
            false,
        )
    };
    let a_history = history("a", "worker").unwrap();
    assert_eq!(a_history["member"]["name"], "worker");
    assert!(a_history["throughSequence"].as_u64().unwrap() > 0);
    let titles = a_history["tasks"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["title"].as_str().unwrap())
        .collect::<Vec<_>>();
    assert_eq!(titles, ["direct A", "global A", "follow up", "delegated"]);
    let b_history = history("b", "worker").unwrap();
    assert_eq!(b_history["tasks"].as_array().unwrap().len(), 1);
    assert_eq!(b_history["tasks"][0]["id"], legacy["id"]);
    assert_eq!(b_history["member"]["historical"], true);
    assert!(b_history["member"].get("managerId").is_none());
    assert!(history("a", "other-worker").is_err());
    assert!(history("c", "worker").is_err());
    assert!(st.cmd(json!({"action":"member.history","projectId":"p","sessionId":"a","runId":"main","scopeSessionId":"a","memberId":"worker"}),true).is_err());
    let detail = |t: &Value, session: &str, member: &str| {
        st.cmd(json!({"action":"attempt.read","projectId":"p",
        "scopeSessionId":session,"memberId":member,"taskId":t["id"],"attemptId":t["attempts"][0]["id"]}),false)
    };
    assert_eq!(
        detail(&legacy, "b", "worker").unwrap()["task"]["id"],
        legacy["id"]
    );
    assert!(detail(&a, "b", "worker").is_err());
    assert!(detail(&b, "b", "worker").is_err());
    assert!(detail(&global, "a", "worker").is_err());
    assert!(st.cmd(json!({"action":"attempt.read","projectId":"p","taskId":global["id"],"attemptId":global["attempts"][0]["id"]}),false).is_ok());

    // A triage assignment belongs to its source. A coalesced review can expose
    // multiple deliveries, so mixed or untraceable contributors keep it project-only.
    transaction(&st.c,&st.s,|db|{
        let triage = work::create(db,"p","worker","triage",None,&[])?;
        db.execute("UPDATE collab_tasks SET data=json_set(data,'$.supervises.taskId',?) WHERE project='p' AND id=?",
            params![id(&a,"id")?,id(&triage,"id")?])?;
        let wake = work::create(db,"p","worker","coalesced",None,&[])?;
        let wake_id=id(&wake,"id")?;
        db.execute("UPDATE collab_tasks SET data=json_remove(data,'$.ownerSessionId') WHERE project='p' AND id IN (?,?)",
            params![id(&triage,"id")?,wake_id])?;
        let attach = |t:&Value| db.execute("UPDATE collab_attempts SET data=json_set(data,'$.review.wakeTaskId',?) WHERE project='p' AND task=?",
            params![wake_id,t["id"].as_str().unwrap()]);
        attach(&a)?;
        let owned=work::scoped_task_ids(db,"p","a")?;
        assert!(owned.contains(id(&triage,"id")?));
        assert!(owned.contains(wake_id));
        attach(&global)?;
        assert!(!work::scoped_task_ids(db,"p","a")?.contains(wake_id));
        attach(&b)?;
        assert!(!work::scoped_task_ids(db,"p","b")?.contains(wake_id));
        Ok(())
    }).unwrap();
}

#[test]
fn native_activity_uses_only_the_bound_run_and_public_summary() {
    let st = Store::new();
    st.save("worker", "native", None, Some("b"));
    st.fact(
        "b",
        1,
        "tool.requested",
        "r",
        json!({"toolName":"read","input":{"text":"private"}}),
    );
    st.fact(
        "b",
        2,
        "narrative.committed",
        "elsewhere",
        json!({"content":"private"}),
    );
    st.fact("b",3,"provider.turn.settled","r",json!({"purpose":"agent","reasoningContent":"private","orderedOutputBlocks":[
        {"kind":"reasoning","item":{"summary":[{"type":"summary_text","text":"public summary"}],"encrypted_content":"private"}}]}));
    st.fact(
        "b",
        4,
        "tool.completed",
        "r",
        json!({"record":{"toolName":"read","outcome":"completed","output":"private"}}),
    );
    let a = json!({"id":"attempt","registration":{"kind":"native"},"sessionId":"b","runId":"r"});
    let (rows, more) = transaction(&st.c, &st.s, |db| read(db, "p", &a, i64::MAX)).unwrap();
    assert!(more.is_none());
    assert_eq!(rows.len(), 3);
    assert_eq!(rows[0]["label"], "read");
    assert_eq!(rows[1]["text"], "public summary");
    assert_eq!(rows[2]["state"], "completed");
    assert!(!json!(rows).to_string().contains("private"));
    assert!(
        transaction(&st.c, &st.s, |db| read(db, "other", &a, i64::MAX))
            .unwrap()
            .0
            .is_empty()
    );
}

#[test]
fn native_activity_wakes_only_the_bound_attempt_and_reopens_after_catchup() {
    let st = Store::new();
    st.save("alice", "native", None, Some("a"));
    st.save("bob", "native", Some("alice"), Some("b"));
    st.cmd(json!({"action":"task.create","projectId":"p","requestId":"activity","sessionId":"a","memberId":"bob","title":"inspect"}),true).unwrap();
    let job = st.cmd(json!({"action":"native.next"}), true).unwrap()["job"].clone();
    let run = job["runId"].as_str().unwrap();
    st.cmd(json!({"action":"native.bind","projectId":"p","taskId":job["taskId"],"attemptId":job["attemptId"],"sessionId":"b","runId":run}),true).unwrap();
    let event =
        |session: &str, run: &str| json!({"type":"tool.started","sessionId":session,"runId":run});
    assert!(journal_wake::observes(&st.s, &[event("b", run)]));
    assert!(!journal_wake::observes(
        &st.s,
        &[event("a", run), event("b", "other")]
    ));
    st.fact(
        "b",
        1,
        "narrative.committed",
        run,
        json!({"content":"public update","narrativeId":"step"}),
    );
    st.fact(
        "b",
        2,
        "narrative.committed",
        "other",
        json!({"content":"unrelated"}),
    );
    let read = || {
        st.cmd(json!({"action":"attempt.read","projectId":"p","taskId":job["taskId"],"attemptId":job["attemptId"]}),false).unwrap()
    };
    assert_eq!(read()["activity"][0]["text"], "public update");
    st.cmd(json!({"action":"project.snapshot","projectId":"p"}), false)
        .unwrap();
    let db = Connection::open(&st.c).unwrap();
    let count:i64=db.query_row("SELECT count(*) FROM collab_events WHERE project='p' AND task=? AND attempt=? AND type='attempt.activity'",
        params![job["taskId"].as_str().unwrap(),job["attemptId"].as_str().unwrap()],|r|r.get(0)).unwrap();
    assert_eq!(count, 0);
    let previous = read()["activityCursor"].clone();
    st.fact(
        "b",
        3,
        "tool.started",
        "unrelated",
        json!({"toolName":"irrelevant"}),
    );
    assert_eq!(read()["activityCursor"], previous);
    assert_eq!(read()["activity"].as_array().unwrap().len(), 1);
    st.fact("b", 4, "tool.started", run, json!({"toolName":"read"}));
    let latest = read();
    assert_ne!(latest["activityCursor"], previous);
    assert_eq!(latest["activity"][1]["label"], "read");
}

#[test]
fn tool_parts_page_unicode_only_for_the_owning_member_call_and_cascade_with_attempt() {
    let st = Store::new();
    st.fact(
        "a",
        1,
        "run.started",
        "main",
        json!({"runtimeSnapshot":{"collaborationRole":"planner"}}),
    );
    st.run_command(
        json!({"action":"coordinator.bind","projectId":"p","sessionId":"a","runId":"main"}),
        true,
    );
    st.run_command(json!({"action":"registry.save","expectedRevision":0,"entity":{"id":"pi","kind":"pi","name":"Pi","enabled":true,"executable":"pi"}}),false);
    st.save("worker", "pi", Some("coordinator-a"), None);
    let t=st.run_command(json!({"action":"task.create","projectId":"p","scopeSessionId":"a","requestId":"body","memberId":"worker","title":"fixture"}),false);
    let job = claimed_external(&st.c, &st.s).unwrap().unwrap();
    let q = json!({"action":"attempt.tool.read","projectId":"p","scopeSessionId":"a","memberId":"worker","taskId":t["id"],"attemptId":job.attempt_id,"itemId":"call","part":"output"});
    let mk = |part, text: String, append| tool_parts::ToolPart {
        item: "call".into(),
        part,
        text,
        append,
    };
    let facts = vec![
        json!({"kind":"tool","state":"running","itemId":"call","label":"bash"}),
        json!({"kind":"tool","state":"completed","itemId":"legacy","label":"read"}),
    ];
    let prefix = "中".repeat(8191);
    record_frame(
        &st.c,
        &st.s,
        &job,
        facts,
        vec![
            mk("output", prefix.clone(), false),
            mk("output", "🦀尾".into(), true),
            mk("input", "".into(), false),
        ],
    )
    .unwrap();
    let first = st.run_command(q.clone(), false);
    assert_eq!(first["text"], format!("{prefix}🦀"));
    assert_eq!(first["nextOffset"], 8192);
    let read = |fields: Value| {
        let mut v = q.clone();
        for (k, val) in fields.as_object().unwrap() {
            v[k] = val.clone()
        }
        st.cmd(v, false)
    };
    let end = read(json!({"offset":8192})).unwrap();
    assert_eq!(end["text"], "尾");
    assert!(end["nextOffset"].is_null());
    let empty = read(json!({"part":"input"})).unwrap();
    assert_eq!(empty["available"], true);
    assert_eq!(empty["text"], "");
    assert_eq!(
        read(json!({"itemId":"legacy"})).unwrap()["available"],
        false
    );
    for wrong in [
        json!({"scopeSessionId":"b"}),
        json!({"memberId":"coordinator-a"}),
        json!({"attemptId":"bad"}),
        json!({"taskId":"bad"}),
        json!({"itemId":"bad"}),
        json!({"part":"providerReplay"}),
        json!({"offset":-1}),
        json!({"offset":8194}),
    ] {
        assert!(read(wrong.clone()).is_err(), "{wrong}")
    }
    let mut unscoped = q.clone();
    unscoped.as_object_mut().unwrap().remove("scopeSessionId");
    assert!(st.cmd(unscoped, false).is_err());
    assert!(st.cmd(q.clone(), true).is_err());
    let detail=st.run_command(json!({"action":"attempt.read","projectId":"p","taskId":t["id"],"attemptId":job.attempt_id}),false);
    assert!(!detail.to_string().contains("🦀"));
    assert!(!st
        .run_command(
            json!({"action":"events.read","projectId":"p","scopeSessionId":"a"}),
            false
        )
        .to_string()
        .contains("🦀"));
    let scoped = json!({"action":"attempt.read","projectId":"p","scopeSessionId":"a","memberId":"worker",
        "taskId":t["id"],"attemptId":job.attempt_id});
    let old_cursor = st.run_command(scoped.clone(), false)["activityCursor"].clone();
    let command = format!("echo {}\nprivate continuation", "界".repeat(200));
    let input = json!({"command":command,"cwd":"/private/member-dir"}).to_string();
    record_frame(&st.c, &st.s, &job, vec![], vec![mk("input", input, false)]).unwrap();
    let updated = st.run_command(scoped, false);
    let preview = updated["activity"][0]["commandPreview"].as_str().unwrap();
    assert_eq!(preview, format!("echo {}…", "界".repeat(175)));
    assert_ne!(updated["activityCursor"], old_cursor);
    assert!(updated["activity"][1].get("commandPreview").is_none());
    assert!(!updated.to_string().contains("/private/member-dir"));
    for query in [
        json!({"action":"attempt.read","projectId":"p","taskId":t["id"],"attemptId":job.attempt_id}),
        json!({"action":"events.read","projectId":"p","scopeSessionId":"a"}),
    ] {
        assert!(!st.run_command(query, false).to_string().contains("echo 界"));
    }
    // A completion supersedes the streamed text, never repeats it.
    record_frame(
        &st.c,
        &st.s,
        &job,
        vec![],
        vec![mk("output", "verified".into(), false)],
    )
    .unwrap();
    assert_eq!(st.run_command(q.clone(), false)["text"], "verified");
    transaction(&st.c, &st.s, |db| {
        db.execute(
            "DELETE FROM collab_tasks WHERE project='p' AND id=?",
            [id(&t, "id")?],
        )?;
        let remaining: i64 = db.query_row(
            "SELECT count(*) FROM collab_execution_tool_parts",
            [],
            |r| r.get(0),
        )?;
        assert_eq!(remaining, 0);
        Ok(())
    })
    .unwrap();
    assert!(st.cmd(q, false).is_err());
}

#[test]
fn native_tool_detail_respects_session_run_call_and_conversation_revisions() {
    let st = Store::new();
    st.fact(
        "a",
        1,
        "run.started",
        "main",
        json!({"runtimeSnapshot":{"collaborationRole":"planner"}}),
    );
    st.run_command(
        json!({"action":"coordinator.bind","projectId":"p","sessionId":"a","runId":"main"}),
        true,
    );
    st.save("worker", "native", Some("coordinator-a"), Some("b"));
    let t=st.run_command(json!({"action":"task.create","projectId":"p","scopeSessionId":"a","requestId":"native-body","memberId":"worker","title":"fixture"}),false);
    let aid = t["attempts"][0]["id"].as_str().unwrap();
    transaction(&st.c,&st.s,|db|{db.execute("UPDATE collab_attempts SET data=json_set(data,'$.sessionId','b','$.runId','member-run') WHERE project='p' AND id=?",[aid])?;Ok(())}).unwrap();
    st.fact(
        "b",
        1,
        "tool.requested",
        "member-run",
        json!({"toolName":"bash","input":{"command":"echo public.txt Authorization=hidden-key\necho private-second-line","authorization":"hidden-key"}}),
    );
    st.fact("b",2,"tool.completed","member-run",json!({"record":{"outcome":"completed","toolName":"bash","output":{"stdout":"native public output","reasoningContent":"hidden-thought"}}}));
    st.fact(
        "b",
        3,
        "tool.completed",
        "another-run",
        json!({"record":{"output":"hidden-wrong-run"}}),
    );
    Connection::open(&st.s)
        .unwrap()
        .execute(
            "UPDATE session_events SET call_id='call' WHERE session_id='b'",
            [],
        )
        .unwrap();
    let read = |part| {
        st.cmd(json!({"action":"attempt.tool.read","projectId":"p","scopeSessionId":"a","memberId":"worker","taskId":t["id"],"attemptId":aid,"itemId":"call","part":part}),false)
    };
    let history = || {
        st.run_command(json!({"action":"attempt.read","projectId":"p","scopeSessionId":"a","memberId":"worker","taskId":t["id"],"attemptId":aid}),false)
    };
    let detail = history();
    assert_eq!(
        detail["activity"][0]["commandPreview"],
        "echo public.txt Authorization=[redacted]…"
    );
    assert!(!detail.to_string().contains("private-second-line"));
    assert!(!detail.to_string().contains("hidden-"));
    let input = read("input").unwrap();
    assert!(input["text"].as_str().unwrap().contains("public.txt"));
    assert!(!input.to_string().contains("hidden-"));
    let output = read("output").unwrap();
    assert!(output["text"]
        .as_str()
        .unwrap()
        .contains("native public output"));
    assert!(!output.to_string().contains("hidden-"));
    st.fact(
        "b",
        4,
        "conversation.revised",
        "",
        json!({"fromSequence":1,"throughSequence":2}),
    );
    assert!(read("output").is_err());
    assert!(history()["activity"][0].get("commandPreview").is_none());
}
