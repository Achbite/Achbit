use super::*;

#[test]
fn project_names_route_to_unique_eligible_recipients_in_one_transaction() {
    let st = Store::new();
    st.save("lead", "native", None, Some("a"));
    let register = |key: &str, display: &str, manager: Option<&str>| {
        let mut member = st.save(key, "native", manager, None);
        member["name"] = json!(display);
        st.cmd(
            json!({"action":"member.save","projectId":"p","expectedRevision":1,"entity":member}),
            false,
        )
        .unwrap()
    };
    register("w1", "数据 / 开发", Some("lead"));
    register("w2", "审查", Some("lead"));
    register("unrelated", "数据 / 开发", None);
    let send = json!({"action":"message.send","projectId":"p","sessionId":"a","requestId":"names","type":"evidence","tags":["csv"],
        "text":"data","to":["数据 / 开发","w1","审查"]});
    let receipt = st.cmd(send.clone(), true).unwrap();
    assert_eq!(receipt["deliveries"].as_array().unwrap().len(), 2);
    assert_eq!(st.cmd(send.clone(), true).unwrap(), receipt);
    let inbox = |member: &str| {
        transaction(&st.c, &st.s, |db| {
            mail::inbox(db, "p", &enabled_member(db, "p", member)?, &json!({}))
        })
        .unwrap()
    };
    for member in ["w1", "w2"] {
        let mail = &inbox(member)["deliveries"][0];
        assert_eq!(mail["messageId"], receipt["messageId"]);
        assert_eq!(mail["type"], "evidence");
        assert_eq!(mail["tags"], json!(["csv"]));
    }
    let job = st.cmd(json!({"action":"task.create","projectId":"p","sessionId":"a","requestId":"named-job","member":"数据 / 开发","title":"inspect"}),true).unwrap();
    assert_eq!(job["memberId"], "w1");
    let duplicate = register("w3", "审查", Some("lead"));
    let mut ambiguous = send.clone();
    ambiguous["requestId"] = json!("new");
    assert!(st
        .cmd(ambiguous.clone(), true)
        .unwrap_err()
        .to_string()
        .contains("Ambiguous"));
    assert_eq!(inbox("w1")["deliveries"].as_array().unwrap().len(), 1);
    let mut disabled = duplicate;
    disabled["enabled"] = json!(false);
    st.cmd(json!({"action":"member.save","projectId":"p","expectedRevision":disabled["revision"],"entity":disabled}),false).unwrap();
    assert!(st.cmd(ambiguous, true).is_ok());
}

fn finish(st: &Store, task: &Value) {
    let attempt = &task["attempts"][0];
    let target =
        json!({"projectId":"p","sessionId":"b","taskId":task["id"],"attemptId":attempt["id"]});
    let mut claim = target.clone();
    claim["action"] = json!("task.claim");
    st.cmd(claim, true).unwrap();
    let mut settle = target;
    settle["action"] = json!("task.settle");
    settle["outcome"] = json!("succeeded");
    settle["result"] = json!("worker evidence");
    st.cmd(settle, true).unwrap();
}

