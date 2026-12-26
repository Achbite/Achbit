use super::*;

fn team() -> Store {
    let st = Store::new();
    st.fact(
        "a",
        1,
        "session.collaboration.updated",
        "",
        json!({"role":"planner"}),
    );
    st.run_command(
        json!({"action":"team.activate","projectId":"p","scopeSessionId":"a"}),
        false,
    );
    st.save("worker", "native", Some("coordinator-a"), Some("b"));
    st.save("critic", "native", Some("coordinator-a"), None);
    st
}

fn fixture() -> Store {
    let st = team();
    review_tests::accepted(&st, 2, "owner", "original", "只分析，不改代码");
    st
}

fn run(st: &Store, mut cmd: Value) -> R<Value> {
    cmd["sessionId"] = json!("a");
    cmd["projectId"] = json!("p");
    cmd["runId"] = json!("owner");
    st.cmd(cmd, true)
}

pub(super) fn answer(st: &Store, seq: i64, key: &str, text: &str, deferred: bool) {
    answer_on(st, "owner", seq, key, text, deferred);
}

fn answer_on(st: &Store, run: &str, seq: i64, key: &str, text: &str, deferred: bool) {
    let interaction = format!("question-{key}");
    st.fact("a",seq,"interaction.requested",run,json!({"interactionId":interaction,"kind":"question","prompt":"分析哪些文件？","mode":if deferred{"continue"}else{"wait"}}));
    let input = json!({"commandId":key,"messageId":key,"text":text});
    if deferred {
        let mut queued = input.clone();
        queued["interactionId"] = json!(interaction);
        st.fact("a", seq + 1, "input.queued", run, queued);
    } else {
        accept(st, seq + 1, &input);
    }
    st.fact(
        "a",
        seq + 2,
        "interaction.resolved",
        run,
        json!({"interactionId":interaction,"commandId":key,"response":text}),
    );
    if !deferred {
        commit(st, run, seq + 3, key, text);
    }
    Connection::open(&st.s).unwrap().execute(
        "INSERT INTO session_commands VALUES('a',?,?,?,?,'1')",
        params![key,json!({"type":"interaction.respond","sessionId":"a","runId":run,"interactionId":interaction,"commandId":key,"response":text}).to_string(),
            json!({"status":"accepted"}).to_string(),seq+if deferred{2}else{3}]).unwrap();
}

fn accept(st: &Store, seq: i64, input: &Value) {
    Connection::open(&st.s)
        .unwrap()
        .execute(
            "INSERT INTO session_events VALUES ('a',?1,?2,'input.accepted',NULL,NULL,?3,'1')",
            params![seq, format!("accepted-{seq}"), input.to_string()],
        )
        .unwrap();
}

fn commit(st: &Store, run: &str, seq: i64, key: &str, text: &str) {
    st.fact(
        "a",
        seq,
        "message.committed",
        run,
        json!({"role":"user","messageId":key,"content":text}),
    );
}

fn deliver(st: &Store, review: bool) -> Value {
    let mut cmd = json!({"action":"task.create","memberId":"worker","title":"检查并修复","requestId":"delegate"});
    if review {
        cmd["reviewerId"] = json!("critic");
    }
    let task = run(st, cmd).unwrap();
    let mut target = json!({"taskId":task["id"],"attemptId":task["attempts"][0]["id"],"sessionId":"b","projectId":"p","action":"task.claim"});
    st.run_command(target.clone(), true);
    target["action"] = json!("task.settle");
    target["outcome"] = json!("succeeded");
    target["result"] = json!("分析结果");
    st.run_command(target, true);
    json!({"action":"attempt.read","taskId":task["id"],"attemptId":task["attempts"][0]["id"]})
}

fn sign(receipt: &Value) -> Value {
    json!({"action":"task.review","taskId":receipt["task"]["id"],"attemptId":receipt["attempt"]["id"],
        "decisionId":receipt["attempt"]["review"]["decisionId"],"decision":"accept","note":"已核对","requestId":"sign"})
}

