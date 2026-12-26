use super::*;

fn setup() -> Store {
    let st = Store::new();
    st.save("lead", "native", None, Some("a"));
    st.save("reviewer", "native", Some("lead"), Some("b"));
    st.save("worker", "native", Some("lead"), None);
    st.fact(
        "a",
        1,
        "message.committed",
        "main",
        json!({"role":"user","messageId":"human","content":"原始要求：保留现有客户端兼容性。"}),
    );
    st.fact(
        "a",
        2,
        "run.started",
        "main",
        json!({"inputMessageId":"human","runtimeSnapshot":{"collaborationRole":"planner"}}),
    );
    st
}

fn route(st: &Store, revision: i64, enabled: bool) -> Value {
    st.cmd(json!({"action":"reviewRoute.save","projectId":"p","expectedRevision":revision,"entity":{"messageType":"protocol.change","reviewerId":"reviewer","enabled":enabled}}), false).unwrap()
}

fn submit(st: &Store, key: &str, kind: &str) -> Value {
    st.cmd(json!({"action":"message.send","projectId":"p","sessionId":"a","runId":"main","requestId":key,"to":["worker"],"type":kind,"text":"案一：保留兼容层"}),true).unwrap()
}

fn snapshot(st: &Store) -> Value {
    st.cmd(json!({"action":"project.snapshot","projectId":"p"}), false)
        .unwrap()
}

pub(super) fn isolated(st: &Store) -> Value {
    let job = st.cmd(json!({"action":"native.next"}), true).unwrap()["job"].clone();
    assert_eq!(job["dutyReadOnly"], true);
    assert_eq!(job["projectOpinion"], true);
    assert!(job.get("sessionId").is_none());
    assert_ne!(job["proposedSessionId"], "b");
    let s = job["proposedSessionId"].as_str().unwrap();
    Connection::open(&st.c)
        .unwrap()
        .execute(
            "INSERT INTO session_catalog VALUES(?,'Review','p','[]',NULL,'1','1')",
            [s],
        )
        .unwrap();
    Connection::open(&st.s)
        .unwrap()
        .execute("INSERT INTO sessions VALUES(?,'Review',NULL,'1')", [s])
        .unwrap();
    st.cmd(json!({"action":"native.bind","projectId":"p","taskId":job["taskId"],"attemptId":job["attemptId"],"sessionId":s,"runId":job["runId"]}),true).unwrap();
    st.fact(s,1,"run.started",job["runId"].as_str().unwrap(),json!({"inputMessageId":"input","runtimeSnapshot":{"projectAssignment":true,"dutyReadOnly":true,"projectOpinion":true}}));
    job
}

pub(super) fn finish(st: &Store, job: &Value, result: &str) {
    let (s, r) = (
        job["proposedSessionId"].as_str().unwrap(),
        job["runId"].as_str().unwrap(),
    );
    st.fact(
        s,
        2,
        "message.committed",
        r,
        json!({"role":"assistant","messageId":"report","content":result}),
    );
    st.fact(
        s,
        3,
        "run.settled",
        r,
        json!({"outcome":"completed","finalMessageId":"report"}),
    );
}

fn inbox(st: &Store, member: &str) -> Vec<Value> {
    transaction(&st.c, &st.s, |db| {
        Ok(
            mail::inbox(db, "p", &enabled_member(db, "p", member)?, &json!({}))?["deliveries"]
                .as_array()
                .unwrap()
                .clone(),
        )
    })
    .unwrap()
}