#[test]
fn coordinator_decides_only_after_inspection_and_revision_reuses_original_user_request() {
    let st = Store::new();
    st.save("manager", "native", None, Some("a"));
    st.save("worker", "native", Some("manager"), Some("b"));
    st.fact(
        "a",
        1,
        "message.committed",
        "",
        json!({"messageId":"human","role":"user","content":"User requires the original CSV"}),
    );
    st.fact(
        "a",
        2,
        "run.started",
        "coordinating",
        json!({"inputMessageId":"human","runtimeSnapshot":{}}),
    );
    let task = st.cmd(json!({"action":"task.create","projectId":"p","sessionId":"a","runId":"coordinating","memberId":"worker",
        "requestId":"q","title":"Analyze data","userRequest":{"text":"forged"}}),true).unwrap();
    assert_eq!(task["userRequest"]["messageId"], "human");
    finish(&st, &task);
    let inspect = json!({"action":"attempt.read","projectId":"p","taskId":task["id"],"attemptId":task["attempts"][0]["id"],"sessionId":"a","runId":"coordinating"});
    let original = st.cmd(inspect.clone(), false).unwrap()["attempt"].clone();
    assert_eq!(original["review"]["ownerId"], "manager");
    assert!(original["review"]["wakeTaskId"].is_null());
    let decision = json!({"action":"task.review","projectId":"p","sessionId":"a","runId":"coordinating","requestId":"return",
        "taskId":task["id"],"attemptId":original["id"],"decisionId":original["review"]["decisionId"],"decision":"revise","note":"Attach raw CSV"});
    assert!(st.cmd(decision.clone(), true).is_err());
    let mut self_read = inspect.clone();
    self_read["sessionId"] = json!("b");
    assert!(st.cmd(self_read, true).unwrap()["attempt"]["review"]["inspectedBy"].is_null());
    let mut self_decide = decision.clone();
    self_decide["sessionId"] = json!("b");
    assert!(st.cmd(self_decide, true).is_err());
    let received = st.cmd(inspect.clone(), true).unwrap();
    assert_eq!(
        received["userRequest"]["text"],
        "User requires the original CSV"
    );
    assert_eq!(received["attempt"]["review"]["inspectedBy"], "manager");
    let receipt = st.cmd(decision.clone(), true).unwrap();
    assert_eq!(receipt["attempts"][0]["review"]["decidedBy"], "manager");
    assert_eq!(st.cmd(decision.clone(), true).unwrap(), receipt);
    let retry = st.cmd(json!({"action":"task.retry","projectId":"p","sessionId":"a","runId":"coordinating","requestId":"revision",
        "taskId":task["id"],"attemptId":original["id"]}),true).unwrap();
    let new = retry["attempts"].as_array().unwrap().last().unwrap();
    assert_eq!(new["revisionOf"], original["id"]);
    assert_eq!(new["revisionDecisionId"], original["review"]["decisionId"]);
    assert!(work::assignment(&retry, new)
        .unwrap()
        .contains("Attach raw CSV"));
    let mut stale = decision;
    stale["requestId"] = json!("stale");
    assert!(st.cmd(stale, true).is_err());
    assert_eq!(
        st.cmd(inspect, false).unwrap()["attempt"]["result"],
        "worker evidence"
    );
}

#[test]
fn idle_coordinator_gets_one_wake_for_two_deliveries_and_no_recursive_review() {
    let st = Store::new();
    st.save("manager", "native", None, Some("a"));
    st.save("worker", "native", Some("manager"), Some("b"));
    let dispatch = |k: &str| {
        st.cmd(json!({"action":"task.create","projectId":"p","requestId":k,"memberId":"worker","title":k}),false).unwrap()
    };
    let one = dispatch("one");
    let two = dispatch("two");
    finish(&st, &one);
    finish(&st, &two);
    let snap = json!({"action":"project.snapshot","projectId":"p"});
    let snapshot = st.cmd(snap.clone(), false).unwrap();
    assert_eq!(snapshot["tasks"].as_array().unwrap().len(), 3);
    let wake = &snapshot["tasks"][2];
    for task in &snapshot["tasks"].as_array().unwrap()[..2] {
        assert_eq!(task["attempts"][0]["review"]["wakeTaskId"], wake["id"]);
    }
    let attempt = wake["attempts"][0]["id"].clone();
    let address = json!({"action":"task.claim","projectId":"p","taskId":wake["id"],"attemptId":attempt,"sessionId":"a"});
    st.cmd(address.clone(), true).unwrap();
    let mut done = address;
    done["action"] = json!("task.settle");
    done["outcome"] = json!("succeeded");
    done["result"] = json!("Human decision requested");
    let last = st.cmd(done, true).unwrap();
    assert!(last["attempts"][0].get("review").is_none());
    assert_eq!(
        st.cmd(snap.clone(), false).unwrap()["tasks"]
            .as_array()
            .unwrap()
            .len(),
        3
    );
    assert_eq!(
        st.cmd(snap.clone(), false).unwrap(),
        st.cmd(snap, false).unwrap()
    );
}

