use super::*;

fn external(st: &Store) {
    st.cmd(json!({"action":"registry.save","expectedRevision":0,"entity":{"id":"pi","name":"Pi","enabled":true,"kind":"pi","executable":"pi"}}),false).unwrap();
}

fn delegated(st: &Store, member: &str) -> ExternalJob {
    st.cmd(json!({"action":"task.create","sessionId":"a","requestId":"start","projectId":"p","memberId":member,"title":"work"}),true).unwrap();
    claimed_external(&st.c, &st.s).unwrap().unwrap()
}

fn cmd(st: &Store, j: &ExternalJob, body: Value) -> Result<Value, String> {
    external_message(
        &st.c,
        &st.s,
        &j.project_id,
        &j.member_id,
        &j.attempt_id,
        body,
    )
}

fn inspect(st: &Store, j: &ExternalJob) -> Value {
    st.cmd(json!({"action":"attempt.read","projectId":"p","taskId":j.task_id,"attemptId":j.attempt_id}),false).unwrap()["attempt"].clone()
}

#[test]
fn only_a_bound_business_answer_replaces_the_automatic_result_body() {
    let st = Store::new();
    external(&st);
    st.save("parent", "native", None, Some("a"));
    st.save("worker", "pi", Some("parent"), None);
    let q=st.cmd(json!({"action":"message.send","projectId":"p","sessionId":"a","requestId":"q","to":["worker"],"text":"issue?"}),true).unwrap()["messageId"].clone();
    let j = delegated(&st, "worker");
    let response=cmd(&st,&j,json!({"action":"message.send","requestId":"answer","replyTo":q,"to":["parent"],"text":"business-77"})).unwrap();
    finish_external(&st.c, &st.s, &j, "succeeded", "business-77").unwrap();
    let terminal = st
        .cmd(
            json!({"action":"message.wait","sessionId":"a","projectId":"p","replyTo":j.task_id}),
            true,
        )
        .unwrap()["deliveries"]
        .as_array()
        .unwrap()
        .clone();
    assert_eq!(terminal.len(), 1);
    assert_eq!(terminal[0]["replyMessageId"], response["messageId"]);
    assert_eq!(terminal[0]["resultRef"]["attemptId"], j.attempt_id);
    assert!(!terminal[0]["text"]
        .as_str()
        .unwrap()
        .contains("business-77"));
    assert_eq!(inspect(&st, &j)["result"], "business-77");
    st.cmd(json!({"action":"task.create","sessionId":"a","requestId":"next","projectId":"p","memberId":"worker","title":"another job"}),true).unwrap();
    let other = claimed_external(&st.c, &st.s).unwrap().unwrap();
    cmd(
        &st,
        &other,
        json!({"action":"message.send","requestId":"progress","to":["parent"],"text":"progress"}),
    )
    .unwrap();
    finish_external(&st.c, &st.s, &other, "succeeded", "complete-88").unwrap();
    let full=st.cmd(json!({"action":"message.wait","sessionId":"a","projectId":"p","replyTo":other.task_id}),true).unwrap();
    assert_eq!(full["deliveries"][0]["text"], "complete-88");
}
#[test]
fn inbox_ack_is_not_failure_inspection_and_revoking_authority_cancels_queued_triage() {
    let st = Store::new();
    external(&st);
    let mut parent = st.save("parent", "native", None, Some("a"));
    st.save("worker", "pi", Some("parent"), None);
    st.fact("a", 1, "run.started", "busy", json!({"runtimeSnapshot":{}}));
    let j = delegated(&st, "worker");
    finish_external(&st.c, &st.s, &j, "failed", "evidence").unwrap();
    let case = inspect(&st, &j)["supervision"].clone();
    assert_eq!(case["ownerId"], "parent");
    assert!(case["triageTaskId"].is_null());
    st.cmd(json!({"action":"message.ack","projectId":"p","sessionId":"a","deliveryId":case["deliveryId"]}),true).unwrap();
    st.fact(
        "a",
        2,
        "run.settled",
        "busy",
        json!({"outcome":"completed"}),
    );
    assert!(claimed_external(&st.c, &st.s).unwrap().is_none());
    let triage = inspect(&st, &j)["supervision"]["triageTaskId"].clone();
    assert!(triage.is_string());
    assert!(claimed_external(&st.c, &st.s).unwrap().is_none());
    assert_eq!(inspect(&st, &j)["supervision"]["triageTaskId"], triage);
    parent["canDelegate"] = json!(false);
    st.cmd(json!({"action":"member.save","projectId":"p","expectedRevision":parent["revision"],"entity":parent}),false).unwrap();
    assert!(claimed_external(&st.c, &st.s).unwrap().is_none());
    assert_eq!(inspect(&st, &j)["supervision"]["status"], "human");
    let snap = st
        .cmd(json!({"action":"project.snapshot","projectId":"p"}), false)
        .unwrap();
    let tasks = snap["tasks"].as_array().unwrap();
    assert_eq!(tasks.len(), 2);
    assert_eq!(
        tasks.iter().find(|t| t["id"] == triage).unwrap()["status"],
        "cancelled"
    );
}