fn continuation(parent: &str) -> Value {
    json!({"inputMessageId":"original","runtimeSnapshot":{"collaborationRole":"planner"},
        "continuation":{"runId":parent,"providerRequestId":format!("request-{parent}"),"retryAt":0}})
}

fn failure(st: &Store, seq: i64, parent: &str) {
    let error = json!({"code":"provider_error","message":"Busy","diagnostics":{
        "source":"providerTransport","category":"provider","phase":"response","retryable":false,
        "causes":[],"providerError":{"code":"server_is_overloaded","retryDirective":"NO_MORE_RETRY"}}});
    st.fact("a",seq,"run.failure.recorded",parent,json!({"revision":seq-1,"phase":"response",
        "error":error,"providerRequestId":format!("request-{parent}"),"providerAttemptIds":["attempt"],
        "pendingCallIds":[],"toolRecordIds":[],"queuedMessageIds":[],"planRef":null}));
    st.fact(
        "a",
        seq + 1,
        "run.settled",
        parent,
        json!({"outcome":"failed","error":error}),
    );
}

fn resume(st: &Store, seq: i64, parent: &str, child: &str) {
    failure(st, seq, parent);
    st.fact("a", seq + 2, "run.started", child, continuation(parent));
}

#[test]
fn request_versions_assignment_resume_only_inherits_a_verified_human_instruction() {
    for (request, message, accepted, inherited) in [
        ("request-owner", "update", true, true),
        ("other", "update", true, false),
        ("request-owner", "original", true, false),
        ("request-owner", "update", false, false),
    ] {
        let st = team();
        accept(
            &st,
            2,
            &json!({"commandId":"wake","messageId":"original","text":"Review delivery"}),
        );
        st.fact(
            "a",
            3,
            "message.committed",
            "",
            json!({"role":"system","messageId":"original","content":"Review delivery"}),
        );
        st.fact(
            "a",
            4,
            "run.started",
            "owner",
            json!({"inputMessageId":"original",
            "runtimeSnapshot":{"collaborationRole":"planner","projectAssignment":true}}),
        );
        if accepted {
            accept(
                &st,
                5,
                &json!({"commandId":"new","messageId":"update","text":"只分析，不修改"}),
            );
        }
        commit(&st, "owner", 6, "update", "只分析，不修改");
        st.fact("a",7,"context.composed","owner",json!({"purpose":"agent","providerRequestId":request,
            "messages":[{"role":"user","contributionKind":"journalMessages","contributionId":format!("message:{message}")}]}));
        failure(&st, 8, "owner");
        let mut continued = continuation("owner");
        continued["runtimeSnapshot"]["projectAssignment"] = json!(true);
        st.fact("a", 10, "run.started", "retry", continued);
        let task = st.run_command(
            json!({"action":"task.create","sessionId":"a","runId":"retry","projectId":"p",
                "memberId":"worker","requestId":"resumed-job","title":"核验"}),
            true,
        );
        if inherited {
            assert_eq!(
                task["userRequest"],
                json!({"sessionId":"a","runId":"owner","messageId":"update"})
            );
        } else {
            assert!(
                task.get("userRequest").is_none(),
                "{request} {message} {accepted}"
            );
        }
    }
}

#[test]
fn request_versions_continuation_shows_order_status_for_a_saved_pointer() {
    let st = fixture();
    let inspect = deliver(&st, false);
    resume(&st, 5, "owner", "retry");
    let db = Connection::open(&st.c).unwrap();
    assert_eq!(
        db.execute(
            "UPDATE collab_tasks SET data=json_set(data,'$.userRequest.runId','retry') WHERE id=?",
            [inspect["taskId"].as_str().unwrap()]
        )
        .unwrap(),
        1
    );
    let dispatch = |mut cmd: Value| {
        cmd["sessionId"] = json!("a");
        cmd["projectId"] = json!("p");
        cmd["runId"] = json!("retry");
        st.run_command(cmd, true)
    };
    let read = dispatch(inspect.clone());
    assert_eq!(read["userRequest"]["source"]["runId"], "owner");
    assert_eq!(read["orderAcceptance"]["status"], "pending");
    assert_eq!(dispatch(sign(&read))["orderAcceptance"]["status"], "ready");
    let after = dispatch(inspect);
    assert_eq!(after["orderAcceptance"]["status"], "ready");
    assert_eq!(after["task"]["userRequest"]["runId"], "retry");
}

