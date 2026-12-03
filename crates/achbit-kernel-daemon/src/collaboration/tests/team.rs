use super::*;

fn activate(st: &Store, s: &str) -> Value {
    st.cmd(
        json!({"action":"team.activate","projectId":"p","scopeSessionId":s}),
        false,
    )
    .unwrap()
}
fn planner(st: &Store, s: &str) {
    st.fact(
        s,
        1,
        "session.collaboration.updated",
        "",
        json!({"role":"planner"}),
    );
    st.fact(
        s,
        2,
        "run.started",
        "plan",
        json!({"runtimeSnapshot":{"collaborationRole":"planner"}}),
    );
}
fn project_context(st: &Store, s: &str) -> Value {
    st.run_command(
        json!({"action":"project.context","sessionId":s,"runId":"plan"}),
        true,
    )
}
#[test]
fn activating_two_chats_shares_configuration_and_keeps_mail_work_rules_and_templates_local() {
    let st = Store::new();
    assert!(st
        .cmd(
            json!({"action":"team.activate","projectId":"p","scopeSessionId":"a"}),
            false
        )
        .is_err());
    planner(&st, "a");
    let a = activate(&st, "a");
    let mut worker = st.save("old-worker-id", "native", a["id"].as_str(), None);
    worker["name"] = json!("worker");
    let worker=st.run_command(json!({"action":"member.save","projectId":"p","expectedRevision":1,"scopeSessionId":"a","entity":worker}),false);
    let reviewer = st.save("reviewer", "native", a["id"].as_str(), None);
    let mut root = a.clone();
    root["canBroadcast"] = json!(true);
    root["contacts"] = json!([worker["id"]]);
    st.run_command(json!({"action":"member.save","projectId":"p","expectedRevision":1,"scopeSessionId":"a","entity":root}),false);
    let apply = |s: &str, request: &str| {
        st.run_command(
            json!({"action":"template.apply","projectId":"p","scopeSessionId":s,
        "templateId":"native-executor","templateRevision":1,"requestId":request}),
            false,
        )
    };
    let templated = apply("a", "ta");
    st.run_command(json!({"action":"reviewRoute.save","projectId":"p","scopeSessionId":"a","expectedRevision":0,"entity":
        {"messageType":"plan.changed","reviewerId":reviewer["id"],"enabled":true}}),false);
    st.run_command(json!({"action":"rule.save","projectId":"p","scopeSessionId":"a","expectedRevision":0,"entity":{
        "id":"watch","name":"watch","targetId":worker["id"],"eventType":"message.sent","tag":"help","source":"event"}}),false);
    let send = |s: &str| {
        st.run_command(
            json!({"action":"message.send","projectId":"p","runId":"plan","sessionId":s,
        "subscribers":true,"tags":["help"],"requestId":"question","text":s}),
            true,
        )
    };
    send("a");
    let first_work = project_context(&st, "a")["tasks"][0]["id"].clone();
    planner(&st, "b");
    let b = activate(&st, "b");
    let context = project_context(&st, "b");
    let peers = context["members"].as_array().unwrap();
    assert_eq!(peers.len(), 4);
    assert!(context["tasks"].as_array().unwrap().is_empty());
    let target = peers.iter().find(|m| m["name"] == "worker").unwrap();
    assert_ne!(target["id"], worker["id"]);
    assert!(target.get("sessionId").is_none());
    assert_eq!(target["managerId"], b["id"]);
    assert_eq!(b["contacts"], json!([target["id"]]));
    assert_eq!(activate(&st, "b")["id"], b["id"]);
    let other_template = apply("b", "tb");
    assert_ne!(
        templated["members"][0]["id"],
        other_template["members"][0]["id"]
    );
    assert_eq!(
        apply("b", "tc")["members"][0]["id"],
        other_template["members"][0]["id"]
    );
    let sent = send("b");
    assert!(sent["deliveries"]
        .as_array()
        .unwrap()
        .iter()
        .all(|d| d["recipientId"] != "old-worker-id"));
    let conn = Connection::open(&st.c).unwrap();
    for (s, worker) in [
        ("a", "old-worker-id"),
        ("b", target["id"].as_str().unwrap()),
    ] {
        let text:String=conn.query_row("SELECT json_extract(e.payload,'$.text') FROM collab_deliveries d JOIN collab_events e USING(project,seq) WHERE d.recipient=?",[worker],|r|r.get(0)).unwrap();
        assert_eq!(text, s);
    }
    assert_eq!(
        project_context(&st, "b")["tasks"].as_array().unwrap().len(),
        1
    );
    assert_eq!(
        project_context(&st, "a")["tasks"].as_array().unwrap().len(),
        1
    );
    assert!(st.cmd(json!({"action":"task.create","projectId":"p","sessionId":"b","runId":"plan","memberId":target["id"],"requestId":"bad-dep","title":"bad","dependsOn":[first_work]}),true).is_err());
    let name_context=st.run_command(json!({"action":"task.create","projectId":"p","sessionId":"b","runId":"plan","member":"worker","requestId":"good","title":"current"}),true);
    assert_eq!(name_context["memberId"], target["id"]);
    assert!(st.cmd(json!({"action":"member.save","projectId":"p","scopeSessionId":"b","expectedRevision":1,"entity":worker}),false).is_err());
    assert!(st.cmd(json!({"action":"message.send","projectId":"p","sessionId":"b","runId":"plan","to":["old-worker-id"],"requestId":"bad","text":"leak"}),true).is_err());
    let routes: Vec<Value> = json_rows(
        &conn,
        "SELECT data FROM collab_review_routes WHERE project='p'",
        [],
    )
    .unwrap();
    assert_eq!(routes.len(), 2);
    assert_ne!(routes[0]["reviewerId"], routes[1]["reviewerId"]);
    let prior = team_bus::page(&conn, "p", "a", 0, None, 100).unwrap();
    let current = team_bus::page(&conn, "p", "b", 0, None, 100).unwrap();
    for (page, session) in [(&prior, "a"), (&current, "b")] {
        let list = page["events"].as_array().unwrap();
        assert_eq!(list[0]["sequence"], 1);
        assert_eq!(
            list.iter().filter(|e| e["type"] == "message.sent").count(),
            1
        );
        let sent = list.iter().find(|e| e["type"] == "message.sent").unwrap();
        assert_eq!(sent["payload"]["text"], session);
        assert_eq!(sent["messageType"], sent["payload"]["type"]);
        assert_eq!(sent["recipientIds"], sent["payload"]["to"]);
        assert_eq!(
            &sent["senderId"],
            if session == "a" { &a["id"] } else { &b["id"] }
        );
        assert!(sent["createdAt"].is_string());
        assert!(list
            .iter()
            .all(|e| !matches!(e["type"].as_str(), Some("run.started" | "member.updated"))));
    }
    let tail = team_bus::page(&conn, "p", "a", 0, Some(i64::MAX), 1).unwrap();
    assert_eq!(tail["hasEarlierEvents"], true);
    assert_eq!(tail["events"][0]["sequence"], prior["throughSequence"]);
}

