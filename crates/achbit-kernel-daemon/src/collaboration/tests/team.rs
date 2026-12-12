use super::*;

#[test]
fn session_identities_preserve_long_scope_and_run_in_collaboration_context() {
    let st = Store::new();
    let session = "团队会话".repeat(5600);
    let run = format!("run:{session}");
    Connection::open(&st.c)
        .unwrap()
        .execute(
            "UPDATE session_catalog SET session_id=?1 WHERE session_id='a'",
            [&session],
        )
        .unwrap();
    Connection::open(&st.s)
        .unwrap()
        .execute(
            "UPDATE sessions SET session_id=?1 WHERE session_id='a'",
            [&session],
        )
        .unwrap();
    planner(&st, &session);
    let coordinator = activate(&st, &session);
    let root = format!("coordinator-{session}");
    assert_eq!(coordinator["id"], root);
    assert_eq!(activate(&st, &session)["id"], root);
    st.save("reviewer", "native", Some(&root), Some("b"));
    st.fact(
        &session,
        3,
        "run.started",
        &run,
        json!({"runtimeSnapshot":{"collaborationRole":"planner"}}),
    );
    let ctx = st.run_command(
        json!({"action":"project.context","sessionId":session,"runId":run}),
        true,
    );
    assert_eq!(ctx["memberId"], coordinator["id"]);
    for (origin, recipient, key) in [
        (session.as_str(), "reviewer", "out"),
        ("b", root.as_str(), "back"),
    ] {
        let receipt = st.run_command(
            json!({"action":"message.send","sessionId":origin,"runId":run,
            "projectId":"p","requestId":key,"to":[recipient],"text":key}),
            true,
        );
        assert_eq!(receipt["deliveries"][0]["to"], recipient);
    }
    let bus = st.run_command(
        json!({"action":"events.read","projectId":"p","scopeSessionId":session}),
        false,
    );
    let messages: Vec<_> = bus["events"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|event| event["type"] == "message.sent")
        .collect();
    assert_eq!(messages.len(), 2);
    for (event, (from, to, body)) in messages.iter().zip([
        (root.as_str(), "reviewer", "out"),
        ("reviewer", root.as_str(), "back"),
    ]) {
        assert_eq!(event["senderId"], from);
        assert_eq!(event["recipientIds"], json!([to]));
        assert_eq!(event["summary"], body);
        assert!(event["payload"].get("text").is_none());
    }
    let too_long = "x".repeat(65537);
    for (field, value) in [("text", json!(too_long)), ("to", json!([too_long]))] {
        let mut invalid = json!({"action":"message.send","sessionId":session,"runId":run,
            "projectId":"p","requestId":"invalid","to":["reviewer"],"text":"sample"});
        invalid[field] = value;
        assert!(st.cmd(invalid, true).is_err());
    }
    assert!(id(&json!({"id":root}), "id").is_err());
}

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
fn local_rule_and_route_edits_do_not_publish_a_temporary_team() {
    let st = Store::new();
    planner(&st, "a");
    let root = activate(&st, "a");
    st.run_command(json!({"action":"member.save","projectId":"p","scopeSessionId":"a","expectedRevision":0,"rememberAsDefault":false,
        "entity":{"id":"local","name":"Local","registrationId":"native","managerId":root["id"]}}),false);
    st.run_command(json!({"action":"reviewRoute.save","projectId":"p","scopeSessionId":"a","expectedRevision":0,"rememberAsDefault":false,
        "entity":{"messageType":"plan.changed","reviewerId":"local","enabled":true}}),false);
    st.run_command(json!({"action":"rule.save","projectId":"p","scopeSessionId":"a","expectedRevision":0,"rememberAsDefault":false,
        "entity":{"id":"watch","name":"watch","targetId":"local","eventType":"message.sent","tag":"help","source":"event"}}),false);
    let snapshot = |s: &str| {
        st.run_command(
            json!({"action":"project.snapshot","projectId":"p","scopeSessionId":s}),
            false,
        )
    };
    let a = snapshot("a");
    assert_eq!(a["reviewRoutes"].as_array().unwrap().len(), 1);
    assert_eq!(a["rules"].as_array().unwrap().len(), 1);
    planner(&st, "b");
    activate(&st, "b");
    let b = snapshot("b");
    assert_eq!(b["members"].as_array().unwrap().len(), 1);
    assert_eq!(b["reviewRoutes"], json!([]));
    assert_eq!(b["rules"], json!([]));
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
        let text:String=conn.query_row("SELECT c.text FROM collab_deliveries d JOIN collab_events e USING(project,seq) JOIN collab_message_contents c ON c.project=e.project AND c.message=e.payload->>'$.messageId' WHERE d.recipient=?",[worker],|r|r.get(0)).unwrap();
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
        assert_eq!(sent["summary"], session);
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
fn bus_terms_match_any_literal_across_scope_fields_before_paging() {
    let st = Store::new();
    planner(&st, "a");
    let owner = activate(&st, "a");
    st.save("writer-agent", "native", opt(&owner, "id"), None);
    st.save("worker", "native", opt(&owner, "id"), None);
    let send = |who: &str, kind: &str, tag: &str, text: &str, request: &str| {
        st.run_command(
            json!({"action":"message.send","projectId":"p","sessionId":"a","runId":"plan",
            "requestId":request,"to":[who],"type":kind,"tags":[tag],"text":text}),
            true,
        )["messageId"]
            .clone()
    };
    let object = send("writer-agent", "evidence", "plain", "ordinary", "one");
    let tag = send("worker", "evidence", "file.write", "ordinary", "two");
    let ty = send(
        "worker",
        "path.write.intent",
        "file.write",
        "ordinary",
        "three",
    );
    let full = send(
        "worker",
        "evidence",
        "plain",
        &("先".repeat(170) + "ÉTAPE %_"),
        "four",
    );
    let legacy = send("worker", "evidence", "plain", "old preview", "five");
    let title = st.run_command(json!({"action":"task.create","projectId":"p","scopeSessionId":"a","requestId":"job","memberId":"worker","title":"工单标题：Independent schedule"}),false);
    transaction(&st.c,&st.s,|db| {
        db.execute("UPDATE collab_events SET payload=json_set(payload,'$.text','Historical Inline') WHERE project='p' AND type='message.sent' AND payload->>'$.messageId'=?1",[legacy.as_str().unwrap()])?;
        db.execute("DELETE FROM collab_message_contents WHERE project='p' AND message=?1",[legacy.as_str().unwrap()])?;
        append(db,"p","file.write.finished",Some("worker"),None,None,&json!({"status":"completed"}))?;
        Ok(())
    }).unwrap();
    let query = |terms: Value, filters: Value| {
        let mut v =
            json!({"action":"bus.query","projectId":"p","scopeSessionId":"a","terms":terms});
        v.as_object_mut()
            .unwrap()
            .extend(filters.as_object().unwrap().clone());
        st.run_command(v, false)
    };
    let events = |v: &Value| v["events"].as_array().unwrap().clone();
    let joined = query(json!(["  WRITE   étape", "missing"]), json!({}));
    assert_eq!(joined["termsApplied"], true);
    let rows = events(&joined);
    let ids: Vec<_> = rows
        .iter()
        .filter_map(|e| e["messageId"].as_str())
        .collect();
    for id in [&object, &tag, &ty, &full] {
        assert_eq!(ids.iter().filter(|v| Some(**v) == id.as_str()).count(), 1);
    }
    assert_eq!(
        rows.iter()
            .filter(|e| e["type"] == "file.write.finished")
            .count(),
        1
    );
    let state = query(json!(["write"]), json!({"category":"state"}));
    assert_eq!(events(&state).len(), 1);
    assert_eq!(state["events"][0]["type"], "file.write.finished");
    let before = state["throughSequence"].as_i64().unwrap();
    let page = query(
        json!(["WRITE", "ÉTAPE"]),
        json!({"beforeSequence":before,"limit":1}),
    );
    assert_eq!(page["events"][0]["messageId"], full);
    assert_eq!(page["hasEarlierEvents"], true);
    let earlier = query(
        json!(["WRITE"]),
        json!({"beforeSequence":page["throughSequence"],"limit":1}),
    );
    assert_eq!(earlier["events"][0]["messageId"], ty);
    assert!(events(&query(json!(["write"]), json!({"tag":"wri"}))).is_empty());
    assert!(events(&query(json!(["write"]), json!({"scopeSessionId":"b"}))).is_empty());
    assert_eq!(
        query(json!(["%_"]), json!({}))["events"][0]["messageId"],
        full
    );
    assert_eq!(
        query(json!(["historical"]), json!({}))["events"][0]["messageId"],
        legacy
    );
    assert!(events(&query(json!(["独立", "SCHEDULE"]), json!({})))
        .iter()
        .any(|e| e["taskId"] == title["id"]));
    let blank = query(json!([" ", "\t"]), json!({}));
    assert!(blank.get("termsApplied").is_none());
    assert_eq!(
        blank,
        st.run_command(
            json!({"action":"bus.query","projectId":"p","scopeSessionId":"a"}),
            false
        )
    );
}

#[test]
fn scoped_snapshot_counts_retained_bus_rows_independently_of_cursor_and_pages() {
    let st = Store::new();
    let snapshot = |scope| {
        st.run_command(
            json!({"action":"project.snapshot","projectId":"p","scopeSessionId":scope}),
            false,
        )
    };
    assert_eq!(snapshot("a")["busEventCount"], 0);
    let db = Connection::open(&st.c).unwrap();
    // Pre-existing scoped rows can have gaps and need no per-object index to count.
    db.execute_batch(
        "WITH RECURSIVE seq(n) AS (VALUES(1) UNION ALL SELECT n+1 FROM seq WHERE n<105)
         INSERT INTO collab_session_bus(project,session,seq,audit_seq,type,payload,at)
         SELECT 'p','a',n,n,'legacy.sample','{}','2026-12-01' FROM seq WHERE n NOT IN(2,51);
         INSERT INTO collab_session_bus(project,session,seq,audit_seq,type,payload,at)
         VALUES('p','b',44,106,'legacy.sample','{}','2026-12-01');",
    )
    .unwrap();
    let latest = snapshot("a");
    assert_eq!(latest["events"].as_array().unwrap().len(), 100);
    assert_eq!(latest["hasEarlierEvents"], true);
    assert_eq!(latest["throughSequence"], 105);
    assert_eq!(latest["busEventCount"], 103);
    let before = latest["events"][0]["sequence"].as_i64().unwrap();
    let older = st.run_command(
        json!({"action":"bus.query","projectId":"p","scopeSessionId":"a","beforeSequence":before}),
        false,
    );
    assert_eq!(older["events"].as_array().unwrap().len(), 3);
    let unmatched = st.run_command(
        json!({"action":"bus.query","projectId":"p","scopeSessionId":"a","tag":"missing"}),
        false,
    );
    assert!(unmatched["events"].as_array().unwrap().is_empty());
    assert_eq!(snapshot("a")["busEventCount"], 103);
    assert_eq!(snapshot("b")["busEventCount"], 1);
    db.execute(
        "DELETE FROM collab_session_bus WHERE project='p' AND session='a' AND seq=1",
        [],
    )
    .unwrap();
    let changed = snapshot("a");
    assert_eq!(changed["throughSequence"], latest["throughSequence"]);
    assert_eq!(changed["events"], latest["events"]);
    assert_eq!(changed["busEventCount"], 102);
    assert_ne!(changed["snapshotRevision"], latest["snapshotRevision"]);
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
        assert_eq!(v["events"][0]["summary"], s);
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
    assert_eq!(b["events"][0]["summary"], "b");
    assert!(seq(&db, "p").unwrap() >= old_head);
    assert_eq!(db.query_row("SELECT count(*) FROM collab_events WHERE type='source.received' AND json_extract(payload,'$.text')='a'",[],|r|r.get::<_,i64>(0)).unwrap(),0);
}

#[test]
fn deleting_owned_team_preserves_long_parent_and_assigned_child_identities() {
    let st = Store::new();
    let db = Connection::open(&st.c).unwrap();
    let journal = Connection::open(&st.s).unwrap();
    let parent = format!("session:{}", "主会话".repeat(45));
    let child = format!("session:{}", "成员会话".repeat(38));
    for session in [&parent, &child] {
        db.execute(
            "INSERT INTO session_catalog VALUES(?, 'Team', 'p','[]',NULL,'1','1')",
            [session],
        )
        .unwrap();
        journal
            .execute("INSERT INTO sessions VALUES(?, 'Team',NULL,'1')", [session])
            .unwrap();
    }
    planner(&st, &parent);
    let owner = activate(&st, &parent);
    st.save("worker", "native", owner["id"].as_str(), None);
    let task = st.run_command(
        json!({"action":"task.create","projectId":"p","scopeSessionId":parent,
        "memberId":"worker","requestId":"dispatch","title":"Child task"}),
        false,
    );
    // A retried claim must honor the Session already proposed for this attempt.
    db.execute("UPDATE collab_attempts SET data=json_set(data,'$.proposedSessionId',?1) WHERE project='p' AND task=?2",
        params![child, task["id"].as_str().unwrap()]).unwrap();
    let job = st.run_command(json!({"action":"native.next","capacity":1}), true)["job"].clone();
    assert_eq!(job["proposedSessionId"], child);
    st.run_command(
        json!({"action":"native.bind","projectId":"p","taskId":task["id"],
        "attemptId":job["attemptId"],"sessionId":child,"runId":job["runId"]}),
        true,
    );
    st.run_command(
        json!({"action":"native.fail","projectId":"p","taskId":task["id"],
        "attemptId":job["attemptId"],"result":"test worker finished with an error"}),
        true,
    );
    let children = session_delete::check_session_delete(&db, std::slice::from_ref(&parent), &st.s)
        .expect("an owned terminal assignment should be removable");
    assert_eq!(children, vec![child.clone()]);

    let mut catalog = crate::conversation_catalog::ConversationCatalog::load(&st.c).unwrap();
    catalog
        .finish_session_deletion(&st.c, &[parent.clone(), child.clone()], None)
        .unwrap();
    assert!(catalog.session(&parent).is_none() && catalog.session(&child).is_none());
    assert!(catalog.session("b").is_some());
    assert!(!db
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM collab_tasks WHERE id=?)",
            [task["id"].as_str().unwrap()],
            |row| row.get::<_, bool>(0)
        )
        .unwrap());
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