#[test]
fn request_versions_continuation_follows_only_steering_seen_by_the_failed_request() {
    for (request, purpose, expected) in [
        ("request-owner", "agent", "update"),
        ("another", "agent", "original"),
        ("request-owner", "approvalReview", "original"),
    ] {
        let st = fixture();
        accept(
            &st,
            5,
            &json!({"commandId":"new","messageId":"update","text":"独立需求"}),
        );
        commit(&st, "owner", 6, "update", "独立需求");
        st.fact("a",7,"context.composed","owner",json!({"purpose":purpose,
            "providerRequestId":request,"messages":[{"role":"user","contributionKind":"journalMessages",
                "contributionId":"message:update"}]}));
        resume(&st, 8, "owner", "retry");
        let task = st.run_command(
            json!({"action":"task.create","sessionId":"a","runId":"retry","projectId":"p",
                "memberId":"worker","requestId":"resumed-job","title":"核验"}),
            true,
        );
        assert_eq!(
            task["userRequest"],
            json!({"sessionId":"a","runId":"owner","messageId":expected})
        );
    }
}

#[test]
fn request_versions_continuation_requires_a_matching_failure_receipt() {
    for (failed, resumed) in [
        (None, "request-owner"),
        (Some(json!({})), "request-owner"),
        (Some(json!({"providerRequestId":"other"})), "request-owner"),
        (Some(json!({"providerRequestId":""})), ""),
        (Some(json!({"providerRequestId":"request-owner"})), ""),
    ] {
        let st = fixture();
        if let Some(failure) = failed {
            st.fact("a", 5, "run.failure.recorded", "owner", failure);
        }
        st.fact("a", 6, "run.settled", "owner", json!({"outcome":"failed"}));
        let mut payload = continuation("owner");
        payload["continuation"]["providerRequestId"] = json!(resumed);
        st.fact("a", 7, "run.started", "retry", payload);
        let origin = transaction(&st.c, &st.s, |db| {
            review::session_request(db, "p", "a", "retry")
        })
        .unwrap();
        assert_eq!(origin, None);
    }
}

#[test]
fn request_versions_continuation_keeps_original_answers_and_signed_order() {
    let st = fixture();
    answer(&st, 5, "scope", "只看 Rust", false);
    let mut inspect = deliver(&st, false);
    let before = run(&st, inspect.clone()).unwrap();
    let signed = run(&st, sign(&before)).unwrap();
    resume(&st, 9, "owner", "retry");
    answer_on(&st, "retry", 12, "later", "另一轮的答复", false);
    resume(&st, 16, "retry", "again");

    for run in ["retry", "again"] {
        let request = transaction(&st.c, &st.s, |db| {
            let origin = review::session_request(db, "p", "a", run)?.unwrap();
            let saved = json!({"sessionId":"a","runId":run,"messageId":"original"});
            let persisted = review::evidence(db, "p", &saved)?.unwrap();
            assert_eq!(persisted.for_owner(), before["userRequest"]);
            Ok(review::evidence(db, "p", &origin)?.unwrap().for_owner())
        })
        .unwrap();
        assert_eq!(request, before["userRequest"]);
        assert_eq!(request["supplements"].as_array().unwrap().len(), 1);
        assert_eq!(request["supplements"][0]["messageId"], "scope");
    }
    let published = st.run_command(
        json!({"action":"project.accept","sessionId":"a","projectId":"p","runId":"again","requestId":"publish"}),
        true,
    );
    assert_eq!(published["accepted"], true);
    inspect["sessionId"] = json!("a");
    inspect["projectId"] = json!("p");
    inspect["runId"] = json!("again");
    assert_eq!(
        st.run_command(inspect, true)["attempt"]["review"],
        signed["attempts"][0]["review"]
    );
}