#[test]
fn an_active_manager_inspection_survives_idle_without_starting_redundant_triage() {
    let st = Store::new();
    external(&st);
    st.save("parent", "native", None, Some("a"));
    st.save("worker", "pi", Some("parent"), None);
    st.fact("a", 1, "run.started", "busy", json!({"runtimeSnapshot":{}}));
    let j = delegated(&st, "worker");
    finish_external(&st.c, &st.s, &j, "failed", "cannot finish").unwrap();
    let view=st.cmd(json!({"action":"attempt.read","projectId":"p","sessionId":"a","taskId":j.task_id,"attemptId":j.attempt_id}),true).unwrap();
    assert_eq!(view["attempt"]["supervision"]["inspectedBy"], "parent");
    st.fact(
        "a",
        2,
        "run.settled",
        "busy",
        json!({"outcome":"completed"}),
    );
    assert!(claimed_external(&st.c, &st.s).unwrap().is_none());
    assert!(inspect(&st, &j)["supervision"]["triageTaskId"].is_null());
}
#[test]
fn external_manager_must_inspect_then_can_retry_once_before_human_intervention() {
    let st = Store::new();
    external(&st);
    st.save("parent", "pi", None, None);
    st.save("worker", "pi", Some("parent"), None);
    st.cmd(json!({"action":"task.create","projectId":"p","requestId":"first","memberId":"worker","title":"fail once"}),false).unwrap();
    let j = claimed_external(&st.c, &st.s).unwrap().unwrap();
    finish_external(&st.c, &st.s, &j, "failed", "disk inaccessible").unwrap();
    let triage = claimed_external(&st.c, &st.s).unwrap().unwrap();
    assert_eq!(triage.member_id, "parent");
    let retry = json!({"action":"task.retry","requestId":"retry-1","taskId":j.task_id,"attemptId":j.attempt_id});
    assert!(cmd(&st, &triage, retry.clone()).is_err());
    let evidence = cmd(
        &st,
        &triage,
        json!({"action":"attempt.read","taskId":j.task_id,"attemptId":j.attempt_id}),
    )
    .unwrap();
    assert_eq!(evidence["attempt"]["result"], "disk inaccessible");
    let mut wrong = retry.clone();
    wrong["attemptId"] = json!("wrong");
    assert!(cmd(&st, &triage, wrong).is_err());
    let retried = cmd(&st, &triage, retry.clone()).unwrap();
    assert_eq!(retried["status"], "queued");
    assert_eq!(retried, cmd(&st, &triage, retry).unwrap());
    let next = claimed_external(&st.c, &st.s).unwrap().unwrap();
    assert_eq!(next.task_id, j.task_id);
    assert_ne!(next.attempt_id, j.attempt_id);
    finish_external(&st.c, &st.s, &next, "failed", "still inaccessible").unwrap();
    assert_eq!(
        inspect(&st, &next)["supervision"]["reason"],
        "supervised_retry_exhausted"
    );
    assert!(cmd(&st,&triage,json!({"action":"task.retry","requestId":"retry-2","taskId":next.task_id,"attemptId":next.attempt_id})).is_err());
    assert!(!external_cancelled(&st.c, &triage).unwrap());
    finish_external(&st.c, &st.s, &triage, "succeeded", "requires manual action").unwrap();
    assert!(claimed_external(&st.c, &st.s).unwrap().is_none());
}
#[test]
fn a_failed_investigation_escalates_once_per_manager_then_reaches_a_human() {
    let st = Store::new();
    external(&st);
    st.save("centre", "pi", None, None);
    st.save("lead", "pi", Some("centre"), None);
    st.save("worker", "pi", Some("lead"), None);
    st.cmd(json!({"action":"task.create","projectId":"p","requestId":"first","memberId":"worker","title":"work"}),false).unwrap();
    let mut origins = vec![];
    for name in ["worker", "lead", "centre"] {
        let job = claimed_external(&st.c, &st.s).unwrap().unwrap();
        assert_eq!(job.member_id, name);
        finish_external(&st.c, &st.s, &job, "failed", "failure").unwrap();
        origins.push(inspect(&st, &job)["supervision"].clone());
    }
    assert_eq!(origins[0]["ownerId"], "lead");
    assert_eq!(origins[1]["ownerId"], "centre");
    assert_eq!(origins[2]["status"], "human");
    assert!(claimed_external(&st.c, &st.s).unwrap().is_none());
}