#[test]
fn concurrent_activation_preserves_explicit_empty_team_and_per_session_source_receipts() {
    let st = Store::new();
    planner(&st, "a");
    let a = activate(&st, "a");
    let mut a = a;
    a["name"] = json!("Coordinator");
    st.run_command(json!({"action":"member.save","projectId":"p","expectedRevision":1,"entity":a,"scopeSessionId":"a"}),false);
    planner(&st, "b");
    std::thread::scope(|scope| {
        let x = scope.spawn(|| activate(&st, "b"));
        let y = scope.spawn(|| activate(&st, "b"));
        assert_eq!(x.join().unwrap()["id"], y.join().unwrap()["id"]);
    });
    let ctx = project_context(&st, "b");
    assert_eq!(ctx["members"].as_array().unwrap().len(), 1);
    assert_eq!(ctx["members"][0]["name"], "Coordinator");
    let inject = |s: &str| {
        st.run_command(json!({"action":"source.ingest","projectId":"p","scopeSessionId":s,"requestId":"shared-request","source":"issues","sourceId":"issue-7","text":s}),false)
    };
    for s in ["a", "b"] {
        let saved = inject(s);
        assert_eq!(saved, inject(s));
    }
    let mut db = Connection::open(&st.c).unwrap();
    db.execute_batch("PRAGMA foreign_keys=ON").unwrap();
    for s in ["a", "b"] {
        let v = team_bus::page(&db, "p", s, 0, None, 10).unwrap();
        assert_eq!(v["events"][0]["payload"]["text"], s);
        assert_eq!(v["events"][0]["sequence"], 1);
    }
    let old_head = seq(&db, "p").unwrap();
    let tx = db.transaction().unwrap();
    tx.execute("DELETE FROM session_catalog WHERE session_id='a'", [])
        .unwrap();
    tx.commit().unwrap();
    let count: i64 = db
        .query_row(
            "SELECT count(*) FROM collab_session_bus WHERE session='a'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(count, 0);
    let b = team_bus::page(&db, "p", "b", 0, None, 10).unwrap();
    assert_eq!(b["events"][0]["payload"]["text"], "b");
    assert!(seq(&db, "p").unwrap() >= old_head);
    assert_eq!(db.query_row("SELECT count(*) FROM collab_events WHERE type='source.received' AND json_extract(payload,'$.text')='a'",[],|r|r.get::<_,i64>(0)).unwrap(),0);
}

#[test]
fn deleting_owned_team_removes_its_native_child_and_preserves_manual_bindings_and_other_chats() {
    let st = Store::new();
    planner(&st, "a");
    let a = activate(&st, "a");
    let db = Connection::open(&st.c).unwrap();
    let journal = Connection::open(&st.s).unwrap();
    let register_session = |s: &str| {
        db.execute(
            "INSERT INTO session_catalog VALUES(?, 'Worker', 'p','[]',NULL,'1','1')",
            [s],
        )
        .unwrap();
        journal
            .execute("INSERT INTO sessions VALUES(?, 'Worker',NULL,'1')", [s])
            .unwrap();
    };
    register_session("manual");
    st.save("manual-worker", "native", a["id"].as_str(), Some("manual"));
    st.save("disposable-worker", "native", a["id"].as_str(), None);
    let dispatch = |s: &str, worker: &str| {
        st.run_command(
            json!({"action":"task.create","projectId":"p","scopeSessionId":s,
        "memberId":worker,"requestId":"dispatch","title":format!("private task for {s}")}),
            false,
        )
    };
    let a_task = dispatch("a", "disposable-worker");
    let a_id = id(&a_task, "id").unwrap();
    assert_eq!(a_task["ownerSessionId"], "a");
    let check = || session_delete::check_session_delete(&db, &["a".to_owned()], &st.s);
    assert!(check().unwrap_err().contains("queued"));
    let job = st.run_command(json!({"action":"native.next","capacity":1}), true)["job"].clone();
    let child = id(&job, "proposedSessionId").unwrap();
    register_session(child);
    st.run_command(json!({"action":"native.bind","projectId":"p","taskId":a_id,"attemptId":job["attemptId"],"sessionId":child,"runId":job["runId"]}),true);
    st.fact(
        child,
        1,
        "run.started",
        id(&job, "runId").unwrap(),
        json!({"inputMessageId":"task-input","runtimeSnapshot":{"projectAssignment":true}}),
    );
    transaction(&st.c, &st.s, |db| {
        let t = work::task(db, "p", a_id)?;
        work::set_status(
            db,
            "p",
            &t,
            work::current_attempt(&t)?.clone(),
            "cancelled",
            &json!({}),
        )
    })
    .unwrap();
    planner(&st, "b");
    activate(&st, "b");
    let b_ctx = project_context(&st, "b");
    let b_worker = b_ctx["members"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["name"] == "disposable-worker")
        .unwrap();
    let b_task = dispatch("b", id(b_worker, "id").unwrap());
    let b_id = id(&b_task, "id").unwrap();
    let attempt_id = id(&job, "attemptId").unwrap();
    db.execute(
        "INSERT INTO collab_execution_activity VALUES('p',?,1,?, '2026-12-03')",
        params![attempt_id, json!({"text":"a-private-activity"}).to_string()],
    )
    .unwrap();
    // Legacy revocation and template receipts kept their owner solely in the payload.
    db.execute("INSERT INTO collab_pairings(id,project,member,task,attempt,code_hash,code_expires) VALUES('pair-a','p','disposable-worker',?,?,'fixture-hash',1)",params![a_id,attempt_id]).unwrap();
    db.execute("INSERT INTO collab_events SELECT 'p',max(seq)+1,'pairing.revoked',NULL,NULL,NULL,?, '1' FROM collab_events WHERE project='p'",[json!({"pairingId":"pair-a"}).to_string()]).unwrap();
    db.execute(
        "INSERT INTO collab_receipts VALUES('p','@user','old-template',?,?)",
        params![
            json!({"action":"template.apply"}).to_string(),
            json!({"members":[{"id":"disposable-worker"}]}).to_string()
        ],
    )
    .unwrap();
    let before = team_bus::page(&db, "p", "b", 0, None, 100).unwrap();
    let bus = team_bus::page(&db, "p", "a", 0, None, 100).unwrap();
    let running = bus["events"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["type"] == "attempt.running")
        .unwrap();
    assert_eq!(running["fromStatus"], "queued");
    assert_eq!(running["toStatus"], "running");
    assert_eq!(running["memberId"], "disposable-worker");
    assert!(running["createdAt"].is_string());

    // A surviving task referencing private work blocks the entire cleanup.
    db.execute(
        "UPDATE collab_tasks SET data=json_set(data,'$.dependsOn',json_array(?)) WHERE id=?",
        params![a_id, b_id],
    )
    .unwrap();
    let b_worker_id = id(b_worker, "id").unwrap();
    db.execute("UPDATE collab_members SET data=json_set(data,'$.contacts',json_array('disposable-worker')) WHERE id=?", [b_worker_id]).unwrap();
    let blocked = check().unwrap_err();
    assert!(
        blocked.contains(b_id) && blocked.contains(b_worker_id),
        "{blocked}"
    );
    db.execute(
        "UPDATE collab_members SET data=json_set(data,'$.contacts',json_array()) WHERE id=?",
        [b_worker_id],
    )
    .unwrap();
    db.execute(
        "UPDATE collab_tasks SET data=json_remove(data,'$.dependsOn') WHERE id=?",
        [b_id],
    )
    .unwrap();
    // Human inputs on an automatically provisioned child also require separate handling.
    st.fact(
        child,
        2,
        "input.queued",
        "",
        json!({"commandId":"user-command"}),
    );
    assert!(check().unwrap_err().contains(child));
    journal
        .execute(
            "DELETE FROM session_events WHERE session_id=? AND sequence=2",
            [child],
        )
        .unwrap();
    assert_eq!(check().unwrap(), vec![child.to_owned()]);

    let mut catalog = crate::conversation_catalog::ConversationCatalog::load(&st.c).unwrap();
    catalog
        .finish_session_deletion(&st.c, &["a".to_owned(), child.to_owned()], None)
        .unwrap();
    let count = |sql: &str| db.query_row(sql, [], |r| r.get::<_, i64>(0)).unwrap();
    assert_eq!(count("SELECT count(*) FROM collab_members WHERE json_extract(data,'$.ownerSessionId')='a' OR id IN ('manual-worker','disposable-worker')"),0);
    assert_eq!(
        count("SELECT count(*) FROM collab_tasks WHERE json_extract(data,'$.ownerSessionId')='a'"),
        0
    );
    assert_eq!(
        count(
            "SELECT count(*) FROM collab_receipts WHERE json_extract(body,'$.scopeSessionId')='a'"
        ),
        0
    );
    assert_eq!(
        count("SELECT count(*) FROM collab_session_bus WHERE session='a'"),
        0
    );
    assert_eq!(count("SELECT count(*) FROM collab_execution_activity"), 0);
    assert_eq!(
        count("SELECT count(*) FROM collab_events WHERE instr(payload,'pair-a')>0"),
        0
    );
    assert_eq!(
        count("SELECT count(*) FROM collab_receipts WHERE request='old-template'"),
        0
    );
    assert_eq!(
        count("SELECT count(*) FROM collab_events WHERE instr(payload,'private task for a')>0"),
        0
    );
    assert_eq!(
        count("SELECT count(*) FROM collab_team_defaults WHERE project='p'"),
        1
    );
    assert_eq!(
        count("SELECT count(*) FROM session_catalog WHERE session_id IN ('b','manual')"),
        2
    );
    assert_eq!(
        count("SELECT count(*) FROM collab_tasks WHERE json_extract(data,'$.ownerSessionId')='b'"),
        1
    );
    assert_eq!(team_bus::page(&db, "p", "b", 0, None, 100).unwrap(), before);
    assert_eq!(
        db.query_row(
            "SELECT count(*) FROM collab_attempts WHERE id=?",
            [id(&job, "attemptId").unwrap()],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        0
    );
    assert!(db
        .query_row(
            "SELECT NOT EXISTS(SELECT 1 FROM pragma_foreign_key_check)",
            [],
            |r| r.get::<_, bool>(0)
        )
        .unwrap());
}

#[test]
fn inheriting_a_temporarily_disabled_reviewer_preserves_the_gate_and_the_rest_of_the_team() {
    let st = Store::new();
    planner(&st, "a");
    let owner = activate(&st, "a");
    let mut reviewer = st.save("reviewer", "native", owner["id"].as_str(), None);
    st.save("recipient", "native", owner["id"].as_str(), None);
    st.run_command(json!({"action":"reviewRoute.save","projectId":"p","scopeSessionId":"a","expectedRevision":0,
        "entity":{"messageType":"plan.changed","reviewerId":"reviewer","enabled":true}}),false);
    reviewer["enabled"] = json!(false);
    st.run_command(json!({"action":"member.save","projectId":"p","scopeSessionId":"a","expectedRevision":1,"entity":reviewer}),false);
    planner(&st, "b");
    let root = activate(&st, "b");
    let db = Connection::open(&st.c).unwrap();
    let b_members =
        crate::collaboration::team::members_for_root(&db, "p", id(&root, "id").unwrap()).unwrap();
    let recipient = b_members.iter().find(|m| m["name"] == "recipient").unwrap();
    let response=st.run_command(json!({"action":"message.send","requestId":"gated","projectId":"p","sessionId":"b","runId":"plan",
        "to":[recipient["id"]],"type":"plan.changed","text":"review before publishing"}),true);
    assert_eq!(response["status"], "invalidated");
    assert_eq!(response["deliveries"], json!([]));
    let all_routes = gate::routes(&db, "p").unwrap();
    assert_eq!(all_routes.len(), 2);
    assert!(all_routes.iter().all(|r| r["enabled"] == true));
}

#[test]
fn enabling_collaboration_during_a_normal_turn_prepares_only_future_turns() {
    let st = Store::new();
    st.fact(
        "a",
        1,
        "run.started",
        "normal",
        json!({"runtimeSnapshot":{"collaborationRole":"general"}}),
    );
    st.fact(
        "a",
        2,
        "session.collaboration.updated",
        "",
        json!({"role":"planner"}),
    );
    assert_eq!(activate(&st, "a")["ownerSessionId"], "a");
    assert!(st
        .cmd(
            json!({"action":"coordinator.bind","projectId":"p","sessionId":"a","runId":"normal"}),
            true
        )
        .is_err());
    st.fact(
        "a",
        3,
        "session.collaboration.updated",
        "",
        json!({"role":"general"}),
    );
    assert!(st
        .cmd(
            json!({"action":"team.activate","projectId":"p","scopeSessionId":"a"}),
            false
        )
        .is_err());
}