#[test]
fn optional_plan_opinion_has_fresh_context_original_request_and_durable_return() {
    let st = setup();
    let command = json!({"action":"task.opinion","projectId":"p","sessionId":"a","runId":"main","requestId":"new","reviewerId":"reviewer","proposal":"先迁移调用方","question":"可否回滚？"});
    let proposed = st.cmd(command.clone(), true).unwrap();
    assert_eq!(st.cmd(command.clone(), true).unwrap(), proposed);
    let mut self_review = command;
    self_review["requestId"] = json!("self");
    self_review["reviewerId"] = json!("lead");
    assert!(st.cmd(self_review, true).is_err());
    let job = isolated(&st);
    let prompt = job["title"].as_str().unwrap();
    for item in ["原始要求", "先迁移调用方", "可否回滚", "human"] {
        assert!(prompt.contains(item));
    }
    let fake = json!({"action":"task.settle","sessionId":"b","runId":"spoof","projectId":"p","taskId":job["taskId"],"attemptId":job["attemptId"],"outcome":"succeeded","result":"fake"});
    assert!(st.cmd(fake, true).is_err());
    finish(&st, &job, "需要核对兼容性测试");
    let snap = snapshot(&st);
    let review = snap["tasks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["id"] == proposed["id"])
        .unwrap();
    assert_eq!(review["attempts"][0]["result"], "需要核对兼容性测试");
    assert!(review["attempts"][0].get("review").is_none());
    assert_eq!(
        snap["members"]
            .as_array()
            .unwrap()
            .iter()
            .find(|m| m["id"] == "reviewer")
            .unwrap()["sessionId"],
        "b"
    );
    assert!(inbox(&st, "lead")
        .iter()
        .any(|m| m["resultRef"]["taskId"] == proposed["id"]));
}

#[test]
fn review_release_is_atomic_replay_safe_and_only_the_bound_run_can_approve() {
    let st = setup();
    route(&st, 0, true);
    let direct = submit(&st, "direct", "ordinary");
    assert_eq!(direct["status"], "received");
    let receipt = submit(&st, "gate", "protocol.change");
    assert_eq!(receipt["status"], "pending_review");
    assert!(receipt["deliveries"].as_array().unwrap().is_empty());
    assert_eq!(submit(&st, "gate", "protocol.change"), receipt);
    assert_eq!(inbox(&st, "worker").len(), 1);
    let job = isolated(&st);
    assert_eq!(job["taskId"], receipt["reviewTaskId"]);
    assert!(job["title"].as_str().unwrap().contains("原始要求"));
    finish(&st, &job, r#"{"decision":"pass","reason":"兼容性已覆盖"}"#);
    for _ in 0..2 {
        let snap = snapshot(&st);
        assert_eq!(snap["messageReviews"][0]["status"], "passed");
        assert_eq!(
            snap["messageReviews"][0]["reviewAttemptId"],
            job["attemptId"]
        );
        let delivered = inbox(&st, "worker");
        assert_eq!(delivered.len(), 2);
        let message = &delivered[1];
        assert_eq!(message["messageId"], receipt["messageId"]);
        assert_eq!(message["type"], "protocol.change");
        assert_eq!(message["text"], "案一：保留兼容层");
    }
}

#[test]
fn revise_invalid_timeout_and_route_changes_preserve_the_submission_without_delivery() {
    for (mode, expected) in [
        ("revise", "revise"),
        ("malformed", "invalidated"),
        ("expired", "invalidated"),
        ("changed", "invalidated"),
    ] {
        let st = setup();
        route(&st, 0, true);
        let receipt = submit(&st, "held", "protocol.change");
        let job = isolated(&st);
        if mode == "changed" {
            route(&st, 1, false);
        }
        if mode == "expired" {
            Connection::open(&st.c)
                .unwrap()
                .execute("UPDATE collab_message_reviews SET deadline=0", [])
                .unwrap();
        }
        let verdict = match mode {
            "malformed" => "okay",
            "revise" => r#"{"decision":"revise","reason":"Missing compatibility test"}"#,
            _ => r#"{"decision":"pass","reason":"late"}"#,
        };
        finish(&st, &job, verdict);
        let snap = snapshot(&st);
        assert_eq!(snap["messageReviews"][0]["messageId"], receipt["messageId"]);
        assert_eq!(snap["messageReviews"][0]["status"], expected);
        assert!(inbox(&st, "worker").is_empty());
        assert!(snap["events"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["type"] == "message.review.submitted"
                && e["payload"]["message"]["text"] == "案一：保留兼容层"));
    }
}

#[test]
fn pending_review_cannot_cross_recipient_reappointment() {
    let st = setup();
    route(&st, 0, true);
    let receipt = submit(&st, "before-reappointment", "protocol.change");
    let job = isolated(&st);
    let members = snapshot(&st)["members"].as_array().unwrap().clone();
    let mut worker = members.into_iter().find(|m| m["id"] == "worker").unwrap();
    st.run_command(json!({"action":"registry.save","expectedRevision":0,"entity":{"id":"pi","kind":"pi","name":"Pi","executable":"pi","enabled":false}}), false);
    worker["registrationId"] = json!("pi");
    st.cmd(
        json!({"action":"member.save","projectId":"p","entity":worker,"expectedRevision":1}),
        false,
    )
    .unwrap();
    worker["registrationId"] = json!("native");
    st.cmd(
        json!({"action":"member.save","projectId":"p","entity":worker,"expectedRevision":2}),
        false,
    )
    .unwrap();
    finish(&st, &job, r#"{"decision":"pass","reason":"late verdict"}"#);
    let row = &snapshot(&st)["messageReviews"][0];
    assert_eq!(row["messageId"], receipt["messageId"]);
    assert_eq!(row["status"], "invalidated");
    assert!(inbox(&st, "worker").is_empty());
}

#[test]
fn returning_a_catalog_session_does_not_reauthorize_its_old_held_message() {
    let st = setup();
    route(&st, 0, true);
    let receipt = submit(&st, "before-moving-author", "protocol.change");
    let job = isolated(&st);
    let catalog = Connection::open(&st.c).unwrap();
    catalog
        .execute(
            "UPDATE session_catalog SET project_id='other' WHERE session_id='a'",
            [],
        )
        .unwrap();
    catalog
        .execute(
            "UPDATE session_catalog SET project_id='p' WHERE session_id='a'",
            [],
        )
        .unwrap();
    let mut lead = snapshot(&st)["members"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["id"] == "lead")
        .unwrap()
        .clone();
    let revision = lead["revision"].clone();
    lead["sessionId"] = json!("a");
    lead["enabled"] = json!(true);
    st.cmd(
        json!({"action":"member.save","projectId":"p","entity":lead,"expectedRevision":revision}),
        false,
    )
    .unwrap();
    finish(&st, &job, r#"{"decision":"pass","reason":"late verdict"}"#);
    let row = &snapshot(&st)["messageReviews"][0];
    assert_eq!(row["messageId"], receipt["messageId"]);
    assert_eq!(row["status"], "invalidated");
    assert!(inbox(&st, "worker").is_empty());
}

#[test]
fn pending_review_rechecks_broadcast_subscription_and_original_reply_access() {
    for mode in ["broadcast", "subscription", "reply"] {
        let st = setup();
        route(&st, 0, true);
        let mut command = json!({"action":"message.send","projectId":"p","sessionId":"a","runId":"main","requestId":"held",
               "to":[],"type":"protocol.change","text":"Changing protocol","tags":["help"]});
        let mut original = Value::Null;
        match mode {
            "broadcast" => command["broadcast"] = json!(true),
            "subscription" => command["subscribers"] = json!(true),
            _ => {
                original = submit(&st, "original", "ordinary");
                command["to"] = json!(["worker"]);
                command["replyTo"] = original["messageId"].clone();
            }
        }
        let pending = st.cmd(command, true).unwrap();
        assert_eq!(pending["status"], "pending_review");
        let job = isolated(&st);
        if mode == "reply" {
            let db = Connection::open(&st.c).unwrap();
            db.execute(
                "INSERT INTO collab_withdrawals(project,delivery,reason) VALUES('p',?,'original withdrawn')",
                [original["deliveries"][0]["deliveryId"].as_str().unwrap()],
            )
            .unwrap();
        } else {
            let id = if mode == "broadcast" {
                "lead"
            } else {
                "worker"
            };
            let snap = snapshot(&st);
            let mut member = snap["members"]
                .as_array()
                .unwrap()
                .iter()
                .find(|m| m["id"] == id)
                .unwrap()
                .clone();
            let original_member = member.clone();
            if mode == "broadcast" {
                member["canBroadcast"] = json!(false);
            } else {
                member["subscriptions"] = json!([]);
            }
            st.cmd(json!({"action":"member.save","projectId":"p","entity":member,"expectedRevision":1}),false).unwrap();
            st.cmd(json!({"action":"member.save","projectId":"p","entity":original_member,"expectedRevision":2}),false).unwrap();
        }
        finish(
            &st,
            &job,
            r#"{"decision":"pass","reason":"Verified source"}"#,
        );
        assert_eq!(
            snapshot(&st)["messageReviews"][0]["status"],
            "invalidated",
            "{mode}"
        );
        assert!(inbox(&st, "worker")
            .iter()
            .all(|m| m["messageId"] != pending["messageId"]));
    }
}

#[test]
fn session_delete_tracks_only_the_dedicated_opinion_and_rejects_a_reused_context() {
    let st = setup();
    let task=st.cmd(json!({"action":"task.opinion","projectId":"p","sessionId":"a","runId":"main","requestId":"del-op","reviewerId":"reviewer","proposal":"Check isolation"}),true).unwrap();
    let db = Connection::open(&st.c).unwrap();
    let check = || check_session_delete(&db, &["a".to_owned()], &st.s);
    assert!(check().unwrap_err().contains(task["id"].as_str().unwrap()));
    let job = isolated(&st);
    let private = job["proposedSessionId"].as_str().unwrap();
    assert!(check()
        .unwrap_err()
        .contains(job["attemptId"].as_str().unwrap()));
    finish(&st, &job, "review");
    snapshot(&st);
    assert_eq!(check().unwrap(), vec![private]);
    let creation =
        session_delete::Creation::begin(&st.c, job["attemptId"].as_str().unwrap().to_owned())
            .unwrap();
    assert!(check().is_err());
    drop(creation);
    db.execute("DELETE FROM session_catalog WHERE session_id=?", [private])
        .unwrap();
    assert_eq!(check().unwrap(), vec![private]);
    st.fact(
        private,
        4,
        "run.started",
        "other",
        json!({"runtimeSnapshot":{"mode":"full"}}),
    );
    assert!(check().unwrap_err().contains(private));
    assert_eq!(
        db.query_row(
            "SELECT session FROM collab_members WHERE project='p' AND id='reviewer'",
            [],
            |r| r.get::<_, String>(0)
        )
        .unwrap(),
        "b"
    );
}

#[test]
fn revising_the_origin_invalidates_late_message_approval() {
    let st = setup();
    route(&st, 0, true);
    st.fact(
        "a",
        3,
        "run.settled",
        "main",
        json!({"outcome":"completed"}),
    );
    review_tests::accepted(&st, 4, "review", "current", "保留兼容层");
    let held = st.run_command(json!({"action":"message.send","projectId":"p","sessionId":"a","runId":"review","requestId":"held",
        "to":["worker"],"type":"protocol.change","text":"保留兼容层"}),true);
    let job = isolated(&st);
    review_tests::revise(&st, 4, "review", "current");
    finish(&st, &job, r#"{"decision":"pass","reason":"late"}"#);
    let snap = snapshot(&st);
    assert_eq!(snap["messageReviews"][0]["messageId"], held["messageId"]);
    assert_eq!(snap["messageReviews"][0]["status"], "invalidated");
    assert!(inbox(&st, "worker").is_empty());
}