#[test]
fn retry_waiters_follow_the_new_result_across_both_members_parking() {
    let st = Store::new();
    external(&st);
    st.save("parent", "pi", None, None);
    st.save("worker", "pi", Some("parent"), None);
    st.save("helper", "native", Some("worker"), Some("a"));
    st.cmd(json!({"action":"task.create","projectId":"p","requestId":"original","memberId":"worker","title":"transient issue"}),false).unwrap();
    let first = claimed_external(&st.c, &st.s).unwrap().unwrap();
    finish_external(&st.c, &st.s, &first, "failed", "first failure").unwrap();
    let manager = claimed_external(&st.c, &st.s).unwrap().unwrap();
    cmd(
        &st,
        &manager,
        json!({"action":"attempt.read","taskId":first.task_id,"attemptId":first.attempt_id}),
    )
    .unwrap();
    let updated=cmd(&st,&manager,json!({"action":"task.retry","requestId":"compensation","taskId":first.task_id,"attemptId":first.attempt_id})).unwrap();
    let ticket = updated["attempts"].as_array().unwrap().last().unwrap()["id"].clone();
    let stale = cmd(
        &st,
        &manager,
        json!({"action":"message.recv","replyTo":first.task_id}),
    )
    .unwrap();
    assert_eq!(stale["deliveries"], json!([]));
    let parked = cmd(
        &st,
        &manager,
        json!({"action":"message.wait","replyTo":ticket,"checkpoint":"report exact retry result"}),
    )
    .unwrap();
    assert_eq!(parked["waiting"], true);
    let retried = claimed_external(&st.c, &st.s).unwrap().unwrap();
    assert_eq!(retried.attempt_id, ticket);
    let question = cmd(
        &st,
        &retried,
        json!({"action":"message.send","to":["helper"],"requestId":"ask","text":"need data"}),
    )
    .unwrap();
    cmd(&st,&retried,json!({"action":"message.wait","replyTo":question["messageId"],"checkpoint":"continue retry"})).unwrap();
    assert!(claimed_external(&st.c, &st.s).unwrap().is_none());
    st.cmd(json!({"action":"message.send","projectId":"p","sessionId":"a","to":["worker"],"requestId":"respond","replyTo":question["messageId"],"text":"data"}),true).unwrap();
    let successor = claimed_external(&st.c, &st.s).unwrap().unwrap();
    assert_eq!(successor.task_id, first.task_id);
    assert_ne!(successor.attempt_id, ticket);
    let inputs = offer_external_mail(&st.c, &st.s, &successor).unwrap();
    assert!(inputs.iter().any(|message| message["text"] == "data"));
    let input_ids = inputs
        .iter()
        .map(|message| message["deliveryId"].as_str().unwrap().to_owned())
        .collect::<Vec<_>>();
    resolve_external_mail(
        &st.c,
        &st.s,
        &successor,
        &input_ids,
        ExternalMailReceipt::Accepted,
    )
    .unwrap();
    finish_external(&st.c, &st.s, &successor, "succeeded", "recovered delivery").unwrap();
    let reader = claimed_external(&st.c, &st.s).unwrap().unwrap();
    assert_eq!(reader.task_id, manager.task_id);
    assert_ne!(reader.attempt_id, manager.attempt_id);
    assert!(!reader.prompt.contains("recovered delivery"));
    let got = cmd(
        &st,
        &reader,
        json!({"action":"message.recv","replyTo":ticket}),
    )
    .unwrap();
    assert_eq!(got["deliveries"].as_array().unwrap().len(), 1);
    assert_eq!(got["deliveries"][0]["replyTo"], ticket);
    assert_eq!(
        got["deliveries"][0]["resultRef"]["attemptId"],
        successor.attempt_id
    );
    let task_lookup = cmd(
        &st,
        &reader,
        json!({"action":"message.recv","replyTo":first.task_id}),
    )
    .unwrap();
    assert_eq!(task_lookup["deliveries"], got["deliveries"]);
    let offered = offer_external_mail(&st.c, &st.s, &reader).unwrap();
    assert!(offered
        .iter()
        .any(|m| m["deliveryId"] == got["deliveries"][0]["deliveryId"]
            && m["text"] == "recovered delivery"));
}

