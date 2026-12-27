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
    for source in ["same", "different", "missing", "resumed", "unrelated"] {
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
            "same" | "resumed" | "unrelated" => st.cmd(second, true).unwrap(),
            "different" => {
                st.cmd(json!({"action":"task.create","requestId":"second","projectId":"p","memberId":"worker","title":"Different manual request"}), false).unwrap()
            }
            _ => {
                second.as_object_mut().unwrap().remove("runId");
                st.cmd(second, true).unwrap()
            }
        };
        let legacy = matches!(source, "resumed" | "unrelated");
        st.fact(
            "a",
            3,
            "run.settled",
            "direct",
            json!({"outcome":if legacy {"failed"} else {"completed"}}),
        );
        if legacy {
            st.fact(
                "a",
                4,
                "run.started",
                "again",
                json!({
                "inputMessageId":if source=="resumed" {"human"} else {"other"},
                "continuation":{"runId":"direct","providerRequestId":"failed","retryAt":0},
                "runtimeSnapshot":{"collaborationRole":"planner"}}),
            );
            st.fact(
                "a",
                5,
                "run.settled",
                "again",
                json!({"outcome":"completed"}),
            );
            Connection::open(&st.c).unwrap().execute(
                "UPDATE collab_tasks SET data=json_set(data,'$.userRequest.runId','again') WHERE project='p' AND id=?",
                [two["id"].as_str().unwrap()]).unwrap();
        }
        finish(&st, &one);
        finish(&st, &two);
        let wake = st.cmd(json!({"action":"native.next"}), true).unwrap()["job"].clone();
        st.cmd(json!({"action":"native.bind","projectId":"p","sessionId":"a","runId":wake["runId"],"taskId":wake["taskId"],"attemptId":wake["attemptId"]}), true).unwrap();
        let run = wake["runId"].as_str().unwrap();
        st.fact("a", 6, "message.committed", run, json!({"role":if legacy {"system"} else {"user"},"messageId":"legacy-synthetic","content":"Review delivered project work"}));
        st.fact("a", 7, "run.started", run, json!({"inputMessageId":"legacy-synthetic","runtimeSnapshot":{"collaborationRole":"planner","projectAssignment":true}}));
        let request = json!({"action":"task.opinion","projectId":"p","sessionId":"a","runId":run,"requestId":"plan","reviewerId":"reviewer","proposal":"Compare the data"});
        let result = st.cmd(request.clone(), true);
        let shared = matches!(source, "same" | "resumed");
        if shared {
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
        let mut resumed = json!({"inputMessageId":"legacy-synthetic",
            "runtimeSnapshot":{"collaborationRole":"planner","projectAssignment":true},
            "continuation":{"runId":run,"providerRequestId":"failed","retryAt":0}});
        st.fact("a", 8, "run.settled", run, json!({"outcome":"failed"}));
        st.fact("a", 9, "run.started", "resume", resumed.clone());
        st.fact(
            "a",
            10,
            "run.settled",
            "resume",
            json!({"outcome":"cancelled"}),
        );
        resumed.as_object_mut().unwrap().remove("continuation");
        resumed["reassessedRunId"] = json!("resume");
        st.fact("a", 11, "run.started", "recheck", resumed);
        transaction(&st.c, &st.s, |db| {
            let expected = shared.then_some(&one["userRequest"]);
            for current in ["resume", "recheck"] {
                assert_eq!(
                    review::session_request(db, "p", "a", current)?.as_ref(),
                    expected,
                    "{source} {current}"
                );
            }
            // A retry may notify a different wake while the user continues this one.
            // Moving one pointer cannot turn a mixed wake into a single order.
            for task in [&one, &two] {
                let moved = db.execute(
                    "UPDATE collab_attempts SET data=json_set(data,'$.review.wakeTaskId','new-wake')
                     WHERE project='p' AND task=? AND data->>'$.review.wakeTaskId'=?",
                    params![task["id"].as_str().unwrap(), wake["taskId"].as_str().unwrap()],
                )?;
                assert_eq!(moved, 1);
                assert_eq!(
                    review::session_request(db, "p", "a", "recheck")?.as_ref(),
                    expected,
                    "{source}"
                );
            }
            Ok(())
        })
        .unwrap();
    }
}