#[test]
fn request_versions_continuation_rejects_unverified_links() {
    let st = fixture();
    resume(&st, 6, "owner", "retry");
    st.fact(
        "b",
        1,
        "run.started",
        "foreign",
        json!({"inputMessageId":"original"}),
    );
    st.fact(
        "b",
        2,
        "run.settled",
        "foreign",
        json!({"outcome":"failed"}),
    );
    let db = Connection::open(&st.s).unwrap();
    let replace = |seq: i64, payload: &Value| {
        db.execute(
            "UPDATE session_events SET payload_json=? WHERE session_id='a' AND sequence=?",
            params![payload.to_string(), seq],
        )
        .unwrap();
    };
    let check = |payload: Value| {
        replace(8, &payload);
        let origin = transaction(&st.c, &st.s, |db| {
            let saved = json!({"sessionId":"a","runId":"retry","messageId":"original"});
            assert!(review::evidence(db, "p", &saved)?.is_none(), "{payload}");
            review::session_request(db, "p", "a", "retry")
        })
        .unwrap();
        assert_eq!(origin, None, "{payload}");
    };
    check(continuation("missing"));
    check(continuation("foreign"));
    check(continuation("retry"));
    check(json!({"inputMessageId":"original","continuation":{}}));
    replace(7, &json!({"outcome":"completed"}));
    check(continuation("owner"));
    replace(7, &json!({"outcome":"failed"}));
    replace(4, &json!({"inputMessageId":"different"}));
    check(continuation("owner"));
    replace(4, &json!({"inputMessageId":"original"}));
    st.fact(
        "a",
        5,
        "run.failure.recorded",
        "owner",
        json!({"providerRequestId":"conflict"}),
    );
    check(continuation("owner"));
    db.execute(
        "DELETE FROM session_events WHERE session_id='a' AND sequence=5",
        [],
    )
    .unwrap();
    st.fact(
        "a",
        9,
        "run.started",
        "owner",
        json!({"inputMessageId":"original"}),
    );
    check(continuation("owner"));
}

#[test]
fn request_versions_commit_only_bound_answers_and_keep_the_same_origin() {
    let st = fixture();
    let inspect = deliver(&st, false);
    answer(&st, 5, "first", "只看 Rust", false);
    answer(&st, 9, "second", "再看 TypeScript", true);
    let before = run(&st, inspect.clone()).unwrap()["userRequest"].clone();
    assert_eq!(before["supplements"].as_array().map(Vec::len), Some(1));
    assert_eq!(before["supplements"][0]["messageId"], "first");
    assert_eq!(before["supplements"][0]["text"], "只看 Rust");
    assert_eq!(before["text"], "只分析，不改代码");
    accept(
        &st,
        12,
        &json!({"commandId":"second","messageId":"second","text":"再看 TypeScript"}),
    );
    assert_eq!(run(&st, inspect.clone()).unwrap()["userRequest"], before);
    commit(&st, "owner", 13, "second", "再看 TypeScript");
    st.fact(
        "a",
        14,
        "context.composed",
        "owner",
        json!({"purpose":"agent","messages":[{"role":"user",
        "contributionKind":"journalMessages","contributionId":"message:second"}]}),
    );
    let after = run(&st, inspect.clone()).unwrap()["userRequest"].clone();
    assert_eq!(after["source"], before["source"]);
    assert_ne!(after["version"], before["version"]);
    assert_eq!(after["supplements"][1]["sequence"], 13);
    assert_eq!(after["supplements"][1]["prompt"], "分析哪些文件？");
    let another=run(&st,json!({"action":"task.create","memberId":"worker","title":"继续分析","requestId":"second-job"})).unwrap();
    assert_eq!(another["userRequest"], after["source"]);
    accept(
        &st,
        15,
        &json!({"commandId":"ordinary","messageId":"ordinary","text":"无关消息"}),
    );
    commit(&st, "owner", 16, "ordinary", "无关消息");
    st.fact(
        "a",
        17,
        "approval.resolved",
        "owner",
        json!({"decision":"allow"}),
    );
    assert_eq!(run(&st, inspect).unwrap()["userRequest"], after);
}