#[test]
fn a_text_only_supervisor_without_an_inspection_channel_hands_failure_to_a_human() {
    let st = Store::new();
    external(&st);
    st.cmd(json!({"action":"registry.save","expectedRevision":0,"entity":{"id":"text","kind":"custom","name":"Text","transport":"oneshot-stdio","args":[],"executable":std::env::current_exe().unwrap(),"enabled":true}}),false).unwrap();
    st.save("text", "text", None, None);
    st.save("worker", "pi", Some("text"), None);
    st.cmd(json!({"action":"task.create","projectId":"p","requestId":"original","memberId":"worker","title":"check"}),false).unwrap();
    let job = claimed_external(&st.c, &st.s).unwrap().unwrap();
    finish_external(&st.c, &st.s, &job, "failed", "failure").unwrap();
    assert_eq!(inspect(&st, &job)["supervision"]["status"], "human");
    assert!(claimed_external(&st.c, &st.s).unwrap().is_none());
}

fn scoped_failure_team() -> Store {
    let st = Store::new();
    external(&st);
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
    for m in ["worker", "investigator", "other"] {
        st.save(m, "pi", Some("coordinator-a"), None);
    }
    st
}
fn scoped_assignment(st: &Store, request: &str) -> ExternalJob {
    st.run_command(
        json!({"action":"task.create","projectId":"p","scopeSessionId":"a","requestId":request,
        "memberId":"worker","failureReviewerId":"investigator","title":"Scoped source"}),
        false,
    );
    claimed_external(&st.c, &st.s).unwrap().unwrap()
}