#[test]
fn directed_bus_has_one_body_scoped_read_only_detail_and_individual_receipts() {
    let st = Store::new();
    planner(&st, "a");
    let root = activate(&st, "a");
    st.save("first", "native", root["id"].as_str(), Some("b"));
    st.save("second", "native", root["id"].as_str(), None);
    let text = "长数据🦀".repeat(5000);
    let send = json!({"action":"message.send","projectId":"p","sessionId":"a","runId":"plan","requestId":"first-send","to":["first","second"],"text":text,"type":"research.note","tags":["review-material"]});
    let one = st.run_command(send.clone(), true);
    assert_eq!(st.run_command(send, true), one);
    let d1 = &one["deliveries"][0]["deliveryId"];
    let list = |s: &str, field: &str, filter: Value| {
        let mut v = json!({"action":"bus.query","projectId":"p","scopeSessionId":s});
        v[field] = filter;
        st.run_command(v, false)
    };
    for (field, arg) in [
        ("objectId", one["messageId"].clone()),
        ("objectId", d1.clone()),
        ("objectId", json!("first")),
        ("messageType", json!("research.note")),
        ("tag", json!("review-material")),
    ] {
        let page = list("a", field, arg);
        assert_eq!(page["events"].as_array().unwrap().len(), 1);
        let event = &page["events"][0];
        assert_eq!(event["category"], "communication");
        assert_eq!(event["scopeSessionId"], "a");
        assert_eq!(event["observedBy"], "@host");
        assert!(event["summary"].as_str().unwrap().chars().count() <= 161);
        assert!(!event.to_string().contains(&text));
    }
    let detail = json!({"action":"bus.detail","projectId":"p","scopeSessionId":"a","messageId":one["messageId"]});
    let receipt = st.run_command(detail.clone(), false);
    assert_eq!(receipt["payload"]["text"], text);
    assert_eq!(receipt["deliveries"][0]["state"], "pending");
    let mut other = detail.clone();
    other["scopeSessionId"] = json!("b");
    assert!(st.cmd(other, false).is_err());
    st.run_command(
        json!({"action":"message.ack","projectId":"p","sessionId":"b","deliveryId":d1}),
        true,
    );
    let after = st.run_command(detail, false);
    assert_eq!(after["deliveries"][0]["state"], "accepted");
    assert_eq!(after["deliveries"][1]["state"], "pending");
    let db = Connection::open(&st.c).unwrap();
    for sql in [
        "SELECT payload FROM collab_events WHERE type='message.sent'",
        "SELECT payload FROM collab_session_bus WHERE type='message.sent'",
        "SELECT body FROM collab_receipts WHERE request='first-send'",
    ] {
        let value: String = db.query_row(sql, [], |r| r.get(0)).unwrap();
        assert!(!value.contains(&text));
    }
    assert_eq!(
        db.query_row(
            "SELECT count(*) FROM collab_message_contents WHERE text=?",
            [&text],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        1
    );
    db.execute("DELETE FROM collab_routes WHERE member='first'", [])
        .unwrap();
    let audit = |id: &str| {
        st.run_command(
            json!({"action":"bus.routes.audit","projectId":"p","scopeSessionId":"a","memberId":id}),
            false,
        )
    };
    assert_eq!(
        audit("first")["routes"][0]["status"],
        "missing_registration"
    );
    assert_eq!(
        audit("unknown")["routes"][0]["status"],
        "source_member_missing"
    );
    assert!(st.cmd(json!({"action":"message.send","projectId":"p","sessionId":"a","runId":"plan","requestId":"broken","to":["first"],"text":"unroutable"}),true).is_err());
}

#[test]
fn introduced_peer_accepts_only_the_active_task_question_and_its_correlated_reply() {
    let st = Store::new();
    planner(&st, "a");
    let coordinator = activate(&st, "a");
    st.save("worker", "native", opt(&coordinator, "id"), Some("b"));
    st.save("expert", "native", opt(&coordinator, "id"), None);
    let task=st.run_command(json!({"action":"task.create","projectId":"p","scopeSessionId":"a","requestId":"work","memberId":"worker","title":"Check data","consult":[{"member":"expert","topic":"units"}]}), false);
    let a1 = task["attempts"][0]["id"].as_str().unwrap();
    let job = st.run_command(json!({"action":"native.next"}), true)["job"].clone();
    assert_eq!(job["attemptId"], a1);
    let from_worker = |v| {
        transaction(&st.c, &st.s, |db| {
            mail::external_command(db, "p", "worker", a1, &v)
        })
    };
    let from_expert = |v: &Value| {
        transaction(&st.c, &st.s, |db| {
            mail::command(db, "p", "expert", req(v, "action")?, v)
        })
    };
    let ask = json!({"action":"message.send","requestId":"units","to":["expert"],"type":"question","text":"Which unit?"});
    let sent = from_worker(ask.clone()).unwrap();
    assert_eq!(from_worker(ask).unwrap(), sent);
    let recv = json!({"action":"message.recv"});
    let inbox = from_expert(&recv).unwrap();
    assert_eq!(inbox["deliveries"][0]["messageId"], sent["messageId"]);
    assert_eq!(
        inbox["deliveries"][0]["replyWith"],
        json!({"action":"message.send","to":["worker"],"type":"answer","replyTo":sent["messageId"]})
    );
    let mut reply = json!({"action":"message.send","requestId":"answer","to":["worker"],"type":"answer","text":"kg"});
    assert!(from_expert(&reply).is_err());
    reply = inbox["deliveries"][0]["replyWith"].clone();
    reply["requestId"] = json!("answer");
    reply["text"] = json!("kg");
    let answer = from_expert(&reply).unwrap();
    assert_eq!(
        from_worker(recv.clone()).unwrap()["deliveries"][0]["messageId"],
        answer["messageId"]
    );
    assert!(from_worker(json!({"action":"task.create","requestId":"cross","memberId":"expert","title":"Do another task"})).is_err());
    let detail = json!({"action":"bus.detail","projectId":"p","scopeSessionId":"a","messageId":answer["messageId"]});
    assert_eq!(
        st.run_command(detail.clone(), false)["deliveries"][0]["state"],
        "pending"
    );
    transaction(&st.c, &st.s, |db| {
        let task = work::task(db, "p", id(&task, "id")?)?;
        work::settle(
            db,
            "p",
            &task,
            work::current_attempt(&task)?.clone(),
            "succeeded",
            "done",
        )
    })
    .unwrap();
    assert_eq!(
        st.run_command(detail, false)["deliveries"][0]["state"],
        "withdrawn"
    );
    assert!(from_expert(&recv).unwrap()["deliveries"]
        .as_array()
        .unwrap()
        .is_empty());
    reply["requestId"] = json!("late");
    assert!(from_expert(&reply).is_err());
}

#[test]
fn simultaneous_sends_keep_one_receipt_per_request_and_replay_in_committed_order() {
    let st = Store::new();
    planner(&st, "a");
    let root = activate(&st, "a");
    st.save("peer", "native", opt(&root, "id"), Some("b"));
    let start = std::sync::Barrier::new(4);
    let outputs = std::thread::scope(|threads| {
        let runs:Vec<_>=["same","same","left","right"].iter().map(|request|{
            let gate=&start;
            let st=&st;
            threads.spawn(move ||{gate.wait(); st.run_command(json!({"action":"message.send","projectId":"p","sessionId":"a","runId":"plan","requestId":request,"text":request,"to":["peer"]}),true)})
        }).collect();
        runs.into_iter()
            .map(|job| job.join().unwrap())
            .collect::<Vec<_>>()
    });
    assert_eq!(outputs[0], outputs[1]);
    let page = st.run_command(
        json!({"action":"bus.query","projectId":"p","scopeSessionId":"a","messageType":"message"}),
        false,
    );
    let events = page["events"].as_array().unwrap();
    assert_eq!(events.len(), 3);
    let mut sent: Vec<_> = outputs
        .iter()
        .map(|r| (r["sequence"].as_i64().unwrap(), r["messageId"].clone()))
        .collect();
    sent.sort_by_key(|r| r.0);
    sent.dedup();
    assert_eq!(
        sent,
        events
            .iter()
            .map(|e| (e["sequence"].as_i64().unwrap(), e["messageId"].clone()))
            .collect::<Vec<_>>()
    );
    assert_eq!(
        st.run_command(
            json!({"action":"message.recv","projectId":"p","sessionId":"b"}),
            true
        )["deliveries"]
            .as_array()
            .unwrap()
            .len(),
        3
    );
}

#[test]
fn legacy_inline_mail_and_proven_assignment_rebuild_from_the_owned_source() {
    let st = Store::new();
    planner(&st, "a");
    let root = activate(&st, "a");
    st.save("worker", "native", opt(&root, "id"), Some("b"));
    let body = "legacy-text".repeat(300);
    let sent=st.run_command(json!({"action":"message.send","projectId":"p","sessionId":"a","runId":"plan","to":["worker"],"text":body,"tags":["legacy"],"requestId":"send"}),true);
    let task=st.run_command(json!({"action":"task.create","projectId":"p","scopeSessionId":"a","requestId":"legacy-job","memberId":"worker","title":"legacy work"}),false);
    let aid = id(&task["attempts"][0], "id").unwrap();
    let job = st.run_command(json!({"action":"native.next"}), true)["job"].clone();
    assert_eq!(job["attemptId"], aid);
    let result = "very long evidence".repeat(300);
    transaction(&st.c, &st.s, |db| {
        let task = work::task(db, "p", id(&task, "id")?)?;
        work::settle(
            db,
            "p",
            &task,
            work::current_attempt(&task)?.clone(),
            "succeeded",
            &result,
        )
    })
    .unwrap();
    let c = Connection::open(&st.c).unwrap();
    c.execute("UPDATE collab_events SET payload=json_set(payload,'$.text',?) WHERE project='p' AND type='message.sent' AND payload->>'$.messageId'=?",params![body,id(&sent,"messageId").unwrap()]).unwrap();
    c.execute("DELETE FROM collab_message_contents", [])
        .unwrap();
    c.execute("DELETE FROM collab_assignments", []).unwrap();
    c.execute("DELETE FROM collab_bus_keys", []).unwrap();
    c.execute(
        "DELETE FROM collab_migrations WHERE id='conversation-bus-index-v2'",
        [],
    )
    .unwrap();
    drop(c);
    let listed = st.run_command(
        json!({"action":"bus.query","projectId":"p","scopeSessionId":"a","tag":"legacy"}),
        false,
    );
    assert_eq!(listed["events"][0]["messageId"], sent["messageId"]);
    let detail=st.run_command(json!({"action":"bus.detail","projectId":"p","scopeSessionId":"a","messageId":sent["messageId"]}),false);
    assert_eq!(detail["payload"]["text"], body);
    let q = json!({"action":"bus.query","projectId":"p","scopeSessionId":"a","messageType":"task.created","objectId":aid});
    let entry = st.run_command(q.clone(), false)["events"][0].clone();
    let d=st.run_command(json!({"action":"bus.detail","projectId":"p","scopeSessionId":"a","sequence":entry["sequence"]}),false);
    assert_eq!(d["deliveries"][0]["state"], "accepted");
    assert_eq!(d["deliveries"][0]["boundary"], "taskClaim");
    assert_eq!(st.run_command(q, false)["events"][0], entry);
    let overview = st.run_command(
        json!({"action":"project.snapshot","projectId":"p","scopeSessionId":"a"}),
        false,
    );
    assert!(!overview.to_string().contains(&result));
    let state=st.run_command(json!({"action":"bus.query","projectId":"p","scopeSessionId":"a","category":"state","objectId":aid}),false);
    let done = state["events"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["type"] == "attempt.succeeded")
        .unwrap();
    let detail=st.run_command(json!({"action":"bus.detail","projectId":"p","scopeSessionId":"a","sequence":done["sequence"]}),false);
    assert_eq!(detail["result"]["text"], result);
}

#[test]
fn revision_dispatch_and_human_plan_wait_are_scoped_and_keep_the_original_cursors() {
    let st = Store::new();
    planner(&st, "a");
    let center = activate(&st, "a");
    st.save("worker", "native", opt(&center, "id"), Some("b"));
    let create = json!({"action":"task.create","projectId":"p","sessionId":"a","runId":"plan","memberId":"worker","requestId":"first","title":"Measure"});
    let task = st.run_command(create, true);
    let a1 = id(&task["attempts"][0], "id").unwrap();
    assert_eq!(
        st.run_command(json!({"action":"native.next"}), true)["job"]["attemptId"],
        a1
    );
    transaction(&st.c, &st.s, |db| {
        let t = work::task(db, "p", id(&task, "id")?)?;
        work::settle(
            db,
            "p",
            &t,
            work::current_attempt(&t)?.clone(),
            "succeeded",
            "original evidence",
        )
    })
    .unwrap();
    let review=st.run_command(json!({"action":"attempt.read","projectId":"p","sessionId":"a","runId":"plan","taskId":task["id"],"attemptId":a1}),true)["attempt"]["review"].clone();
    let redo = json!({"action":"task.review","projectId":"p","sessionId":"a","runId":"plan","requestId":"return","taskId":task["id"],"attemptId":a1,"decisionId":review["decisionId"],"decision":"revise","note":"Recheck units"});
    let next = st.run_command(redo.clone(), true);
    let a2 = id(&next["attempts"][1], "id").unwrap();
    let audit = Connection::open(&st.c).unwrap();
    let decoded=read_json(&audit,"SELECT payload FROM collab_events WHERE project='p' AND type='attempt.queued' AND attempt=?",[a2]).unwrap().unwrap();
    assert!(decoded.get("requestId").is_none());
    drop(audit);

    assert_eq!(st.run_command(redo, true), next);
    let lookup = |filter: Value| {
        let mut v = json!({"action":"bus.query","projectId":"p","scopeSessionId":"a"});
        v.as_object_mut()
            .unwrap()
            .extend(filter.as_object().unwrap().clone());
        st.run_command(v, false)["events"].clone()
    };
    assert_eq!(
        lookup(json!({"messageType":"task.created","objectId":"first"}))
            .as_array()
            .unwrap()
            .len(),
        1
    );
    let events = lookup(json!({"messageType":"task.reassigned","objectId":a1}));
    assert_eq!(events.as_array().unwrap().len(), 1);
    let e = &events[0];
    assert_eq!(e["senderId"], center["id"]);
    assert_eq!(e["recipientIds"], json!(["worker"]));
    assert_eq!(e["attemptId"], a2);
    assert_eq!(e["payload"]["previousAttemptId"], a1);
    assert_eq!(e["payload"]["decisionId"], review["decisionId"]);
    assert_eq!(e["payload"]["requestId"], "return");
    let open = || {
        st.run_command(json!({"action":"bus.detail","projectId":"p","scopeSessionId":"a","eventRef":e["eventRef"]}),false)
    };
    assert_eq!(open()["deliveries"][0]["state"], "pending");
    assert_eq!(
        lookup(json!({"objectId":e["eventRef"]}))[0]["sequence"],
        e["sequence"]
    );
    assert!(st.cmd(json!({"action":"bus.detail","projectId":"p","scopeSessionId":"b","eventRef":e["eventRef"]}),false).is_err());
    assert_eq!(
        st.run_command(json!({"action":"native.next"}), true)["job"]["attemptId"],
        a2
    );
    assert_eq!(open()["deliveries"][0]["state"], "accepted");
    st.fact(
        "a",
        3,
        "plan.published",
        "plan",
        json!({"planId":"P42","revision":2,"title":"Lengthy source contents are private"}),
    );
    st.fact(
        "a",
        4,
        "run.waiting",
        "plan",
        json!({"reason":"plan","detail":"Lengthy source contents are private"}),
    );
    Connection::open(&st.s).unwrap().execute("UPDATE session_events SET occurred_at='1796466954301' WHERE session_id='a' AND sequence=4",[]).unwrap();
    st.run_command(
        json!({"action":"project.snapshot","projectId":"p","scopeSessionId":"a"}),
        false,
    );
    let waiting = lookup(json!({"objectId":"P42"}));
    assert_eq!(waiting[0]["createdAt"], "2026-12-05T10:35:54.301Z");
    assert_eq!(waiting[0]["toStatus"], "awaitingUser");
    assert_eq!(waiting[0]["payload"]["sourceSessionId"], "a");
    assert!(!waiting.to_string().contains("Lengthy source"));
    st.fact(
        "a",
        5,
        "plan.confirmed",
        "plan",
        json!({"planId":"P42","revision":2}),
    );
    st.run_command(
        json!({"action":"project.snapshot","projectId":"p","scopeSessionId":"a"}),
        false,
    );
    assert_eq!(
        lookup(json!({"objectId":"P42"}))[1]["toStatus"],
        "confirmed"
    );
    // Recreate the previous release's omitted rows while retaining their raw source facts.
    let db = Connection::open(&st.c).unwrap();
    db.execute_batch("PRAGMA foreign_keys=ON; DROP TRIGGER collab_drop_bus_audit;")
        .unwrap();
    db.execute("DELETE FROM collab_session_bus WHERE type='attempt.review.inspected' OR (type='attempt.queued' AND attempt=?)",[a2]).unwrap();
    db.execute("DELETE FROM collab_assignments WHERE attempt=?", [a2])
        .unwrap();
    db.execute("UPDATE collab_events SET payload=json_object('previousAttemptId',?,'fromStatus','queued') WHERE type='attempt.queued' AND attempt=?",params![a1,a2]).unwrap();
    db.execute("DELETE FROM collab_migrations WHERE id IN ('conversation-workflow-gaps-v1','conversation-command-links-v2')",[]).unwrap();
    let before: i64 = db
        .query_row(
            "SELECT max(seq) FROM collab_session_bus WHERE session='a'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    let restored = open();
    assert!(restored["event"]["sequence"].as_i64().unwrap() > before);
    assert_eq!(restored["event"]["eventRef"], e["eventRef"]);
    assert_eq!(restored["event"]["payload"]["backfilled"], true);
    assert_eq!(restored["event"]["payload"]["requestId"], "return");
    assert_eq!(restored["deliveries"][0]["state"], "accepted");
    assert!(lookup(json!({"objectId":review["decisionId"]}))
        .as_array()
        .unwrap()
        .iter()
        .any(|item| item["type"] == "attempt.review.inspected"
            && item["payload"]["backfilled"] == true));
}

#[test]
#[ignore = "requires a checkpointed catalog/session pair with historical workflow gaps; opens an isolated copy"]
fn replay_checkpointed_workflow_gap_fixture() {
    use std::env;
    let fixture = std::path::PathBuf::from(env::var("ACHBIT_COLLAB_FIXTURE").unwrap());
    let scope = env::var("ACHBIT_COLLAB_SCOPE").unwrap();
    let copy = tempfile::tempdir().unwrap();
    let c = copy.path().join("catalog.sqlite3");
    let s = copy.path().join("session.sqlite3");
    std::fs::copy(fixture.join("catalog.sqlite3"), &c).unwrap();
    std::fs::copy(fixture.join("session.sqlite3"), &s).unwrap();
    let base = Connection::open(&c).unwrap();
    let p: String = base
        .query_row(
            "SELECT project_id FROM session_catalog WHERE session_id=?",
            [&scope],
            |r| r.get(0),
        )
        .unwrap();
    let ids = |db: &Connection| max_keys(db, &p, &scope);
    let before = ids(&base);
    drop(base);
    let replay = || {
        transaction(&c,&s,|db|{
        let after=ids(db);assert!(after.starts_with(&before));
        let mut receipts=Vec::new();
        for pair in after.iter().skip(before.len()){
            let detail=dispatch(db,&json!({"action":"bus.detail","projectId":p,"scopeSessionId":scope,"sequence":pair[0]}),false)?;
            let event=&detail["event"];
            receipts.push(json!({"sequence":pair[0],"audit":pair[1],"eventRef":event["eventRef"],"type":event["type"],
                "messageType":event["messageType"],"taskId":event["taskId"],"attemptId":event["attemptId"],"previousAttemptId":event["payload"]["previousAttemptId"],
                "requestId":event["payload"]["requestId"],"backfilled":event["payload"]["backfilled"],"deliveries":detail["deliveries"]}));
        }
        Ok(json!({"preserved":before.len(),"firstAssignmentRequest":dispatch(db,&json!({"action":"bus.detail","projectId":p,"scopeSessionId":scope,"sequence":1}),false)?["event"]["payload"]["requestId"],"recovered":receipts}))
    }).unwrap()
    };
    let report = replay();
    assert_eq!(report, replay());
    let records = report["recovered"].as_array().unwrap();
    assert!(records
        .iter()
        .any(|e| e["type"] == "attempt.review.inspected"));
    assert!(records.iter().any(|e| e["messageType"] == "task.reassigned"
        && e["previousAttemptId"].is_string()
        && e["requestId"].is_string()
        && e["deliveries"][0]["state"] == "accepted"));
    eprintln!("workflow_recovery_receipt={report}");
}
fn max_keys(db: &Connection, p: &str, scope: &str) -> Vec<Value> {
    json_rows(db,"SELECT json_array(seq,audit_seq,type) FROM collab_session_bus WHERE project=? AND session=? ORDER BY seq",params![p,scope]).unwrap()
}

#[test]
fn closing_a_worker_keeps_only_its_original_task_outcome_through_review_or_stop() {
    for (gate, stop) in [(false, false), (true, false), (false, true)] {
        let st = Store::new();
        st.fact(
            "a",
            1,
            "session.collaboration.updated",
            "",
            json!({"role":"planner"}),
        );
        st.fact(
            "a",
            2,
            "message.committed",
            "",
            json!({"messageId":"human","role":"user","content":"Check measurements"}),
        );
        st.fact(
            "a",
            3,
            "run.started",
            "plan",
            json!({"inputMessageId":"human","runtimeSnapshot":{"collaborationRole":"planner"}}),
        );
        let center = activate(&st, "a");
        st.save("worker", "native", opt(&center, "id"), Some("b"));
        st.save("reviewer", "native", opt(&center, "id"), None);
        let mut req = json!({"action":"task.create","projectId":"p","sessionId":"a","runId":"plan","memberId":"worker","title":"measure","requestId":"job"});
        if gate {
            req["reviewerId"] = json!("reviewer");
        }
        let task = st.run_command(req, true);
        let aid = id(&task["attempts"][0], "id").unwrap();
        if !stop {
            assert_eq!(
                st.run_command(json!({"action":"native.next"}), true)["job"]["attemptId"],
                aid
            );
        }
        let noise=st.run_command(json!({"action":"message.send","projectId":"p","sessionId":"b","to":[center["id"]],"text":"ordinary note","requestId":"note"}),true);
        st.run_command(json!({"action":"member.retire","projectId":"p","scopeSessionId":"a","memberId":"worker","requestId":"retire","policy":if stop{"stop"}else{"afterCurrent"},"expectedRevision":1}),false);
        let settle = |task_id: &str, result: &str| {
            transaction(&st.c, &st.s, |db| {
                let t = work::task(db, "p", task_id)?;
                work::settle(
                    db,
                    "p",
                    &t,
                    work::current_attempt(&t)?.clone(),
                    "succeeded",
                    result,
                )
            })
            .unwrap()
        };
        if !stop {
            settle(id(&task, "id").unwrap(), "owned result");
        }
        assert_eq!(st.run_command(json!({"action":"member.history","projectId":"p","scopeSessionId":"a","memberId":"worker"}),false)["member"]["lifecycle"],"retired");
        let recv = || {
            st.run_command(json!({"action":"message.recv","projectId":"p","sessionId":"a","runId":"plan","replyTo":task["id"]}),true)["deliveries"].clone()
        };
        if gate {
            assert_eq!(recv(), json!([]));
            let reviewer = st.run_command(json!({"action":"native.next"}), true)["job"].clone();
            assert_eq!(reviewer["memberId"], "reviewer");
            assert!(reviewer["title"].as_str().unwrap().contains("owned result"));
            settle(id(&reviewer, "taskId").unwrap(), "review complete");
        }
        if gate {
            let inspection=st.run_command(json!({"action":"attempt.read","projectId":"p","sessionId":"a","runId":"plan","taskId":task["id"],"attemptId":aid}),true);
            assert_eq!(inspection["attempt"]["review"]["inspectedBy"], center["id"]);
            let decision=st.run_command(json!({"action":"task.review","projectId":"p","sessionId":"a","runId":"plan","taskId":task["id"],"attemptId":aid,"requestId":"accept","decisionId":inspection["attempt"]["review"]["decisionId"],"decision":"accept","note":"checked"}),true);
            assert_eq!(decision["attempts"][0]["review"]["status"], "accepted");
        }
        let msgs = recv();
        assert_eq!(msgs.as_array().unwrap().len(), 1);
        assert_eq!(msgs[0]["resultRef"]["attemptId"], aid);
        assert_eq!(
            msgs[0]["outcome"],
            if stop { "cancelled" } else { "succeeded" }
        );
        let d = &msgs[0]["deliveryId"];
        assert_eq!(st.run_command(json!({"action":"message.ack","projectId":"p","sessionId":"a","runId":"plan","deliveryId":d}),true)["acknowledged"],true);
        assert!(recv().as_array().unwrap().is_empty());
        let note=st.run_command(json!({"action":"bus.detail","projectId":"p","scopeSessionId":"a","messageId":noise["messageId"]}),false);
        assert_eq!(note["deliveries"][0]["state"], "withdrawn");
        assert!(st.cmd(json!({"action":"task.create","projectId":"p","sessionId":"a","runId":"plan","memberId":"worker","title":"later","requestId":"later"}),true).is_err());
        let db = Connection::open(&st.c).unwrap();
        assert!(!terminal::retired_return(&db, "p", aid, "worker", "reviewer").unwrap());
    }
}

#[test]
fn scoped_summary_exposes_bounded_public_diagnostics_and_completed_findings() {
    let st = Store::new();
    planner(&st, "a");
    let root = activate(&st, "a");
    st.save("worker", "native", opt(&root, "id"), Some("b"));
    let create = |key| {
        st.run_command(
            json!({"action":"task.create","projectId":"p","scopeSessionId":"a","requestId":key,"memberId":"worker","title":key}),
            false,
        )
    };
    let failed = create("original-diagnostic");
    let normal = create("normal-delivery");
    let investigation = create("investigation");
    let diagnostic = format!("{}private diagnostic suffix", "诊".repeat(162));
    let conclusion = format!("{}full finding suffix", "证".repeat(165));
    let receipt = transaction(&st.c, &st.s, |db| {
        db.execute("UPDATE collab_tasks SET data=json_set(data,'$.supervises',json(?)) WHERE project=? AND id=?",
            params![json!({"taskId":failed["id"],"attemptId":failed["attempts"][0]["id"],"memberId":"worker"}).to_string(),
                "p",id(&investigation,"id")?])?;
        for (task, status, result) in [
            (&failed, "failed", diagnostic.as_str()),
            (&normal, "succeeded", "regular business delivery"),
            (&investigation, "succeeded", conclusion.as_str()),
        ] {
            db.execute("UPDATE collab_attempts SET status=?1,data=json_set(data,'$.status',?1,'$.result',?2) WHERE project=?3 AND task=?4",
                params![status,result,"p",id(task,"id")?])?;
        }
        scoped_view::snapshot(db, "p", "a")
    })
    .unwrap();
    let by_id = |task: &Value| {
        &receipt["tasks"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["id"] == task["id"])
            .unwrap()["attempts"][0]
    };
    assert_eq!(by_id(&failed)["outcomePreview"], "诊".repeat(160));
    assert_eq!(by_id(&investigation)["outcomePreview"], "证".repeat(160));
    assert!(by_id(&normal).get("outcomePreview").is_none());
    assert!(by_id(&failed).get("result").is_none());
    assert!(!receipt.to_string().contains("full finding suffix"));
}

#[test]
fn failure_reviewer_templates_respect_user_configuration_and_session_identity() {
    let st = Store::new();
    planner(&st, "a");
    let lead = activate(&st, "a");
    let choose = |scope: &str, req: &str, fields: Value, internal: bool| {
        let mut args = json!({"action":"team.setFailureReviewer","requestId":req,"projectId":"p"});
        if internal {
            args["sessionId"] = json!(scope);
            args["runId"] = json!("plan");
        } else {
            args["scopeSessionId"] = json!(scope);
        }
        args.as_object_mut()
            .unwrap()
            .extend(fields.as_object().unwrap().clone());
        st.cmd(args, internal)
    };
    let role = json!({"templateId":"native-executor","roleId":"executor"});
    assert!(choose("a", "disabled", role.clone(), true).is_err());
    st.run_command(json!({"action":"team.setCustomizationPolicy","projectId":"p","scopeSessionId":"a","requestId":"enable","enabled":true}),false);
    let created = choose("a", "create", role.clone(), true).unwrap();
    assert_eq!(created["source"], "coordinator");
    assert_eq!(choose("a", "reuse", role.clone(), true).unwrap(), created);
    let prior = st.save("user-specialist", "native", lead["id"].as_str(), None);
    let snapshot = || {
        st.run_command(
            json!({"action":"project.snapshot","projectId":"p","scopeSessionId":"a"}),
            false,
        )
    };
    assert!(snapshot()["failureReviewerCandidates"]
        .as_array()
        .unwrap()
        .contains(&prior["id"]));
    let user = choose("a", "pin", json!({"reviewerId":prior["id"]}), false).unwrap();
    assert_eq!(choose("a", "request-new", role, true).unwrap(), user);
    assert_eq!(user["source"], "user");
    let events = snapshot()["events"].as_array().unwrap().clone();
    assert_eq!(
        events
            .iter()
            .filter(|e| e["type"] == "team.failureReviewer.updated")
            .count(),
        2
    );
    let custom = json!({"id":"expert-team","name":"Expert team","failureReviewerRoleId":"expert","members":[{"id":"expert","name":"Diagnostician","registrationId":"native"}]});
    st.run_command(
        json!({"action":"template.save","expectedRevision":0,"entity":custom}),
        false,
    );
    st.run_command(json!({"action":"template.apply","projectId":"p","requestId":"use","scopeSessionId":"a","templateRevision":1,"templateId":"expert-team"}),false);
    assert_eq!(
        project_context(&st, "a")["failureReviewer"]["memberId"],
        prior["id"]
    );
    planner(&st, "b");
    let new_lead = activate(&st, "b");
    assert!(new_lead["failureReviewerId"].is_string());
    assert_ne!(new_lead["failureReviewerId"], prior["id"]);
    assert!(choose("b", "wrong-team", json!({"reviewerId":prior["id"]}), false).is_err());
    assert!(
        choose("a", "clear", json!({"reviewerId":null}), false).unwrap()["reviewerId"].is_null()
    );
    let next=st.run_command(json!({"action":"template.apply","requestId":"again","projectId":"p","scopeSessionId":"a","templateRevision":1,"templateId":"expert-team"}),false);
    assert_eq!(
        project_context(&st, "a")["failureReviewer"]["memberId"],
        next["members"][0]["id"]
    );
}

#[test]
fn concurrent_bus_messages_and_receipts_preserve_scope_and_cursors() {
    concurrent_bus_roundtrip(16);
}

#[test]
#[ignore = "manual load test: gated by correctness, not local wall time"]
fn stress_concurrent_bus_messages_and_receipts() {
    concurrent_bus_roundtrip(1000);
}

fn concurrent_bus_roundtrip(n: usize) {
    use std::{
        collections::HashSet,
        sync::{
            atomic::{AtomicBool, Ordering},
            Arc, Barrier,
        },
        thread,
        time::Instant,
    };
    // Exercise the actual Host read route. The generic Store helper intentionally
    // uses an immediate write transaction and would model a different workload.
    fn bus_read(st: &Store, command: Value) -> R<Value> {
        reader_snapshot::Query::user(req(&command, "action")?, false)
            .expect("user-visible bus query")
            .snapshot(&st.c, &st.s, &command)
    }
    let st = Arc::new(Store::new());
    planner(&st, "a");
    let owner = activate(&st, "a");
    planner(&st, "b");
    activate(&st, "b");
    for i in 0..4 {
        let session = format!("worker-session-{i}");
        Connection::open(&st.c)
            .unwrap()
            .execute(
                "INSERT INTO session_catalog VALUES(?1,?1,'p','[]',NULL,'1','1')",
                [&session],
            )
            .unwrap();
        Connection::open(&st.s)
            .unwrap()
            .execute("INSERT INTO sessions VALUES(?1,?1,NULL,'1')", [&session])
            .unwrap();
        st.save(
            &format!("worker-{i}"),
            "native",
            owner["id"].as_str(),
            Some(&session),
        );
    }
    let fetch = |st: &Store, scope: &str, after: i64, limit: i64| {
        bus_read(st, json!({"action":"bus.query","projectId":"p","scopeSessionId":scope,"afterSequence":after,"limit":limit})).unwrap()
    };
    for (key, value) in [
        ("limit", json!(0)),
        ("limit", json!(257)),
        ("afterSequence", json!(-1)),
        ("beforeSequence", json!(0)),
    ] {
        let mut cmd = json!({"action":"bus.query","projectId":"p","scopeSessionId":"a"});
        cmd[key] = value;
        assert!(bus_read(&st, cmd).is_err());
    }
    let first = fetch(&st, "a", 0, 256)["throughSequence"].as_i64().unwrap();
    let other = fetch(&st, "b", 0, 256);
    let gate = Arc::new(Barrier::new(6));
    let done = Arc::new(AtomicBool::new(false));
    let start = Instant::now();
    let mut writers = vec![];
    for worker in 0..4 {
        let (st, gate) = (st.clone(), gate.clone());
        writers.push(thread::spawn(move || {
            let mut times=vec![]; let mut sent=vec![];
            gate.wait();
            for i in 0..n {
                let id=format!("audit-{worker}-{i}");
                let text=if i%50==0 { "长数据🦀".repeat(5000)+&id } else {id.clone()};
                let who=format!("worker-{worker}");
                let cmd=json!({"action":"message.send","projectId":"p","sessionId":"a","runId":"plan",
                               "requestId":id,"to":[who],"type":"research.note","tags":["load"],"text":text});
                let t=Instant::now();
                let one=st.run_command(cmd.clone(),true);
                times.push(t.elapsed().as_micros());
                assert_eq!(one["deliveries"].as_array().unwrap().len(),1);
                assert_eq!(one["deliveries"][0]["to"],who);
                if i%4==0 {
                    let id=&one["deliveries"][0]["deliveryId"];
                    let ack=json!({"action":"message.ack","projectId":"p",
                                   "sessionId":format!("worker-session-{worker}"),"deliveryId":id});
                    st.run_command(ack.clone(),true);
                    st.run_command(ack,true);
                    let detail=bus_read(&st, json!({"action":"bus.detail","projectId":"p","scopeSessionId":"a","messageId":one["messageId"]})).unwrap();
                    assert_eq!(detail["deliveries"][0]["state"],"accepted");
                }
                if i%50==0 {
                    assert_eq!(st.run_command(cmd.clone(),true),one);
                    let mut changed=cmd; changed["text"]=json!("conflicting retry");
                    assert!(st.cmd(changed,true).is_err());
                    let detail=bus_read(&st, json!({"action":"bus.detail","projectId":"p","scopeSessionId":"a","messageId":one["messageId"]})).unwrap();
                    assert_eq!(detail["payload"]["text"],text);
                }
                sent.push((one["messageId"].as_str().unwrap().to_owned(),who));
            }
            (sent,times)
        }));
    }
    let (reader_st, reader_gate, reader_done) = (st.clone(), gate.clone(), done.clone());
    let reader = thread::spawn(move || {
        let mut cursor = first;
        let mut result = std::collections::HashMap::new();
        let mut pages = vec![];
        let mut acks = 0;
        reader_gate.wait();
        loop {
            let t = Instant::now();
            let page = fetch(&reader_st, "a", cursor, 25);
            pages.push(t.elapsed().as_micros());
            let events = page["events"].as_array().unwrap();
            for event in events {
                let seq = event["sequence"].as_i64().unwrap();
                assert_eq!(seq, cursor + 1);
                cursor = seq;
                if event["type"] == "message.acknowledged" {
                    acks += 1;
                }
                if event["type"] == "message.sent" {
                    let who = event["recipientIds"].as_array().unwrap();
                    assert_eq!(who.len(), 1);
                    assert!(event["payload"].get("text").is_none());
                    assert!(result
                        .insert(
                            event["messageId"].as_str().unwrap().to_owned(),
                            who[0].as_str().unwrap().to_owned()
                        )
                        .is_none());
                }
            }
            if events.is_empty() {
                if reader_done.load(Ordering::Acquire) {
                    let tail = fetch(&reader_st, "a", cursor, 1);
                    if tail["events"].as_array().unwrap().is_empty() {
                        break;
                    }
                }
                thread::sleep(std::time::Duration::from_millis(10));
            }
        }
        (result, cursor, pages, acks)
    });
    gate.wait();
    let mut write_times = vec![];
    let mut sent = std::collections::HashMap::new();
    let joined: Vec<_> = writers.into_iter().map(|w| w.join()).collect();
    done.store(true, Ordering::Release);
    for result in joined {
        let (ids, times) = result.unwrap();
        write_times.extend(times);
        for (id, who) in ids {
            assert!(sent.insert(id, who).is_none());
        }
    }
    let (displayed, last, mut reads, acks) = reader.join().unwrap();
    let live = start.elapsed();
    assert_eq!(sent.len(), n * 4);
    assert_eq!(displayed, sent);
    assert_eq!(acks, n.div_ceil(4) * 4);
    assert_eq!(fetch(&st, "b", 0, 256), other);
    let mut before = last + 1;
    let mut seen = HashSet::new();
    while before > first + 1 {
        let page=bus_read(&st, json!({"action":"bus.query","projectId":"p","scopeSessionId":"a","beforeSequence":before,"afterSequence":first,"limit":256})).unwrap();
        let events = page["events"].as_array().unwrap();
        assert!(!events.is_empty());
        for e in events {
            assert!(seen.insert(e["sequence"].as_i64().unwrap()));
        }
        before = events[0]["sequence"].as_i64().unwrap();
    }
    assert_eq!(seen.len() as i64, last - first);
    let reopened = Connection::open(&st.c).unwrap();
    assert_eq!(
        reopened
            .query_row(
                "SELECT count(*) FROM collab_message_contents WHERE text LIKE '%audit-%'",
                [],
                |r| r.get::<_, i64>(0)
            )
            .unwrap(),
        (n * 4) as i64
    );
    write_times.sort();
    reads.sort();
    let pct = |a: &[u128], p: usize| a[(a.len() - 1) * p / 100];
    println!(
        "AUDIT written={} bus_rows={} receipts={} elapsed_ms={} pages={} write_us[p50/p95/p99/max]={}/{}/{}/{} read_us[p50/p95/p99/max]={}/{}/{}/{}",
        sent.len(), last-first, acks, live.as_millis(), reads.len(),
        pct(&write_times,50), pct(&write_times,95), pct(&write_times,99), write_times.last().unwrap(),
        pct(&reads,50), pct(&reads,95), pct(&reads,99), reads.last().unwrap(),
    );
}