#[test]
fn request_versions_invalidate_an_old_inspection_and_freeze_published_decisions() {
    let st = fixture();
    let inspect = deliver(&st, false);
    let first = run(&st, inspect.clone()).unwrap();
    answer(&st, 5, "later", "范围缩小", false);
    assert!(run(&st, sign(&first)).is_err());
    let current = run(&st, inspect).unwrap();
    assert_ne!(
        first["userRequest"]["version"],
        current["userRequest"]["version"]
    );
    assert_ne!(
        first["attempt"]["review"]["decisionId"],
        current["attempt"]["review"]["decisionId"]
    );
    assert!(run(&st, sign(&first)).is_err());
    let signed = run(&st, sign(&current)).unwrap();
    let basis = &signed["attempts"][0]["review"]["reviewBasis"];
    assert_eq!(basis["version"], current["userRequest"]["version"]);
    assert_eq!(basis["messageIds"], json!(["original", "later"]));
    assert!(!basis.to_string().contains("范围缩小"));
    let publish = |key| run(&st, json!({"action":"project.accept","requestId":key})).unwrap();
    let accepted = publish("published");
    assert_eq!(accepted["accepted"], true);
    answer(&st, 9, "after", "历史决定不改", false);
    assert_eq!(publish("replay"), accepted);
    assert_eq!(run(&st, sign(&current)).unwrap(), signed);
}