#[test]
fn specialist_inspects_only_its_attempt_and_success_stays_in_its_own_history() {
    let st = scoped_failure_team();
    let first = scoped_assignment(&st, "first");
    finish_external(&st.c, &st.s, &first, "failed", "first source error").unwrap();
    let reviewer = claimed_external(&st.c, &st.s).unwrap().unwrap();
    assert_eq!(reviewer.member_id, "investigator");
    let case = inspect(&st, &first)["supervision"].clone();
    assert_eq!(case["ownerRole"], "specialist");
    assert_eq!(case["coordinatorId"], "coordinator-a");
    assert_eq!(case["triageTaskId"], reviewer.task_id);
    let read = cmd(
        &st,
        &reviewer,
        json!({"action":"attempt.read","taskId":first.task_id,"attemptId":first.attempt_id}),
    )
    .unwrap();
    assert_eq!(
        read["attempt"]["supervision"]["inspectedBy"],
        "investigator"
    );
    let normal=st.run_command(json!({"action":"task.create","projectId":"p","scopeSessionId":"a","memberId":"worker","title":"unrelated","requestId":"unrelated"}),false);
    assert!(cmd(&st,&reviewer,json!({"action":"attempt.read","taskId":normal["id"],"attemptId":normal["attempts"][0]["id"]})).is_err());
    st.run_command(json!({"action":"task.cancel","projectId":"p","scopeSessionId":"a","taskId":normal["id"],"attemptId":normal["attempts"][0]["id"],"requestId":"cancel-unrelated"}),false);
    finish_external(
        &st.c,
        &st.s,
        &reviewer,
        "succeeded",
        "private resolution: read the exact fixture",
    )
    .unwrap();
    assert!(inspect(&st, &reviewer)["review"].is_null());
    let db = Connection::open(&st.c).unwrap();
    let sent:i64=db.query_row("SELECT count(*) FROM collab_deliveries WHERE project='p' AND recipient='coordinator-a'",[],|r|r.get(0)).unwrap();
    assert_eq!(sent, 0);
    let second = scoped_assignment(&st, "second");
    finish_external(&st.c, &st.s, &second, "failed", "new evidence").unwrap();
    let next = claimed_external(&st.c, &st.s).unwrap().unwrap();
    assert_eq!(next.member_id, "investigator");
    assert!(next
        .prompt
        .contains("private resolution: read the exact fixture"));
    assert_ne!(next.attempt_id, reviewer.attempt_id);
    // An external continuation sees the prior conclusion, not a shared vendor thread.
    assert!(inspect(&st, &next)["historySource"]["sessionId"].is_null());
}

#[test]
fn only_the_bound_specialist_can_escalate_once_across_restricted_message_types() {
    let st = scoped_failure_team();
    let db = Connection::open(&st.c).unwrap();
    db.execute("UPDATE collab_members SET data=json_set(data,'$.sendTypes',json('[\"answer\"]')) WHERE project='p' AND id='investigator'",[]).unwrap();
    db.execute("UPDATE collab_members SET data=json_set(data,'$.receiveTypes',json('[\"answer\"]')) WHERE project='p' AND id='coordinator-a'",[]).unwrap();
    let failed = scoped_assignment(&st, "fail");
    assert!(cmd(&st,&failed,json!({"action":"message.send","to":["coordinator-a"],"type":"failure.escalated","text":"spoof","requestId":"wrong"})).is_err());
    finish_external(&st.c, &st.s, &failed, "failed", "fixture error").unwrap();
    let reviewer = claimed_external(&st.c, &st.s).unwrap().unwrap();
    let read = cmd(
        &st,
        &reviewer,
        json!({"action":"attempt.read","taskId":failed.task_id,"attemptId":failed.attempt_id}),
    )
    .unwrap();
    assert_eq!(read["attempt"]["result"], "fixture error");
    let message = json!({"action":"message.send","requestId":"up","to":["coordinator-a"],"type":"failure.escalated","text":"Known cause, impact and a decision; see the assigned attempt"});
    let mut wrong = message.clone();
    wrong["to"] = json!(["other"]);
    assert!(cmd(&st, &reviewer, wrong).is_err());
    let mut ordinary = message.clone();
    ordinary["type"] = json!("question");
    assert!(cmd(&st, &reviewer, ordinary).is_err());
    let receipt = cmd(&st, &reviewer, message.clone()).unwrap();
    let mut replay = message;
    replay["requestId"] = json!("another-key");
    assert_eq!(
        cmd(&st, &reviewer, replay).unwrap()["messageId"],
        receipt["messageId"]
    );
    let case = inspect(&st, &failed)["supervision"].clone();
    assert_eq!(case["reason"], "specialist_escalated");
    assert_eq!(case["escalationMessageId"], receipt["messageId"]);
    st.fact(
        "a",
        2,
        "run.started",
        "center-read",
        json!({"runtimeSnapshot":{"collaborationRole":"planner"}}),
    );
    let inbox = st.run_command(
        json!({"action":"message.recv","projectId":"p","sessionId":"a","runId":"center-read"}),
        true,
    );
    assert!(inbox["deliveries"]
        .as_array()
        .unwrap()
        .iter()
        .any(|r| r["messageId"] == receipt["messageId"]));
    finish_external(
        &st.c,
        &st.s,
        &reviewer,
        "failed",
        "provider failed after sending that escalation",
    )
    .unwrap();
    let sent:i64=db.query_row("SELECT count(*) FROM collab_deliveries WHERE project='p' AND recipient='coordinator-a'",[],|r|r.get(0)).unwrap();
    assert_eq!(sent, 1);
}
#[test]
fn scoped_center_inspects_its_own_business_failure_but_its_failed_triage_stops() {
    let st = scoped_failure_team();
    transaction(&st.c, &st.s, |db| {
        let original = work::create(db, "p", "coordinator-a", "center business", None, &[])?;
        let run = work::set_status(
            db,
            "p",
            &original,
            work::current_attempt(&original)?.clone(),
            "running",
            &json!({}),
        )?;
        let completed = work::settle(
            db,
            "p",
            &run,
            work::current_attempt(&run)?.clone(),
            "failed",
            "provider error",
        )?;
        let task = work::task(db, "p", id(&completed, "id")?)?;
        let a = work::current_attempt(&task)?;
        let case = &a["supervision"];
        assert_eq!(case["ownerId"], "coordinator-a");
        assert_eq!(case["ownerRole"], "coordinator");
        let triage = work::task(db, "p", id(case, "triageTaskId")?)?;
        assert_eq!(triage["supervises"]["taskId"], task["id"]);
        let run = work::set_status(
            db,
            "p",
            &triage,
            work::current_attempt(&triage)?.clone(),
            "running",
            &json!({}),
        )?;
        work::settle(
            db,
            "p",
            &run,
            work::current_attempt(&run)?.clone(),
            "failed",
            "investigation provider error",
        )?;
        let failed = work::task(db, "p", id(&run, "id")?)?;
        let handoff = &work::current_attempt(&failed)?["supervision"];
        assert_eq!(handoff["status"], "human");
        assert_eq!(handoff["reason"], "coordinator_investigation_failed");
        supervision::dispatch_idle(db)?;
        assert_eq!(work::tasks(db, "p")?.len(), 2);
        Ok(())
    })
    .unwrap();
}