#[test]
fn resident_coordinator_inherits_midrun_human_input_only_from_its_current_agent_context() {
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

    st.fact(
        "a",
        2,
        "message.committed",
        "",
        json!({"messageId":"original","role":"user","content":"Review the first delivery"}),
    );
    st.fact(
        "a",
        3,
        "run.started",
        "first",
        json!({"inputMessageId":"original","runtimeSnapshot":{"collaborationRole":"planner"}}),
    );
    let dispatch = |run: &str, request: &str| {
        st.run_command(json!({"action":"task.create","sessionId":"a","runId":run,"projectId":"p","memberId":"worker","requestId":request,"title":"Review"}),true)
    };
    let first = dispatch("first", "first-job");
    st.fact(
        "a",
        4,
        "run.settled",
        "first",
        json!({"outcome":"completed"}),
    );
    finish(&st, &first);
    let wake = st.run_command(json!({"action":"native.next"}), true)["job"].clone();
    let run = wake["runId"].as_str().unwrap();
    st.run_command(json!({"action":"native.bind","projectId":"p","sessionId":"a","runId":run,"taskId":wake["taskId"],"attemptId":wake["attemptId"]}),true);
    st.fact(
        "a",
        5,
        "message.committed",
        run,
        json!({"role":"user","messageId":"wake","content":"Project review"}),
    );
    let started = json!({"inputMessageId":"wake","runtimeSnapshot":{"collaborationRole":"planner","projectAssignment":true}});
    st.fact("a", 6, "run.started", run, started.clone());
    let composition = |purpose: &str, message: &str| {
        json!({"purpose":purpose,"messages":[{
            "contributionId":format!("message:{message}"),"contributionKind":"journalMessages","role":"user"
        }]})
    };
    let origin = |session: &str, run: &str| {
        transaction(&st.c, &st.s, |db| {
            review::session_request(db, "p", session, run)
        })
        .unwrap()
    };
    let original = Some(first["userRequest"].clone());
    st.fact(
        "a",
        7,
        "context.composed",
        run,
        composition("agent", "wake"),
    );
    st.fact(
        "a",
        8,
        "input.queued",
        run,
        json!({"commandId":"cmd","messageId":"update","text":"Use the updated sample"}),
    );
    assert_eq!(origin("a", run), original);
    // The Session records input.accepted without a run_id; message.committed carries the receiving run.
    Connection::open(&st.s).unwrap().execute("INSERT INTO session_events VALUES('a',9,'accepted','input.accepted',NULL,NULL,?1,'2026-12-05T00:00:00Z')",
        [json!({"commandId":"cmd","messageId":"update","text":"Use the updated sample"}).to_string()]).unwrap();
    st.fact(
        "a",
        10,
        "message.committed",
        run,
        json!({"role":"user","messageId":"update","content":"Use the updated sample"}),
    );
    st.fact(
        "a",
        11,
        "context.composed",
        "elsewhere",
        composition("agent", "update"),
    );
    st.fact(
        "a",
        12,
        "context.composed",
        run,
        composition("approvalReview", "update"),
    );
    assert_eq!(origin("a", run), original);
    st.fact(
        "a",
        13,
        "context.composed",
        run,
        composition("agent", "update"),
    );
    let delegated = dispatch(run, "updated-job");
    assert_eq!(
        delegated["userRequest"],
        json!({"sessionId":"a","runId":run,"messageId":"update"})
    );
    transaction(&st.c, &st.s, |db| {
        assert_eq!(
            review::request_text(db, "p", &delegated["userRequest"])?.as_deref(),
            Some("Use the updated sample")
        );
        Ok(())
    })
    .unwrap();
    st.fact(
        "a",
        14,
        "context.composed",
        run,
        composition("agent", "wake"),
    );
    assert_eq!(origin("a", run), original);
    st.fact(
        "a",
        15,
        "context.composed",
        run,
        composition("agent", "update"),
    );

    // A delegated member with an identically shaped journal cannot replace its inherited assignment.
    st.fact("b", 1, "run.started", "worker-run", started);
    st.fact(
        "b",
        2,
        "input.accepted",
        "worker-run",
        json!({"commandId":"x","messageId":"other","text":"not the owner"}),
    );
    st.fact(
        "b",
        3,
        "message.committed",
        "worker-run",
        json!({"role":"user","messageId":"other","content":"not the owner"}),
    );
    st.fact(
        "b",
        4,
        "context.composed",
        "worker-run",
        composition("agent", "other"),
    );
    assert!(origin("b", "worker-run").is_none());
    // A child Session with an inconsistent legacy team owner row is still excluded by human provenance.
    st.fact(
        "a",
        16,
        "session.created",
        "",
        json!({"agentContext":{"parentSessionId":"parent"}}),
    );
    assert_eq!(origin("a", run), original);
}

#[test]
fn continued_order_keeps_the_initial_run_and_delivery_status() {
    check_continued_order(false);
}

#[test]
fn continued_order_keeps_queued_steering_in_the_current_composition() {
    check_continued_order(true);
}