#[test]
fn request_versions_recheck_independent_review_and_message_release() {
    for message in [false, true] {
        let st = fixture();
        answer(&st, 5, "scope", "范围 A", false);
        let mut inspect = Value::Null;
        if message {
            st.run_command(json!({"action":"reviewRoute.save","scopeSessionId":"a","projectId":"p","expectedRevision":0,
                "entity":{"messageType":"proposal","reviewerId":"critic","enabled":true}}),false);
            run(&st,json!({"action":"message.send","type":"proposal","to":["worker"],"text":"修改 A","requestId":"send"})).unwrap();
        } else {
            inspect = deliver(&st, true);
        }
        let job = opinion_tests::isolated(&st);
        let material: Value =
            serde_json::from_str(job["title"].as_str().unwrap().lines().last().unwrap()).unwrap();
        assert_eq!(
            material["originalUserRequest"]["supplements"][0]["text"],
            "范围 A"
        );
        answer(&st, 9, "narrow", "不再需要 A", false);
        opinion_tests::finish(&st, &job, r#"{"decision":"pass","reason":"已检查"}"#);
        let snap = st.run_command(
            json!({"action":"project.snapshot","projectId":"p","scopeSessionId":"a"}),
            false,
        );
        if message {
            assert_eq!(snap["messageReviews"][0]["status"], "invalidated");
        } else {
            let view = run(&st, inspect).unwrap();
            assert_eq!(view["attempt"]["review"]["opinionStatus"], "blocked");
            assert!(run(&st, sign(&view)).is_err());
        }
    }
}

#[test]
fn request_versions_recheck_a_completed_independent_opinion_after_reopening() {
    let st = fixture();
    answer(&st, 5, "before", "范围 A", false);
    let inspect = deliver(&st, true);
    let job = opinion_tests::isolated(&st);
    opinion_tests::finish(&st, &job, "已核实 A");
    st.run_command(json!({"action":"project.snapshot","projectId":"p"}), false);
    let first = run(&st, inspect.clone()).unwrap();
    let review = &first["attempt"]["review"];
    assert_eq!(review["opinionStatus"], "ready");
    assert_eq!(
        review["opinionBasis"]["version"],
        first["userRequest"]["version"]
    );
    answer(&st, 9, "after", "范围 B", false);
    let latest = run(&st, inspect).unwrap();
    assert_ne!(
        latest["userRequest"]["version"],
        review["opinionBasis"]["version"]
    );
    assert!(run(&st, sign(&latest)).is_err());
}

#[test]
fn request_versions_do_not_promote_an_unversioned_inspection_or_signature() {
    let st = fixture();
    let inspect = deliver(&st, false);
    let read = run(&st, inspect.clone()).unwrap();
    let remove = || {
        Connection::open(&st.c).unwrap().execute(
        "UPDATE collab_attempts SET data=json_remove(data,'$.review.inspectionBasis','$.review.reviewBasis') WHERE id=?",
        [read["attempt"]["id"].as_str().unwrap()]).unwrap()
    };
    assert_eq!(remove(), 1);
    assert!(run(&st, sign(&read)).is_err());
    let current = run(&st, inspect).unwrap();
    run(&st, sign(&current)).unwrap();
    assert_eq!(remove(), 1);
    assert_eq!(
        run(&st, json!({"action":"project.accept","requestId":"legacy"})).unwrap()["accepted"],
        false
    );
}

#[test]
fn request_versions_missing_version_cannot_authorize_takeover_after_retraction() {
    let st = fixture();
    let inspect = deliver(&st, false);
    let read = run(&st, inspect).unwrap();
    review_tests::revise(&st, 2, "owner", "original");
    Connection::open(&st.c).unwrap().execute(
        "UPDATE collab_attempts SET data=json_remove(data,'$.review.reviewBasis.version') WHERE id=?",
        [read["attempt"]["id"].as_str().unwrap()]).unwrap();
    let mut manual = sign(&read);
    manual["projectId"] = json!("p");
    manual["sessionId"] = json!("a");
    manual["runId"] = json!("owner");
    assert!(st.cmd(manual, false).is_err());
}

#[test]
fn request_versions_reject_foreign_or_conflicting_answers() {
    let st = fixture();
    let inspect = deliver(&st, false);
    let read = || run(&st, inspect.clone()).unwrap()["userRequest"].clone();
    let initial = read();
    answer(&st, 5, "choice", "rust", false);
    let db = Connection::open(&st.s).unwrap();
    db.execute("UPDATE session_events SET payload_json=json_set(payload_json,'$.options',json(?1)) WHERE session_id='a' AND sequence=5",
        [r#"[{"id":"rust","label":"只查 Rust"}]"#]).unwrap();
    let valid = read();
    assert_eq!(valid["supplements"][0]["text"], "rust");
    assert_eq!(valid["supplements"][0]["optionLabel"], "只查 Rust");
    let set = |status: &str, run_id: &str, response: &str| {
        db.execute("UPDATE session_commands SET reply_json=json_set(reply_json,'$.status',?),command_json=json_set(command_json,'$.runId',?,'$.response',?) WHERE command_id='choice'",[status,run_id,response]).unwrap()
    };
    for (status, run_id, response) in [
        ("rejected", "owner", "rust"),
        ("accepted", "elsewhere", "rust"),
        ("accepted", "owner", "other"),
    ] {
        assert_eq!(set(status, run_id, response), 1);
        assert_eq!(read(), initial);
        set("accepted", "owner", "rust");
        assert_eq!(read(), valid);
    }
    st.fact(
        "a",
        9,
        "conversation.revised",
        "",
        json!({"fromSequence":5,"throughSequence":8}),
    );
    assert_eq!(read(), initial);
}

#[test]
fn request_versions_preserve_the_signature_but_require_new_evidence_for_publication() {
    let st = fixture();
    let inspect = deliver(&st, false);
    let view = run(&st, inspect.clone()).unwrap();
    let signed = run(&st, sign(&view)).unwrap();
    answer(&st, 5, "later", "另有要求", false);
    assert_eq!(
        run(
            &st,
            json!({"action":"project.accept","requestId":"publish"})
        )
        .unwrap()["accepted"],
        false
    );
    assert_eq!(
        run(&st, inspect).unwrap()["attempt"]["review"],
        signed["attempts"][0]["review"]
    );
}