#[test]
fn users_nested_reviewer_precedes_per_task_choice_and_its_case_reply_has_no_general_route() {
    let st = scoped_failure_team();
    st.save("deep", "pi", Some("other"), None);
    st.save("unscoped", "pi", None, None);
    transaction(&st.c,&st.s,|db|{
        let root=member(db,"p","coordinator-a")?;
        assert!(supervision::validate_reviewer(db,"p",&root,"deep").is_ok());
        assert!(supervision::validate_reviewer(db,"p",&root,"unscoped").is_err());
        assert!(!entities::may_delegate(&root,&member(db,"p","deep")?));
        db.execute("UPDATE collab_members SET data=json_set(data,'$.failureReviewerId','deep','$.failureReviewerSource','user') WHERE project='p' AND id='coordinator-a'",[])?;
        Ok(())
    }).unwrap();
    let failed = scoped_assignment(&st, "nested");
    finish_external(&st.c, &st.s, &failed, "failed", "nested source").unwrap();
    let specialist = claimed_external(&st.c, &st.s).unwrap().unwrap();
    assert_eq!(specialist.member_id, "deep");
    cmd(
        &st,
        &specialist,
        json!({"action":"attempt.read","taskId":failed.task_id,"attemptId":failed.attempt_id}),
    )
    .unwrap();
    let receipt=cmd(&st,&specialist,json!({"action":"message.send","type":"failure.escalated","to":["coordinator-a"],"text":"Need the user's choice","requestId":"exact-event"})).unwrap();
    st.fact(
        "a",
        2,
        "run.started",
        "planner-answer",
        json!({"runtimeSnapshot":{"collaborationRole":"planner"}}),
    );
    let mut answer = json!({"action":"message.send","projectId":"p","sessionId":"a","runId":"planner-answer","to":["deep"],"text":"Choice A","type":"answer","requestId":"ordinary"});
    assert!(st.cmd(answer.clone(), true).is_err());
    answer["replyTo"] = receipt["messageId"].clone();
    answer["requestId"] = json!("case-answer");
    let reply = st.cmd(answer, true).unwrap();
    let inbox = cmd(&st, &specialist, json!({"action":"message.recv"})).unwrap();
    assert!(inbox["deliveries"]
        .as_array()
        .unwrap()
        .iter()
        .any(|r| r["messageId"] == reply["messageId"]));
    finish_external(&st.c, &st.s, &specialist, "succeeded", "reported").unwrap();
    let db = Connection::open(&st.c).unwrap();
    db.execute("UPDATE collab_members SET data=json_set(data,'$.failureReviewerSource','coordinator') WHERE project='p' AND id='coordinator-a'",[]).unwrap();
    let next = scoped_assignment(&st, "next-choice");
    finish_external(&st.c, &st.s, &next, "failed", "followup").unwrap();
    assert_eq!(
        inspect(&st, &next)["supervision"]["ownerId"],
        "investigator"
    );
}