#[test]
fn legacy_continuations_and_saved_references_cannot_turn_a_project_input_into_a_user_request() {
    let st = Store::new();
    st.save("lead", "native", None, Some("a"));
    st.save("worker", "native", Some("lead"), Some("b"));
    st.fact(
        "a",
        1,
        "message.committed",
        "",
        json!({"role":"user","messageId":"input","content":"Legacy project notification"}),
    );
    st.fact(
        "a",
        2,
        "run.started",
        "project",
        json!({"inputMessageId":"input","runtimeSnapshot":{"projectAssignment":true}}),
    );
    st.fact(
        "a",
        3,
        "run.settled",
        "project",
        json!({"outcome":"failed"}),
    );
    st.fact("a", 4, "run.started", "resumed", json!({"inputMessageId":"input","continuation":{"runId":"project"},"runtimeSnapshot":{"collaborationRole":"planner"}}));
    st.fact(
        "b",
        1,
        "message.committed",
        "",
        json!({"role":"user","messageId":"input","content":"Actual user request"}),
    );
    st.fact(
        "b",
        2,
        "run.started",
        "direct",
        json!({"inputMessageId":"input","runtimeSnapshot":{}}),
    );
    st.fact(
        "b",
        3,
        "run.settled",
        "direct",
        json!({"outcome":"completed"}),
    );
    let dispatched = st.cmd(json!({"action":"task.create","projectId":"p","sessionId":"a","runId":"resumed","requestId":"send","memberId":"worker","title":"Check data"}),true).unwrap();
    assert!(dispatched.get("userRequest").is_none());
    let job = st.cmd(json!({"action":"native.next"}), true).unwrap()["job"].clone();
    st.cmd(json!({"action":"native.bind","projectId":"p","sessionId":"b","runId":job["runId"],"taskId":job["taskId"],"attemptId":job["attemptId"]}), true).unwrap();
    let bad = json!({"sessionId":"a","runId":"resumed","messageId":"input"});
    transaction(&st.c,&st.s,|db| {
        // Reproduce a task written before the origin guard for continued runs.
        db.execute("UPDATE collab_tasks SET data=json_set(data,'$.userRequest',json(?)) WHERE project=? AND id=?",
            params![bad.to_string(),"p",id(&dispatched,"id")?])?;
        assert!(review::request_text(db,"p",&bad)?.is_none());
        assert!(review::session_request(db,"p","b",id(&job,"runId")?)?.is_none());
        let human = review::session_request(db,"p","b","direct")?.unwrap();
        assert_eq!(review::request_text(db,"p",&human)?.as_deref(),Some("Actual user request"));
        Ok(())
    }).unwrap();
}

#[test]
fn review_wake_only_inherits_a_shared_original_request_for_plan_opinions() {
    for source in ["same", "different", "missing"] {
        let st = Store::new();
        st.save("manager", "native", None, Some("a"));
        st.save("worker", "native", Some("manager"), Some("b"));
        st.save("reviewer", "native", Some("manager"), None);
        st.run_command(json!({"action":"registry.save","expectedRevision":0,"entity":{"id":"pi","kind":"pi","name":"Pi","executable":"pi","enabled":false}}), false);
        st.save("pi", "pi", Some("manager"), None);
        st.fact(
            "a",
            1,
            "message.committed",
            "",
            json!({"role":"user","messageId":"human","content":"Verify the raw data"}),
        );
        st.fact(
            "a",
            2,
            "run.started",
            "direct",
            json!({"inputMessageId":"human","runtimeSnapshot":{"collaborationRole":"planner"}}),
        );
        let context = st
            .cmd(
                json!({"action":"project.context","sessionId":"a","runId":"direct"}),
                true,
            )
            .unwrap();
        assert_eq!(context["opinionReviewerIds"], json!(["reviewer", "worker"]));
        let first = json!({"action":"task.create","requestId":"first","projectId":"p","memberId":"worker","sessionId":"a","runId":"direct","title":"Verify A"});
        let one = st.cmd(first.clone(), true).unwrap();
        let mut second = first;
        second["requestId"] = json!("second");
        second["title"] = json!("Verify B");
        let two = match source {
            "same" => st.cmd(second, true).unwrap(),
            "different" => {
                st.cmd(json!({"action":"task.create","requestId":"second","projectId":"p","memberId":"worker","title":"Different manual request"}), false).unwrap()
            }
            _ => {
                second.as_object_mut().unwrap().remove("runId");
                st.cmd(second, true).unwrap()
            }
        };
        st.fact(
            "a",
            3,
            "run.settled",
            "direct",
            json!({"outcome":"completed"}),
        );
        finish(&st, &one);
        finish(&st, &two);
        let wake = st.cmd(json!({"action":"native.next"}), true).unwrap()["job"].clone();
        st.cmd(json!({"action":"native.bind","projectId":"p","sessionId":"a","runId":wake["runId"],"taskId":wake["taskId"],"attemptId":wake["attemptId"]}), true).unwrap();
        let run = wake["runId"].as_str().unwrap();
        st.fact("a", 4, "message.committed", run, json!({"role":"user","messageId":"legacy-synthetic","content":"Review delivered project work"}));
        st.fact("a", 5, "run.started", run, json!({"inputMessageId":"legacy-synthetic","runtimeSnapshot":{"collaborationRole":"planner","projectAssignment":true}}));
        let request = json!({"action":"task.opinion","projectId":"p","sessionId":"a","runId":run,"requestId":"plan","reviewerId":"reviewer","proposal":"Compare the data"});
        let result = st.cmd(request.clone(), true);
        if source == "same" {
            assert_eq!(result.unwrap()["userRequest"], one["userRequest"]);
        } else {
            assert!(result
                .unwrap_err()
                .to_string()
                .contains("Original project request is unavailable"));
            let mut scoped = request;
            scoped["requestId"] = json!("delivery");
            scoped["taskId"] = one["id"].clone();
            scoped["attemptId"] = one["attempts"][0]["id"].clone();
            assert_eq!(
                st.cmd(scoped, true).unwrap()["userRequest"],
                one["userRequest"]
            );
        }
    }
}

