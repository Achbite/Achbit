use super::*;

fn external(st: &Store) {
    st.cmd(json!({"action":"registry.save","expectedRevision":1,"entity":{"id":"pi","name":"Pi","enabled":true,"kind":"pi","executable":"pi"}}),false).unwrap();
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
    st.cmd(json!({"action":"registry.save","expectedRevision":0,"entity":{"id":"text","kind":"custom","name":"Text","transport":"oneshot-stdio","args":[],"executable":"/bin/cat","enabled":true}}),false).unwrap();
    st.save("text", "text", None, None);
    st.save("worker", "pi", Some("text"), None);
    st.cmd(json!({"action":"task.create","projectId":"p","requestId":"original","memberId":"worker","title":"check"}),false).unwrap();
    let job = claimed_external(&st.c, &st.s).unwrap().unwrap();
    finish_external(&st.c, &st.s, &job, "failed", "failure").unwrap();
    assert_eq!(inspect(&st, &job)["supervision"]["status"], "human");
    assert!(claimed_external(&st.c, &st.s).unwrap().is_none());
}
