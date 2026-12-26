use super::*;

fn fixture() -> Store {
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
    let interaction = format!("question-{key}");
    st.fact("a",seq,"interaction.requested","owner",json!({"interactionId":interaction,"kind":"question","prompt":"分析哪些文件？","mode":if deferred{"continue"}else{"wait"}}));
    let input = json!({"commandId":key,"messageId":key,"text":text});
    if deferred {
        let mut queued = input.clone();
        queued["interactionId"] = json!(interaction);
        st.fact("a", seq + 1, "input.queued", "owner", queued);
    } else {
        accept(st, seq + 1, &input);
    }
    st.fact(
        "a",
        seq + 2,
        "interaction.resolved",
        "owner",
        json!({"interactionId":interaction,"commandId":key,"response":text}),
    );
    if !deferred {
        commit(st, seq + 3, key, text);
    }
    Connection::open(&st.s).unwrap().execute(
        "INSERT INTO session_commands VALUES('a',?,?,?,?,'1')",
        params![key,json!({"type":"interaction.respond","sessionId":"a","runId":"owner","interactionId":interaction,"commandId":key,"response":text}).to_string(),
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

fn commit(st: &Store, seq: i64, key: &str, text: &str) {
    st.fact(
        "a",
        seq,
        "message.committed",
        "owner",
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
    commit(&st, 13, "second", "再看 TypeScript");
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
    commit(&st, 16, "ordinary", "无关消息");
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