#[test]
fn busy_specialist_escalates_via_inspected_notice_without_allocating_another_loop() {
    let st = scoped_failure_team();
    st.run_command(json!({"action":"task.create","projectId":"p","scopeSessionId":"a","memberId":"investigator","requestId":"already-working","title":"Work in progress"}),false);
    let busy = claimed_external(&st.c, &st.s).unwrap().unwrap();
    let failed = scoped_assignment(&st, "while-busy");
    finish_external(&st.c, &st.s, &failed, "failed", "active fault").unwrap();
    let before = inspect(&st, &failed)["supervision"].clone();
    assert!(before["triageTaskId"].is_null());
    let mut msg = json!({"action":"message.send","type":"failure.escalated","to":["coordinator-a"],"requestId":"report","text":"Decision required","replyTo":before["messageId"]});
    assert!(cmd(&st, &busy, msg.clone()).is_err());
    cmd(
        &st,
        &busy,
        json!({"action":"attempt.read","taskId":failed.task_id,"attemptId":failed.attempt_id}),
    )
    .unwrap();
    msg["requestId"] = json!("inspected-report");
    let escalation = cmd(&st, &busy, msg).unwrap();
    let after = inspect(&st, &failed)["supervision"].clone();
    assert_eq!(after["escalationMessageId"], escalation["messageId"]);
    assert!(after["triageTaskId"].is_null());
    let db = Connection::open(&st.c).unwrap();
    let transitions: i64=db.query_row("SELECT COUNT(*) FROM collab_events WHERE project='p' AND task=? AND type='attempt.supervision' AND payload->>'$.fromStatus'='assigned'",[&failed.task_id],|r|r.get(0)).unwrap();
    assert_eq!(transitions, 2);
    assert!(after.get("fromStatus").is_none());
}

#[test]
fn recovering_a_scoped_review_wake_reuses_its_active_investigation() {
    let st = scoped_failure_team();
    let source = scoped_assignment(&st, "review-wakeup");
    finish_external(&st.c, &st.s, &source, "succeeded", "task delivered").unwrap();
    let wake = st.run_command(json!({"action":"native.next"}), true)["job"].clone();
    assert!(wake["taskId"].is_string());
    st.run_command(json!({"action":"native.fail","projectId":"p","taskId":wake["taskId"],"attemptId":wake["attemptId"],"result":"review provider failed"}),true);
    let count = || {
        let db = Connection::open(&st.c).unwrap();
        db.query_row(
            "SELECT count(*) FROM collab_tasks WHERE project='p' AND data->>'$.reviewWake'=1",
            [],
            |r| r.get::<_, i64>(0),
        )
        .unwrap()
    };
    assert_eq!(count(), 1);
    st.run_command(json!({"action":"native.recover"}), true);
    assert_eq!(count(), 1);
    let next = st.run_command(json!({"action":"native.next"}), true)["job"].clone();
    assert_ne!(wake["taskId"], next["taskId"]);
    let triage=st.run_command(json!({"action":"attempt.read","projectId":"p","taskId":next["taskId"],"attemptId":next["attemptId"]}),false)["task"].clone();
    assert_eq!(triage["supervises"]["attemptId"], wake["attemptId"]);
}