#[test]
fn cold_recovery_rearms_failed_review_once_and_keeps_second_failure_with_supervision() {
    let st = Store::new();
    st.save("manager", "native", None, Some("a"));
    st.save("worker", "native", Some("manager"), Some("b"));
    let delivery=st.cmd(json!({"action":"task.create","projectId":"p","requestId":"review-recovery","memberId":"worker","title":"original request"}),false).unwrap();
    finish(&st, &delivery);
    let next = || st.cmd(json!({"action":"native.next"}), true).unwrap()["job"].clone();
    let first = next();
    let fail = |job: &Value, text: &str| {
        st.cmd(json!({"action":"native.fail","projectId":"p","taskId":job["taskId"],"attemptId":job["attemptId"],"result":text}),true).unwrap()
    };
    fail(&first, "first review transport failed");
    let snapshot = || {
        st.cmd(json!({"action":"project.snapshot","projectId":"p"}), false)
            .unwrap()
    };
    let entry = || {
        snapshot()["tasks"]
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["id"] == delivery["id"])
            .unwrap()["attempts"][0]
            .clone()
    };
    let before = entry();
    assert_eq!(before["review"]["wakeTaskId"], first["taskId"]);
    assert!(next().is_null());
    let recover = || st.cmd(json!({"action":"native.recover"}), true).unwrap();
    recover();
    recover();
    let second = next();
    let after = entry();
    assert_ne!(second["taskId"], first["taskId"]);
    assert_eq!(
        after["review"]["decisionId"],
        before["review"]["decisionId"]
    );
    assert_eq!(after["id"], before["id"]);
    assert_eq!(after["review"]["wakeTaskId"], second["taskId"]);
    assert_eq!(
        after["review"]["recovery"],
        json!({"failedWakeTaskId":first["taskId"],"failedWakeAttemptId":first["attemptId"],"reason":"first review transport failed"})
    );
    let inbox = st
        .cmd(
            json!({"action":"message.recv","projectId":"p","sessionId":"a"}),
            true,
        )
        .unwrap();
    assert!(inbox["deliveries"]
        .as_array()
        .unwrap()
        .iter()
        .any(|m| m["resultRef"]["attemptId"] == before["id"]));
    let failed = fail(&second, "review failed after recovery");
    assert_eq!(failed["attempts"][0]["supervision"]["status"], "human");
    recover();
    assert!(next().is_null());
    let snap = snapshot();
    assert_eq!(
        snap["tasks"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|t| t["reviewWake"] == true)
            .count(),
        2
    );
    assert_eq!(
        snap["events"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|e| e["type"] == "attempt.review.recovered")
            .count(),
        1
    );
}