fn check_continued_order(steered: bool) {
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
    let start =
        json!({"inputMessageId":"initial","runtimeSnapshot":{"collaborationRole":"planner"}});
    let compose = |message: &str| {
        json!({"purpose":"agent","messages":[{
            "contributionId":format!("message:{message}"),"contributionKind":"journalMessages","role":"user"
        }]})
    };
    let dispatch = |run: &str| {
        st.run_command(
            json!({"action":"task.create","sessionId":"a","runId":run,
        "projectId":"p","memberId":"worker","requestId":run,"title":"Inspect the sample"}),
            true,
        )
    };
    st.fact(
        "a",
        2,
        "message.committed",
        "",
        json!({"messageId":"initial","role":"user","content":"Inspect sample A"}),
    );
    st.fact("a", 3, "run.started", "first", start.clone());
    let (message, text) = if steered {
        let update = json!({"commandId":"more","messageId":"later","text":"只检查样本 B。 "});
        st.fact("a", 4, "input.queued", "first", update.clone());
        Connection::open(&st.s).unwrap().execute("INSERT INTO session_events VALUES('a',5,'accepted','input.accepted',NULL,NULL,?1,'2026-12-05T00:00:00Z')",
            [update.to_string()]).unwrap();
        st.fact(
            "a",
            6,
            "message.committed",
            "first",
            json!({"messageId":"later","role":"user","content":update["text"]}),
        );
        ("later", "只检查样本 B。 ")
    } else {
        ("initial", "Inspect sample A")
    };
    st.fact("a", 7, "context.composed", "first", compose(message));
    let first = dispatch("first");
    let origin = json!({"sessionId":"a","runId":"first","messageId":message});
    assert_eq!(first["userRequest"], origin);
    finish(&st, &first);

    st.fact("a", 8, "run.settled", "first", json!({"outcome":"failed"}));
    let mut resumed = start.clone();
    resumed["continuation"] = json!({"runId":"first","providerRequestId":"failed","retryAt":0});
    st.fact("a", 9, "run.started", "continued", resumed);
    st.fact("a", 10, "context.composed", "continued", compose(message));
    let sign = |run: &str, task: &Value| {
        let mut read = json!({"action":"attempt.read","projectId":"p","sessionId":"a","runId":run,
            "taskId":task["id"],"attemptId":task["attempts"][0]["id"]});
        let detail = st.run_command(read.clone(), true);
        assert_eq!(detail["userRequest"]["text"], text);
        assert_eq!(detail["orderAcceptance"]["status"], "pending");
        read["action"] = json!("task.review");
        read["requestId"] = task["id"].clone();
        read["decisionId"] = detail["attempt"]["review"]["decisionId"].clone();
        read["decision"] = json!("accept");
        read["note"] = json!("Checked");
        assert_eq!(
            st.run_command(read, true)["orderAcceptance"]["status"],
            "ready"
        );
    };
    sign("continued", &first);
    let next = dispatch("continued");
    assert_eq!(next["userRequest"], origin);

    st.fact(
        "a",
        11,
        "run.settled",
        "continued",
        json!({"outcome":"cancelled"}),
    );
    let mut recheck = start.clone();
    recheck["reassessedRunId"] = json!("continued");
    st.fact("a", 12, "run.started", "recheck", recheck);
    st.fact("a", 13, "context.composed", "recheck", compose(message));
    let order = st.run_command(
        json!({"action":"project.accept","projectId":"p","sessionId":"a",
        "runId":"recheck","requestId":"check"}),
        true,
    );
    assert_eq!(order["requiredCount"], 2);
    assert_eq!(order["pending"][0]["taskId"], next["id"]);
    // An older task may already have recorded the resumption as its run.
    Connection::open(&st.c).unwrap().execute(
        "UPDATE collab_tasks SET data=json_set(data,'$.userRequest.runId','continued') WHERE project='p' AND id=?",
        [next["id"].as_str().unwrap()]).unwrap();
    finish(&st, &next);
    sign("recheck", &next);
    let accepted = st.run_command(
        json!({"action":"project.accept","projectId":"p","sessionId":"a",
        "runId":"recheck","requestId":"accept"}),
        true,
    );
    assert_eq!(accepted["accepted"], true);
    assert_eq!(accepted["requiredCount"], 2);
    st.fact(
        "a",
        14,
        "run.settled",
        "recheck",
        json!({"outcome":"completed"}),
    );
    st.fact(
        "a",
        15,
        "message.committed",
        "",
        json!({"messageId":"new","role":"user","content":"Another order"}),
    );
    let mut fresh = start;
    fresh["inputMessageId"] = json!("new");
    st.fact("a", 16, "run.started", "fresh", fresh);
    st.fact("a", 17, "context.composed", "fresh", compose(message));
    assert_eq!(dispatch("fresh")["userRequest"]["messageId"], "new");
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

#[test]
fn configured_reviewer_precedes_coordinator_and_each_revision_has_one_successor() {
    let st = Store::new();
    st.save("manager", "native", None, Some("a"));
    st.save("worker", "native", Some("manager"), Some("b"));
    st.save("reviewer", "native", Some("manager"), None);
    st.fact(
        "a",
        1,
        "message.committed",
        "",
        json!({"messageId":"human","role":"user","content":"Review raw CSV"}),
    );
    st.fact(
        "a",
        2,
        "run.started",
        "lead",
        json!({"inputMessageId":"human","runtimeSnapshot":{}}),
    );
    let task=st.run_command(json!({"action":"task.create","projectId":"p","sessionId":"a","runId":"lead","requestId":"assign",
        "title":"Examine CSV","memberId":"worker","reviewerId":"reviewer"}),true);
    assert_eq!(task["deliveryReviewerId"], "reviewer");
    finish(&st, &task);
    let inspect = json!({"action":"attempt.read","projectId":"p","taskId":task["id"],"attemptId":task["attempts"][0]["id"],"sessionId":"a","runId":"lead"});
    let review = st.run_command(inspect.clone(), true)["attempt"]["review"].clone();
    assert_eq!(review["opinionStatus"], "waiting");
    assert!(review["wakeTaskId"].is_null());
    let decide = json!({"action":"task.review","projectId":"p","sessionId":"a","runId":"lead","taskId":task["id"],"attemptId":task["attempts"][0]["id"],
        "decisionId":review["decisionId"],"requestId":"return","decision":"revise","note":"Recheck units"});
    assert!(st.cmd(decide.clone(), true).is_err());
    let job = st.run_command(json!({"action":"native.next"}), true)["job"].clone();
    assert_eq!(job["taskId"], review["opinionTaskId"]);
    assert_eq!(job["dutyReadOnly"], true);
    assert!(job["title"].as_str().unwrap().contains("worker evidence"));
    transaction(&st.c, &st.s, |db| {
        let task = work::task(db, "p", id(&job, "taskId")?)?;
        work::settle(
            db,
            "p",
            &task,
            work::current_attempt(&task)?.clone(),
            "succeeded",
            "Units mismatch",
        )
    })
    .unwrap();
    transaction(&st.c,&st.s,|db|{
        let lead=member(db,"p",id(&task,"requestedBy")?)?;
        let wait=mail::matching_reply(db,"p",&lead,id(&task,"id")?,None)?;
        assert_eq!(wait.unwrap()["resultRef"]["attemptId"],task["attempts"][0]["id"]);
        // Replaying the ready state emits one original-work result per recipient.
        db.execute("UPDATE collab_attempts SET data=json_remove(data,'$.review.outcomePublished') WHERE project='p' AND id=?",[id(&task["attempts"][0],"id")?])?;
        opinion::reconcile_configured(db,"p")?;
        let count:i64=db.query_row("SELECT count(*) FROM collab_events WHERE project='p' AND task=? AND attempt=? AND type='message.sent' AND payload->>'$.type'='task.result'",params![id(&task,"id")?,id(&task["attempts"][0],"id")?],|r|r.get(0))?;
        assert_eq!(count,1);
        Ok(())
    }).unwrap();
    let finished = st.run_command(decide.clone(), true);
    assert_eq!(finished["attempts"].as_array().unwrap().len(), 2);
    assert_eq!(finished["attempts"][1]["revisionNote"], "Recheck units");
    assert_eq!(
        finished["attempts"][1]["revisionOf"],
        task["attempts"][0]["id"]
    );
    assert_eq!(st.run_command(decide, true), finished);
    // Restore the persisted boundary after A1's decision: the duty that reviewed
    // it already parked on this job, and A2 now has a different ready decision.
    transaction(&st.c,&st.s,|db| {
        let original=id(&task,"id")?;
        let a2=id(&finished["attempts"][1],"id")?;
        let wake=work::create(db,"p","manager","Resume review",None,&[])?;
        let wid=id(&wake,"id")?;
        db.execute("UPDATE collab_tasks SET status='waiting',data=json_set(data,'$.status','waiting','$.reviewWake',json('true')) WHERE project='p' AND id=?",[wid])?;
        db.execute("UPDATE collab_attempts SET status='waiting',data=json_set(data,'$.status','waiting','$.recoverySessionId','a','$.replyTo',?) WHERE project='p' AND task=?",params![original,wid])?;
        db.execute("UPDATE collab_attempts SET status='succeeded',data=json_set(data,'$.status','succeeded','$.review',json(?)) WHERE project='p' AND id=?",
            params![json!({"ownerId":"manager","status":"pending","decisionId":"review-A2","opinionStatus":"ready"}).to_string(),a2])?;
        review::wake_idle(db,"p")?;
        let restored=work::task(db,"p",original)?;
        assert_eq!(work::current_attempt(&restored)?["review"]["wakeTaskId"],wid);
        assert!(review::admitted(db,"p",&work::task(db,"p",wid)?)?);
        Ok(())
    }).unwrap();
}
