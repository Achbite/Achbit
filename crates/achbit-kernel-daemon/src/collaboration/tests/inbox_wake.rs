use super::*;
use crate::collaboration::activity::bind_history;

fn send(st: &Store, session: &str, to: &str, key: &str) -> String {
    st.cmd(json!({"action":"message.send","projectId":"p","sessionId":session,"requestId":key,"to":[to],
        "text":key,"type":"note"}),true).unwrap()["deliveries"][0]["deliveryId"].as_str().unwrap().to_owned()
}

fn ack(st: &Store, session: &str, delivery: &str) {
    st.cmd(
        json!({"action":"message.ack","projectId":"p","sessionId":session,"deliveryId":delivery}),
        true,
    )
    .unwrap();
}

fn next(st: &Store) -> Value {
    st.cmd(json!({"action":"native.next"}), true).unwrap()["job"].clone()
}

#[test]
fn repeated_ack_returns_only_the_recipients_existing_receipt_after_route_closes() {
    let st = Store::new();
    st.save("lead", "native", None, Some("a"));
    st.save("member", "native", Some("lead"), Some("b"));
    let accepted = send(&st, "a", "member", "accepted");
    let unread = send(&st, "a", "member", "unread");
    ack(&st, "b", &accepted);
    let db = Connection::open(&st.c).unwrap();
    db.execute("UPDATE collab_routes SET enabled=0 WHERE member='lead'", [])
        .unwrap();
    let repeat = |session: &str, delivery: &str| {
        st.cmd(json!({"action":"message.ack","projectId":"p","sessionId":session,"deliveryId":delivery}),true)
    };
    assert_eq!(repeat("b", &accepted).unwrap()["acknowledged"], true);
    assert!(repeat("b", &unread).is_err());
    assert!(repeat("a", &accepted).is_err());
    let count:i64=db.query_row("SELECT count(*) FROM collab_events WHERE project='p' AND type='message.acknowledged' AND payload->>'$.deliveryId'=?",[&accepted],|r|r.get(0)).unwrap();
    assert_eq!(count, 1);
    db.execute(
        "INSERT INTO collab_withdrawals(project,delivery,reason) VALUES('p',?,'withdrawn')",
        [&accepted],
    )
    .unwrap();
    assert!(repeat("b", &accepted).is_err());
}

#[test]
fn native_busy_session_reads_mail_then_idle_members_coalesce_wakes_and_supervise_failure() {
    let st = Store::new();
    st.save("lead", "native", None, Some("a"));
    st.save("member", "native", Some("lead"), Some("b"));
    st.fact(
        "b",
        1,
        "run.started",
        "human",
        json!({"runtimeSnapshot":{}}),
    );
    let first = send(&st, "a", "member", "busy");
    assert!(next(&st).is_null());
    let inbox = st
        .cmd(
            json!({"action":"message.recv","projectId":"p","sessionId":"b"}),
            true,
        )
        .unwrap();
    assert_eq!(inbox["deliveries"][0]["deliveryId"], first);
    ack(&st, "b", &first);
    st.fact(
        "b",
        2,
        "run.settled",
        "human",
        json!({"outcome":"completed"}),
    );
    assert!(next(&st).is_null());
    let a = send(&st, "a", "member", "first idle");
    let b = send(&st, "a", "member", "second idle");
    let job = next(&st);
    assert_eq!(job["sessionId"], "b");
    assert_eq!(job["memberId"], "member");
    assert!(next(&st).is_null());
    let db = Connection::open(&st.c).unwrap();
    let wakes:i64=db.query_row("SELECT count(DISTINCT wake_task) FROM collab_external_inputs WHERE delivery IN (?,?) AND wake_task=?",params![a,b,job["taskId"].as_str()],|r|r.get(0)).unwrap();
    assert_eq!(wakes, 1);
    st.cmd(json!({"action":"native.fail","projectId":"p","attemptId":job["attemptId"],"taskId":job["taskId"],"result":"provider failed before receiving"}),true).unwrap();
    let next_job = next(&st);
    assert_eq!(next_job["memberId"], "lead");
    let delivery = st
        .cmd(
            json!({"action":"message.recv","projectId":"p","sessionId":"a"}),
            true,
        )
        .unwrap();
    assert_eq!(delivery["deliveries"][0]["outcome"], "failed");
    assert_eq!(
        delivery["deliveries"][0]["resultRef"]["taskId"],
        job["taskId"]
    );
    assert!(next(&st).is_null());
}

#[test]
fn planner_mode_is_rechecked_before_native_wake_then_reenabled_with_the_same_mail() {
    let st = Store::new();
    st.fact(
        "a",
        1,
        "session.collaboration.updated",
        "human",
        json!({"role":"planner"}),
    );
    st.fact(
        "a",
        2,
        "run.started",
        "human",
        json!({"runtimeSnapshot":{"collaborationRole":"planner"}}),
    );
    let lead = st
        .cmd(
            json!({"action":"coordinator.bind","projectId":"p","sessionId":"a","runId":"human"}),
            true,
        )
        .unwrap();
    let who = lead["id"].as_str().unwrap();
    st.save("member", "native", Some(who), Some("b"));
    let delivered = send(&st, "b", who, "decision");
    assert!(next(&st).is_null());
    st.fact(
        "a",
        3,
        "run.settled",
        "human",
        json!({"outcome":"completed"}),
    );
    // An external scheduler pass reserves the native wake, then the user changes mode before native claims it.
    assert!(claimed_external(&st.c, &st.s).unwrap().is_none());
    st.fact(
        "a",
        4,
        "session.collaboration.updated",
        "human",
        json!({"role":"chat"}),
    );
    assert!(next(&st).is_null());
    st.fact(
        "a",
        5,
        "session.collaboration.updated",
        "human",
        json!({"role":"planner"}),
    );
    st.fact(
        "a",
        6,
        "session.mode.updated",
        "human",
        json!({"mode":"minimal"}),
    );
    assert!(
        next(&st).is_null(),
        "minimal must leave the same pending mail in the catalog"
    );
    st.fact(
        "a",
        7,
        "session.mode.updated",
        "human",
        json!({"mode":"full"}),
    );
    let job = next(&st);
    assert_eq!(job["memberId"], who);
    assert_eq!(job["requiresPlanner"], true);
    assert!(next(&st).is_null());
    let db = Connection::open(&st.c).unwrap();
    let bound: String = db
        .query_row(
            "SELECT wake_task FROM collab_external_inputs WHERE delivery=?",
            [delivered],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(job["taskId"], bound);
}

#[test]
fn journal_wakes_only_observed_sessions_and_restores_subscriptions_from_the_catalog() {
    let st = Store::new();
    let observed =
        |s: &str, kind: &str| journal_wake::observes(&st.s, &[json!({"sessionId":s,"type":kind})]);
    assert!(!observed("a", "run.settled"));
    st.save("lead", "native", None, Some("a"));
    assert!(observed("a", "run.settled"));
    assert!(observed("a", "session.mode.updated"));
    assert!(!observed("a", "ui.changed"));
    assert!(!observed("b", "message.committed"));
    assert!(!observed("b", "run.started"));
    // Reopening the same catalog with a fresh journal subscription index must
    // subscribe existing members without requiring them to register again.
    let reopened = st._root.path().join("reopened-journal");
    transaction(&st.c, &reopened, |_| Ok(())).unwrap();
    assert!(journal_wake::observes(
        &reopened,
        &[json!({"sessionId":"a","type":"run.waiting"})]
    ));

    st.save("member", "native", Some("lead"), None);
    let task = st.cmd(json!({"action":"task.create","projectId":"p","requestId":"test","memberId":"member","title":"Observe independent reviewer"}),false).unwrap();
    let attempt = task["attempts"][0]["id"].as_str().unwrap();
    transaction(&st.c,&st.s,|db| {
        db.execute("UPDATE collab_attempts SET session='review-session',status='running' WHERE id=?",[attempt])?;
        db.execute("INSERT INTO collab_evidence_reads(id,project,member,task,attempt,request,url,method,reason,origin,status,expires)
            VALUES('read','p','member',?,?,'read','https://example.org/','GET','read','{\"sessionId\":\"origin-session\"}','reviewing',0)",params![task["id"].as_str(),attempt])?;
        Ok(())
    }).unwrap();
    assert!(observed("review-session", "run.settled"));
    assert!(observed("origin-session", "input.queued"));
    assert!(observed("origin-session", "session.permissions.updated"));
    transaction(&st.c, &st.s, |db| {
        db.execute("UPDATE collab_members SET session=NULL WHERE id='lead'", [])?;
        db.execute(
            "UPDATE collab_attempts SET status='completed' WHERE id=?",
            [attempt],
        )?;
        db.execute("UPDATE collab_evidence_reads SET status='completed'", [])?;
        Ok(())
    })
    .unwrap();
    assert!(!observed("a", "run.settled"));
    assert!(!observed("review-session", "run.settled"));
    assert!(!observed("origin-session", "input.queued"));
}

#[test]
fn manual_and_one_shot_do_not_activate_and_uncertain_input_remains_reconcilable() {
    let st = Store::new();
    st.save("lead", "native", None, Some("a"));
    let manual = json!({"id":"manual","kind":"pi","name":"Manual","executable":"pi","launchMode":"manual","enabled":true});
    st.cmd(
        json!({"action":"registry.save","expectedRevision":0,"entity":manual}),
        false,
    )
    .unwrap();
    let one = json!({"id":"one","kind":"custom","name":"Echo","transport":"oneshot-stdio","executable":std::env::current_exe().unwrap(),"enabled":true});
    st.cmd(
        json!({"action":"registry.save","expectedRevision":0,"entity":one}),
        false,
    )
    .unwrap();
    for id in ["manual", "one"] {
        st.save(id, id, Some("lead"), None);
        send(&st, "a", id, id);
    }
    assert!(claimed_external(&st.c, &st.s).unwrap().is_none());
    let reg = json!({"id":"pi","kind":"pi","name":"Pi","enabled":true,"executable":"pi"});
    st.cmd(
        json!({"action":"registry.save","expectedRevision":0,"entity":reg}),
        false,
    )
    .unwrap();
    st.save("managed", "pi", Some("lead"), None);
    let first = send(&st, "a", "managed", "before restart");
    let job = claimed_external(&st.c, &st.s).unwrap().unwrap();
    assert_eq!(
        offer_external_mail(&st.c, &st.s, &job).unwrap()[0]["deliveryId"],
        first
    );
    recover_external(&st.c, &st.s).unwrap();
    assert!(claimed_external(&st.c, &st.s).unwrap().is_none());
    let db = Connection::open(&st.c).unwrap();
    let (state,ack):(String,bool)=db.query_row("SELECT i.state,d.ack FROM collab_external_inputs i JOIN collab_deliveries d ON d.id=i.delivery WHERE i.delivery=?",[&first],|r|Ok((r.get(0)?,r.get(1)?))).unwrap();
    assert_eq!((state, ack), ("uncertain".into(), false));
    assert_eq!(next(&st)["memberId"], "lead");
    let later = send(&st, "a", "managed", "new message");
    let another = claimed_external(&st.c, &st.s).unwrap().unwrap();
    let batch = offer_external_mail(&st.c, &st.s, &another).unwrap();
    assert_eq!(batch.len(), 1);
    assert_eq!(batch[0]["deliveryId"], later);
    let history = external_message(
        &st.c,
        &st.s,
        "p",
        "managed",
        &another.attempt_id,
        json!({"action":"message.recv"}),
    )
    .unwrap();
    assert_eq!(history["deliveries"][0]["deliveryId"], first);
}

#[test]
fn readiness_waits_in_the_editors_inbox_for_the_actual_assignment() {
    let st = Store::new();
    st.save("lead", "native", None, Some("a"));
    st.run_command(json!({"action":"registry.save","expectedRevision":0,
        "entity":{"id":"runner","kind":"codex","name":"Editor","executable":"codex","enabled":true}}), false);
    st.save("editor", "runner", Some("lead"), None);
    let notice = st.run_command(
        json!({"action":"message.send","sessionId":"a","projectId":"p",
        "requestId":"ready","to":["editor"],"type":"ready","text":"Ready to receive the draft"}),
        true,
    );
    assert!(claimed_external(&st.c, &st.s).unwrap().is_none());

    let task = st.run_command(
        json!({"action":"task.create","sessionId":"a","projectId":"p",
        "memberId":"editor","requestId":"edit","title":"Confirm the period, then send the draft"}),
        true,
    );
    let editor = claimed_external(&st.c, &st.s).unwrap().unwrap();
    assert_eq!(task["id"], editor.task_id);
    let batch = offer_external_mail(&st.c, &st.s, &editor).unwrap();
    assert_eq!(batch.len(), 1);
    assert_eq!(batch[0]["messageId"], notice["messageId"]);
    assert_eq!(
        model_message(&batch[0])["replyWith"],
        json!({"replyTo":notice["messageId"]})
    );
    resolve_external_mail(
        &st.c,
        &st.s,
        &editor,
        &[id(&batch[0], "deliveryId").unwrap().into()],
        ExternalMailReceipt::Accepted,
    )
    .unwrap();
    let exchange = |command| {
        external_message(&st.c, &st.s, "p", "editor", &editor.attempt_id, command).unwrap()
    };
    let handoff = exchange(
        json!({"action":"message.send","to":["lead"],"type":"handoff",
        "requestId":"submit","replyTo":notice["messageId"],"text":"Please proofread this draft"}),
    );
    let intake = st.run_command(
        json!({"action":"message.recv","projectId":"p","sessionId":"a"}),
        true,
    );
    let prompt = model_message(&intake["deliveries"][0]);
    assert_eq!(prompt["replyTo"], notice["messageId"]);
    assert_eq!(prompt["replyWith"], json!({"replyTo":handoff["messageId"]}));
    assert_eq!(
        exchange(
            json!({"action":"message.wait","replyTo":handoff["messageId"],
        "checkpoint":"Finish after proofreading"})
        )["waiting"],
        true
    );
    work::finish_external_with_release(&st.c, &st.s, &editor, "cancelled", "", true).unwrap();
    st.run_command(
        json!({"action":"message.send","sessionId":"a","projectId":"p",
        "requestId":"proofread","to":["editor"],"type":"handoff","text":"Approved",
        "replyTo":prompt["replyWith"]["replyTo"]}),
        true,
    );
    let resumed = claimed_external(&st.c, &st.s).unwrap().unwrap();
    assert_eq!(resumed.task_id, editor.task_id);
    let received = offer_external_mail(&st.c, &st.s, &resumed).unwrap();
    assert_eq!(received[0]["replyTo"], handoff["messageId"]);
    resolve_external_mail(
        &st.c,
        &st.s,
        &resumed,
        &[id(&received[0], "deliveryId").unwrap().into()],
        ExternalMailReceipt::Accepted,
    )
    .unwrap();
    finish_external(
        &st.c,
        &st.s,
        &resumed,
        "succeeded",
        "Proofread draft delivered",
    )
    .unwrap();
    assert!(claimed_external(&st.c, &st.s).unwrap().is_none());
}

#[test]
fn rejected_live_input_gets_one_new_wake_and_delivery_after_terminal_race_is_not_lost() {
    let st = Store::new();
    st.save("lead", "native", None, Some("a"));
    let reg =
        json!({"id":"codex","kind":"codex","name":"Codex","enabled":true,"executable":"codex"});
    st.cmd(
        json!({"action":"registry.save","expectedRevision":0,"entity":reg}),
        false,
    )
    .unwrap();
    st.save("worker", "codex", Some("lead"), None);
    st.cmd(json!({"action":"task.create","projectId":"p","requestId":"assigned","sessionId":"a","memberId":"worker","title":"original assignment"}),true).unwrap();
    let assigned = claimed_external(&st.c, &st.s).unwrap().unwrap();
    let late = send(&st, "a", "worker", "while executing");
    assert_eq!(
        offer_external_mail(&st.c, &st.s, &assigned).unwrap().len(),
        1
    );
    resolve_external_mail(
        &st.c,
        &st.s,
        &assigned,
        std::slice::from_ref(&late),
        ExternalMailReceipt::Rejected,
    )
    .unwrap();
    assert!(offer_external_mail(&st.c, &st.s, &assigned)
        .unwrap()
        .is_empty());
    finish_external(&st.c, &st.s, &assigned, "succeeded", "assignment").unwrap();
    let wake = claimed_external(&st.c, &st.s).unwrap().unwrap();
    assert_ne!(wake.task_id, assigned.task_id);
    assert_eq!(
        offer_external_mail(&st.c, &st.s, &wake).unwrap()[0]["deliveryId"],
        late
    );
    resolve_external_mail(&st.c, &st.s, &wake, &[late], ExternalMailReceipt::Accepted).unwrap();
    let racing = send(&st, "a", "worker", "end of vendor session");
    assert!(claimed_external(&st.c, &st.s).unwrap().is_none());
    finish_external(&st.c, &st.s, &wake, "succeeded", "read").unwrap();
    let next = claimed_external(&st.c, &st.s).unwrap().unwrap();
    assert_eq!(
        offer_external_mail(&st.c, &st.s, &next).unwrap()[0]["deliveryId"],
        racing
    );
}

#[test]
fn uncertain_first_page_remains_auditable_without_starving_checkpoint_resume() {
    let st = Store::new();
    st.save("lead", "native", None, Some("a"));
    let member = st.save("reader", "native", Some("lead"), Some("b"));
    transaction(&st.c,&st.s,|db| {
        for n in 0..=100 {
            let sent=mail::publish(db,"p",&json!({"messageId":format!("mail-{n}"),"from":"lead","to":["reader"],
                "type":"message","text":"report","tags":[],"replyTo":"request"}),None,None)?;
            if n<100 {
                db.execute("INSERT INTO collab_external_inputs(project,delivery,state) VALUES('p',?,'uncertain')",
                    [id(&sent["deliveries"][0],"deliveryId")?])?;
            }
        }
        let ordinary=mail::inbox(db,"p",&member,&json!({"replyTo":"request"}))?;
        assert_eq!(ordinary["deliveries"].as_array().unwrap().len(),100);
        assert_eq!(ordinary["deliveries"][0]["messageId"],"mail-0");
        let resume=mail::checkpoint_deliveries(db,"p",&member,&json!("request"))?;
        assert_eq!(resume.len(),1);
        assert_eq!(resume[0]["messageId"],"mail-100");
        Ok(())
    }).unwrap();
}

#[test]
fn handshake_completion_checks_attempt_authority_even_with_an_empty_mailbox() {
    for change_registration in [false, true] {
        let st = Store::new();
        let pi = json!({"id":"pi","kind":"pi","name":"Pi","executable":"pi","enabled":true});
        st.cmd(
            json!({"action":"registry.save","expectedRevision":0,"entity":pi}),
            false,
        )
        .unwrap();
        st.save("lead", "native", None, Some("a"));
        let mut member = st.save("reviewer", "pi", Some("lead"), None);
        let task=st.cmd(json!({"action":"task.create","projectId":"p","memberId":"reviewer","title":"check draft","requestId":"assign"}),false).unwrap();
        let job = claimed_external(&st.c, &st.s).unwrap().unwrap();
        assert!(offer_external_mail(&st.c, &st.s, &job).unwrap().is_empty());
        if change_registration {
            member["registrationId"] = json!("native");
            st.cmd(json!({"action":"member.save","projectId":"p","expectedRevision":1,"entity":member}),false).unwrap();
        } else {
            st.cmd(json!({"action":"task.cancel","projectId":"p","taskId":task["id"],"requestId":"cancel"}),false).unwrap();
        }
        assert_eq!(
            offer_external_mail(&st.c, &st.s, &job).unwrap_err(),
            "external_agent_cancelled"
        );
    }
}

#[test]
fn inbox_wake_resumes_its_own_checkpoint_with_fresh_vendor_history() {
    for (driver, writer_driver, interleave_scheduler) in [
        ("dsh", "codex", false),
        ("dsh", "codex", true),
        ("codex", "dsh", true),
    ] {
        let st = Store::new();
        for driver in ["dsh", "codex"] {
            st.run_command(
                json!({"action":"registry.save","expectedRevision":0,"entity":{
                "id":driver,"kind":driver,"name":driver,"executable":driver,"enabled":true}}),
                false,
            );
        }
        st.save("center", "native", None, Some("a"));
        st.save("investigator", driver, Some("center"), None);
        st.save("writer", writer_driver, Some("center"), None);
        st.fact("a", 1, "run.started", "busy", json!({"runtimeSnapshot":{}}));
        st.run_command(
            json!({"action":"task.create","projectId":"p","requestId":"initial","sessionId":"a",
            "memberId":"writer","title":"Ask the investigator about the acceptance rule",
            "consult":[{"member":"investigator","topic":"Acceptance rule"}]}),
            true,
        );
        let claim = || claimed_external(&st.c, &st.s).unwrap();
        let message = |job: &ExternalJob, command| {
            external_message(
                &st.c,
                &st.s,
                &job.project_id,
                &job.member_id,
                &job.attempt_id,
                command,
            )
            .unwrap()
        };
        let read = |job: &ExternalJob| {
            st.run_command(
                json!({"action":"attempt.read","projectId":"p",
            "taskId":job.task_id,"attemptId":job.attempt_id}),
                false,
            )
        };
        let writer = claim().unwrap();
        assert_eq!(writer.kind, writer_driver);
        let incoming = message(
            &writer,
            json!({"action":"message.send","to":["investigator"],
            "requestId":"consult","type":"question","text":"Which acceptance rule applies?"}),
        );
        let already_answered = message(
            &writer,
            json!({"action":"message.send","to":["investigator"],
            "requestId":"separate-question","type":"question","text":"Which version?"}),
        );
        let original = claim().expect("directed mail must wake DSH");
        assert_eq!(original.kind, driver);
        assert_eq!(read(&original)["task"]["inboxWake"], true);
        let offered = checkpoint_context::first_mail(&st.c, &st.s, &original).unwrap();
        assert!(offered[0].get("_checkpointQuestions").is_none());
        assert_eq!(offered.len(), 2);
        assert_eq!(offered[0]["messageId"], incoming["messageId"]);
        resolve_external_mail(
            &st.c,
            &st.s,
            &original,
            &offered
                .iter()
                .map(|m| m["deliveryId"].as_str().unwrap().to_owned())
                .collect::<Vec<_>>(),
            ExternalMailReceipt::Accepted,
        )
        .unwrap();

        message(
            &original,
            json!({"action":"message.send","requestId":"version-answer","to":["writer"],
            "type":"answer","replyTo":already_answered["messageId"],"text":"Version four"}),
        );
        let history = |session: &str, turn: &str| {
            let mut source = json!({"kind":"official","driver":driver,"sessionId":session});
            if driver == "codex" {
                source["turnId"] = json!(turn);
            }
            source
        };
        let old_source = history("first-session", "turn-first");
        bind_history(&st.c, &st.s, &original, &old_source).unwrap();
        // Older attempt data may contain an already rendered vendor item handle.
        Connection::open(&st.c).unwrap().execute(
            "UPDATE collab_attempts SET data=json_set(data,'$.deliveryItemId','first-item') WHERE id=?",
            [&original.attempt_id],
        ).unwrap();
        let question = message(
            &original,
            json!({"action":"message.send","to":["center"],
            "requestId":"escalate","type":"question","text":"Please confirm the acceptance rule"}),
        );
        let checkpoint = "R3";
        assert_eq!(
            message(
                &original,
                json!({"action":"message.wait","replyTo":question["messageId"],
            "checkpoint":checkpoint})
            )["waiting"],
            true
        );
        let note = send(&st, "a", "investigator", "a separate notice");
        assert!(
            claim().is_none(),
            "a notice alone must not consume the waiting task"
        );
        let reply = st.run_command(json!({"action":"message.send","sessionId":"a","projectId":"p",
            "requestId":"confirm","to":["investigator"],"replyTo":question["messageId"],"type":"answer",
            "text":"Apply rule R3."}),true);
        if interleave_scheduler {
            // Model the scheduler boundary: the continuation is ready before another runner scans mail.
            transaction(&st.c, &st.s, |db| mail::wake_waiters(db)).unwrap();
            next(&st);
        }
        let resumed = claim().expect("the DSH inbox task must resume on the matching answer");
        assert_eq!(
            resumed.task_id, original.task_id,
            "a generic inbox wake stole the scoped answer"
        );
        assert_ne!(resumed.attempt_id, original.attempt_id);
        assert!(resumed.prompt.contains(checkpoint));
        assert!(
            claim().is_none(),
            "the same worker cannot be acquired twice"
        );
        let before = read(&resumed);
        assert_eq!(before["task"]["attempts"].as_array().unwrap().len(), 2);
        assert_eq!(before["attempt"]["previousAttemptId"], original.attempt_id);
        assert_eq!(before["attempt"]["replyTo"], question["messageId"]);
        assert!(before["attempt"]["historySource"]["sessionId"].is_null());
        assert!(before["attempt"]["historySource"]["turnId"].is_null());
        assert!(before["attempt"]["deliveryItemId"].is_null());

        let new_source = history("second-session", "turn-second");
        bind_history(&st.c, &st.s, &resumed, &new_source).unwrap();
        // A consultation that expires after claim, during the vendor handshake, must not reach the first prompt.
        let expires = driver == "codex";
        if expires {
            finish_external(&st.c, &st.s, &writer, "succeeded", "Done").unwrap();
        }
        let batch = checkpoint_context::first_mail(&st.c, &st.s, &resumed).unwrap();
        let prior = batch[0]["_checkpointQuestions"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        if expires {
            assert!(prior.is_empty());
        } else {
            assert_eq!(prior,json!([{"from":"writer","messageId":incoming["messageId"],"type":"question",
                "text":"Which acceptance rule applies?","replyWith":{"action":"message.send","to":["writer"],
                "type":"answer","replyTo":incoming["messageId"]}}]).as_array().unwrap().as_slice());
            let mut reply_command = prior[0]["replyWith"].clone();
            reply_command["requestId"] = json!("resolved");
            reply_command["text"] = json!("Apply rule R3.");
            message(&resumed, reply_command);
        }
        assert!(!batch
            .iter()
            .any(|delivery| delivery["messageId"] == incoming["messageId"]));
        assert!(checkpoint_context::first_mail(&st.c, &st.s, &resumed)
            .unwrap()
            .is_empty());
        assert_eq!(
            batch.first().map(|m| &m["deliveryId"]),
            Some(&reply["deliveries"][0]["deliveryId"])
        );
        assert_eq!(batch[0]["replyTo"], question["messageId"]);
        assert_eq!(batch[0]["text"], "Apply rule R3.");
        assert!(offer_external_mail(&st.c, &st.s, &resumed)
            .unwrap()
            .is_empty());
        let receipts: Vec<_> = batch
            .iter()
            .map(|m| m["deliveryId"].as_str().unwrap().to_owned())
            .collect();
        for _ in 0..2 {
            resolve_external_mail(
                &st.c,
                &st.s,
                &resumed,
                &receipts,
                ExternalMailReceipt::Accepted,
            )
            .unwrap();
        }
        let first = read(&original);
        assert_eq!(first["attempt"]["historySource"], old_source);
        assert_eq!(first["attempt"]["deliveryItemId"], "first-item");
        let second = read(&resumed);
        assert_eq!(second["attempt"]["historySource"], new_source);
        let audit = st.run_command(json!({"action":"events.read","projectId":"p"}), false);
        for event_type in ["message.external.offered", "message.external.accepted"] {
            let events: Vec<_> = audit["events"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|e| {
                    e["type"] == event_type
                        && e["payload"]["deliveryId"] == reply["deliveries"][0]["deliveryId"]
                })
                .collect();
            assert_eq!(events.len(), 1);
            assert_eq!(events[0]["taskId"], original.task_id);
            assert_eq!(events[0]["attemptId"], resumed.attempt_id);
        }
        for kind in ["message.external.offered", "message.external.accepted"] {
            let original_receipts: Vec<_> = audit["events"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|event| {
                    event["type"] == kind
                        && event["payload"]["deliveryId"] == offered[0]["deliveryId"]
                })
                .collect();
            assert_eq!(original_receipts.len(), 1);
            assert_eq!(original_receipts[0]["attemptId"], original.attempt_id);
        }
        finish_external(&st.c, &st.s, &resumed, "succeeded", "The rule is R3.").unwrap();
        if !expires && receipts.contains(&note) {
            st.run_command(json!({"action":"task.create","projectId":"p","requestId":"different-task","memberId":"investigator",
                "title":"A separate assignment"}),false);
            let other = claim().expect("the next assignment can be claimed");
            assert_ne!(other.task_id, original.task_id);
            let another = checkpoint_context::first_mail(&st.c, &st.s, &other).unwrap();
            assert!(another
                .iter()
                .all(|m| m.get("_checkpointQuestions").is_none()));
            let deliveries: Vec<_> = another
                .iter()
                .map(|m| m["deliveryId"].as_str().unwrap().to_owned())
                .collect();
            resolve_external_mail(
                &st.c,
                &st.s,
                &other,
                &deliveries,
                ExternalMailReceipt::Accepted,
            )
            .unwrap();
            finish_external(&st.c, &st.s, &other, "succeeded", "Separate result").unwrap();
        }
        // The ordinary notice can accompany the reply or remain available for the next inbox pass.
        if !receipts.contains(&note) {
            let remaining = claim().expect("ordinary mail remains eligible");
            let rest = offer_external_mail(&st.c, &st.s, &remaining).unwrap();
            assert_eq!(rest.len(), 1);
            assert_eq!(rest[0]["deliveryId"], note);
        }
    }
}

#[test]
fn session_delete_requires_handoff_and_confirmed_external_checkpoint_release() {
    for released in [true, false] {
        let st = Store::new();
        st.run_command(
            json!({"action":"registry.save","expectedRevision":0,"entity":{
            "id":"agent","kind":"codex","name":"Agent","executable":"codex","enabled":true}}),
            false,
        );
        st.save("lead", "native", None, Some("a"));
        st.save("worker", "agent", Some("lead"), None);
        // The existing coordinator already receives the question and delivery;
        // this fixture is not exercising a second queued review/mailbox duty.
        st.fact(
            "a",
            1,
            "run.started",
            "already-reviewing",
            json!({"runtimeSnapshot":{}}),
        );
        st.run_command(
            json!({"action":"task.create","projectId":"p","sessionId":"a",
            "memberId":"worker","requestId":"assign","title":"Consult and resume"}),
            true,
        );
        let original = claimed_external(&st.c, &st.s).unwrap().unwrap();
        let external =
            |v| external_message(&st.c, &st.s, "p", "worker", &original.attempt_id, v).unwrap();
        let q = external(
            json!({"action":"message.send","requestId":"q","to":["lead"],
            "type":"question","text":"Which option?"}),
        );
        assert_eq!(
            external(json!({"action":"message.wait","replyTo":q["messageId"],
            "checkpoint":"continue after reply"}))["waiting"],
            true
        );
        let db = Connection::open(&st.c).unwrap();
        let scope = ["a".to_owned()];
        let check = || check_session_delete(&db, &scope, &st.s);
        assert!(check().unwrap_err().contains("waiting"));

        let answer = st.run_command(json!({"action":"message.send","sessionId":"a","projectId":"p",
            "requestId":"answer","to":["worker"],"replyTo":q["messageId"],"type":"answer","text":"Option A"}),true);
        let resumed = claimed_external(&st.c, &st.s).unwrap().unwrap();
        assert_eq!(resumed.task_id, original.task_id);
        assert_ne!(resumed.attempt_id, original.attempt_id);
        let batch = offer_external_mail(&st.c, &st.s, &resumed).unwrap();
        let delivery = answer["deliveries"][0]["deliveryId"].as_str().unwrap();
        assert_eq!(batch[0]["deliveryId"], delivery);
        resolve_external_mail(
            &st.c,
            &st.s,
            &resumed,
            &[delivery.to_owned()],
            ExternalMailReceipt::Accepted,
        )
        .unwrap();
        finish_external(&st.c, &st.s, &resumed, "succeeded", "Option A").unwrap();
        let waiting_for_release = check().unwrap_err();
        assert!(
            waiting_for_release.contains("External runner cleanup is unconfirmed"),
            "{waiting_for_release}"
        );
        assert!(waiting_for_release.contains(&original.attempt_id));

        finish_external_with_release(
            &st.c,
            &st.s,
            &original,
            "cancelled",
            "releasing parked process",
            released,
        )
        .unwrap();
        let task = work::task(&db, "p", &original.task_id).unwrap();
        assert_eq!(task["attempts"][0]["status"], "waiting");
        assert_eq!(task["attempts"][1]["result"], "Option A");
        assert_eq!(
            task["attempts"][0]["externalProcessRelease"],
            if released { "released" } else { "unconfirmed" }
        );
        if !released {
            assert_eq!(check().unwrap_err(), waiting_for_release);
            continue;
        }
        assert!(check().unwrap().is_empty());

        // Legacy attempts have no process receipt; only the same task's exact
        // historical handoff is accepted. A later success without it is not enough.
        let legacy = db.unchecked_transaction().unwrap();
        legacy.execute("UPDATE collab_attempts SET data=json_remove(data,'$.externalProcessRelease') WHERE id=?",
            [&original.attempt_id]).unwrap();
        assert!(check_session_delete(&legacy, &scope, &st.s)
            .unwrap()
            .is_empty());
        legacy.execute("UPDATE collab_events SET payload=json_set(payload,'$.replyTo','different-question')
            WHERE attempt=? AND type='attempt.queued'", [&resumed.attempt_id]).unwrap();
        let unmatched = check_session_delete(&legacy, &scope, &st.s).unwrap_err();
        assert!(unmatched.contains("waiting"));
        assert!(unmatched.contains(&original.attempt_id));
    }
}

#[test]
fn legacy_checkpoint_history_requires_an_owned_ancestor_with_the_same_turn() {
    for status in ["failed", "queued"] {
        let st = Store::new();
        st.fact(
            "a",
            1,
            "run.started",
            "busy",
            json!({"runtimeSnapshot":{"collaborationRole":"planner"}}),
        );
        st.run_command(
            json!({"action":"coordinator.bind","projectId":"p","sessionId":"a","runId":"busy"}),
            true,
        );
        st.run_command(
            json!({"action":"registry.save","expectedRevision":0,"entity":{
            "id":"official","kind":"codex","name":"Codex","enabled":true,"executable":"codex"}}),
            false,
        );
        st.save("worker", "official", Some("coordinator-a"), None);
        let directed = st.run_command(
            json!({"action":"message.send","projectId":"p","sessionId":"a","runId":"busy",
            "requestId":"investigate","to":["worker"],"text":"Please investigate"}),
            true,
        );
        let delivered = directed["deliveries"][0]["deliveryId"]
            .as_str()
            .unwrap()
            .to_owned();
        let first = claimed_external(&st.c, &st.s).unwrap().unwrap();
        assert_eq!(first.owner_session.as_deref(), Some("a"));
        let source = json!({"kind":"official","driver":"codex","sessionId":"original-session","turnId":"original-turn"});
        bind_history(&st.c, &st.s, &first, &source).unwrap();
        assert_eq!(
            offer_external_mail(&st.c, &st.s, &first).unwrap()[0]["deliveryId"],
            delivered
        );
        resolve_external_mail(
            &st.c,
            &st.s,
            &first,
            &[delivered],
            ExternalMailReceipt::Accepted,
        )
        .unwrap();
        let message = |v| {
            external_message(
                &st.c,
                &st.s,
                &first.project_id,
                &first.member_id,
                &first.attempt_id,
                v,
            )
            .unwrap()
        };
        let question = message(
            json!({"action":"message.send","requestId":"ask","to":["coordinator-a"],"text":"Which rule?"}),
        );
        message(
            json!({"action":"message.wait","replyTo":question["messageId"],"checkpoint":"Use the reply"}),
        );
        st.run_command(json!({"action":"message.send","projectId":"p","sessionId":"a","runId":"busy","requestId":"answer","to":["worker"],
            "replyTo":question["messageId"],"type":"answer","text":"R3"}),true);
        transaction(&st.c, &st.s, |db| mail::wake_waiters(db)).unwrap();

        let read = |attempt: &str| {
            st.run_command(
                json!({"action":"attempt.read","projectId":"p","scopeSessionId":"a",
            "memberId":"worker","taskId":first.task_id,"attemptId":attempt}),
                false,
            )
        };
        let continuation = read(&first.attempt_id)["task"]["attempts"][1]["id"]
            .as_str()
            .unwrap()
            .to_owned();
        let db = Connection::open(&st.c).unwrap();
        // Recreate the on-disk rows produced by a pre-fix binary. The source route
        // itself was minted through bind_history while the original attempt ran.
        db.execute("UPDATE collab_attempts SET data=json_set(data,'$.deliveryItemId','original-item') WHERE id=?",[&first.attempt_id]).unwrap();
        db.execute("UPDATE collab_attempts SET data=json_set(data,'$.historySource',json(?),'$.deliveryItemId','original-item','$.status',?),status=? WHERE id=?",
            params![source.to_string(),status,status,continuation]).unwrap();
        db.execute(
            "UPDATE collab_tasks SET data=json_set(data,'$.status',?),status=? WHERE id=?",
            params![status, status, first.task_id],
        )
        .unwrap();
        let read_tool = || {
            st.cmd(json!({"action":"attempt.tool.read","projectId":"p","scopeSessionId":"a","memberId":"worker",
            "taskId":first.task_id,"attemptId":continuation,"itemId":"original-item","part":"output"}),false)
        };
        let before = read(&continuation);
        assert_eq!(before["attempt"]["historySource"]["kind"], "unavailable");
        assert!(before["attempt"]["deliveryItemId"].is_null());
        assert_eq!(read(&first.attempt_id)["attempt"]["historySource"], source);
        // The official history reader must never receive this predecessor's handle.
        match read_tool() {
            Ok(result) => assert!(result.get("_historyAttempt").is_none()),
            Err(err) => assert!(err.to_string().contains("Unknown")),
        }
        let raw: String = db
            .query_row(
                "SELECT data->>'$.historySource.sessionId' FROM collab_attempts WHERE id=?",
                [&continuation],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(raw, "original-session");
        if status == "failed" {
            db.execute("UPDATE collab_attempts SET data=json_set(data,'$.result','Actual fault') WHERE id=?",[&continuation]).unwrap();
            let failed = read(&continuation);
            assert_eq!(failed["attempt"]["status"], "failed");
            assert_eq!(failed["attempt"]["result"], "Actual fault");
            assert_eq!(failed["attempt"]["historySource"]["reason"], "missing");
            // Historical clients may legitimately bind another turn within one thread.
            db.execute("UPDATE collab_attempts SET data=json_set(data,'$.historySource.turnId','different') WHERE id=?",[&continuation]).unwrap();
            assert_eq!(
                read(&continuation)["attempt"]["historySource"]["turnId"],
                "different"
            );
            db.execute("UPDATE collab_attempts SET data=json_set(data,'$.historySource.turnId','original-turn') WHERE id=?",[&continuation]).unwrap();
            db.execute(
                "DELETE FROM collab_vendor_routes WHERE attempt=?",
                [&first.attempt_id],
            )
            .unwrap();
            assert_eq!(read(&continuation)["attempt"]["historySource"], source);
        } else {
            assert_eq!(before["attempt"]["historySource"]["reason"], "pending");
            let resumed = claimed_external(&st.c, &st.s).unwrap().unwrap();
            assert_eq!(resumed.attempt_id, continuation);
            let own = json!({"kind":"official","driver":"codex","sessionId":"new-session","turnId":"new-turn"});
            bind_history(&st.c, &st.s, &resumed, &own).unwrap();
            assert_eq!(read(&continuation)["attempt"]["historySource"], own);
            assert_eq!(read(&first.attempt_id)["attempt"]["historySource"], source);
        }
    }
}

#[test]
fn accepted_task_answer_is_referenced_without_a_second_delivery_and_resumes_legacy_waits() {
    let restore = |revoke_planner: bool| {
        let st = Store::new();
        st.run_command(
            json!({"action":"registry.save","expectedRevision":0,
        "entity":{"id":"codex","kind":"codex","name":"Codex","executable":"codex","enabled":true}}),
            false,
        );
        st.save("lead", "native", None, Some("a"));
        st.save("worker", "codex", Some("lead"), None);
        st.fact("a", 1, "run.started", "busy", json!({"runtimeSnapshot":{}}));
        let task = st.run_command(
            json!({"action":"task.create","projectId":"p","sessionId":"a",
        "requestId":"assign","memberId":"worker","title":"Consult lead"}),
            true,
        );
        let claim = || claimed_external(&st.c, &st.s).unwrap().unwrap();
        let j = claim();
        let cmd = |j: &ExternalJob, v| {
            external_message(&st.c, &st.s, "p", "worker", &j.attempt_id, v).unwrap()
        };
        let q = cmd(
            &j,
            json!({"action":"message.send","requestId":"q","to":["lead"],"type":"question","text":"Which name?"}),
        );
        let answer=st.run_command(json!({"action":"message.send","sessionId":"a","projectId":"p","requestId":"ans",
        "to":["worker"],"replyTo":q["messageId"],"type":"answer","text":"private, verified answer"}),true);
        let d = answer["deliveries"][0]["deliveryId"].as_str().unwrap();
        let wait = json!({"action":"message.wait","replyTo":q["messageId"],"checkpoint":"return the answer"});
        let batch = offer_external_mail(&st.c, &st.s, &j).unwrap();
        assert_eq!(batch[0]["messageId"], answer["messageId"]);
        resolve_external_mail(
            &st.c,
            &st.s,
            &j,
            &[d.to_owned()],
            ExternalMailReceipt::Accepted,
        )
        .unwrap();

        // Reconstruct an older installation which parked despite already having this reply.
        transaction(&st.c, &st.s, |db| {
            let t = work::task(db, "p", &j.task_id)?;
            let mut a = work::current_attempt(&t)?.clone();
            a["replyTo"] = q["messageId"].clone();
            a["checkpoint"] = wait["checkpoint"].clone();
            work::set_status(db, "p", &t, a, "waiting", &json!({}))?;
            Ok(())
        })
        .unwrap();
        if revoke_planner {
            let db = Connection::open(&st.c).unwrap();
            db.execute(
                "UPDATE collab_tasks SET data=json_set(data,'$.inboxWake',json('true')) WHERE id=?",
                [&j.task_id],
            )
            .unwrap();
            db.execute("UPDATE collab_members SET data=json_set(data,'$.plannerMandate',json('true')) WHERE project='p' AND id='worker'", []).unwrap();
            assert!(claimed_external(&st.c, &st.s).unwrap().is_none());
            assert!(claimed_external(&st.c, &st.s).unwrap().is_none());
            let cancelled = work::task(&db, "p", &j.task_id).unwrap();
            assert_eq!(cancelled["status"], "cancelled");
            assert_eq!(cancelled["attempts"].as_array().unwrap().len(), 2);
            return;
        }
        let restored = claim();
        assert_ne!(j.attempt_id, restored.attempt_id);
        assert_eq!(j.task_id, restored.task_id);
        assert!(restored.prompt.contains("private, verified answer"));
        assert!(checkpoint_context::first_mail(&st.c, &st.s, &restored)
            .unwrap()
            .is_empty());
        let inspect = || {
            st.run_command(
                json!({"action":"attempt.read","sessionId":"a","projectId":"p",
        "taskId":task["id"],"attemptId":restored.attempt_id}),
                true,
            )
        };
        let corroboration = inspect();
        let proof = &corroboration["consultationReceipts"][0];
        assert_eq!(proof["questionId"], q["messageId"]);
        assert_eq!(proof["answerId"], answer["messageId"]);
        assert_eq!(proof["receivedAttemptId"], j.attempt_id);
        assert!(!proof.to_string().contains("private, verified answer"));
        assert!(corroboration["communications"].is_null());
        for _ in 0..2 {
            let witnessed = cmd(&restored, wait.clone());
            assert_eq!(witnessed["waiting"], false);
            assert_eq!(witnessed["deliveries"][0]["messageId"], answer["messageId"]);
            assert_eq!(
                witnessed["deliveries"][0]["acceptedInAttemptId"],
                j.attempt_id
            );
        }
        let db = Connection::open(&st.c).unwrap();
        let count = |kind: &str| {
            db.query_row("SELECT count(*) FROM collab_events WHERE project='p' AND type=? AND payload->>'$.deliveryId'=?",
        params![kind,d],|r|r.get::<_,i64>(0)).unwrap()
        };
        assert_eq!(count("message.external.offered"), 1);
        assert_eq!(count("message.external.accepted"), 1);
        assert_eq!(count("attempt.answer.referenced"), 1);
        let unrelated = json!({"id":"different-task","memberId":"worker"});
        assert!(mail::accepted_answer(
            &db,
            "p",
            &unrelated,
            q["messageId"].as_str().unwrap(),
            None
        )
        .unwrap()
        .is_none());
        let wrong = json!({"id":j.task_id,"memberId":"lead"});
        assert!(
            mail::accepted_answer(&db, "p", &wrong, q["messageId"].as_str().unwrap(), None)
                .unwrap()
                .is_none()
        );
        db.execute(
            "INSERT INTO collab_withdrawals(project,delivery,reason) VALUES('p',?,'withdrawn')",
            [d],
        )
        .unwrap();
        assert!(inspect()["consultationReceipts"].is_null());
        assert_eq!(cmd(&restored, wait)["waiting"], true);
    };
    restore(false);
    restore(true);
}

#[test]
fn a_released_checkpoint_allows_a_peer_question_without_losing_its_reply() {
    for kind in ["question", "status", "ready"] {
        released_checkpoint_exchange(kind);
    }
}

fn released_checkpoint_exchange(kind: &str) {
    let st = Store::new();
    st.run_command(
        json!({"action":"registry.save","expectedRevision":0,
        "entity":{"id":"runner","kind":"dsh","name":"Writer","executable":"dsh","enabled":true}}),
        false,
    );
    st.save("lead", "native", None, Some("a"));
    st.save("writer", "runner", Some("lead"), None);
    st.fact(
        "a",
        1,
        "run.started",
        "working",
        json!({"runtimeSnapshot":{}}),
    );
    st.run_command(
        json!({"action":"task.create","projectId":"p","sessionId":"a","memberId":"writer",
        "requestId":"assign","title":"Draft the label"}),
        true,
    );
    let claim = || claimed_external(&st.c, &st.s).unwrap();
    let original = claim().unwrap();
    let call = |v| external_message(&st.c, &st.s, "p", "writer", &original.attempt_id, v).unwrap();
    let question = call(
        json!({"action":"message.send","to":["lead"],"requestId":"details","type":kind,"text":"Ready for the time"}),
    );
    let read_letter = || {
        let inbox = st.run_command(
            json!({"action":"message.recv","projectId":"p","sessionId":"a"}),
            true,
        );
        model_message(&inbox["deliveries"][0])
    };
    if kind == "status" {
        assert_eq!(
            read_letter(),
            json!({"type":"status","text":"Ready for the time"})
        );
    }
    assert_eq!(
        call(
            json!({"action":"message.wait","replyTo":question["messageId"],"checkpoint":"write the final label"})
        )["waiting"],
        true
    );

    let letter = read_letter();
    assert_eq!(letter["type"], kind);
    assert_eq!(letter["replyWith"]["replyTo"], question["messageId"]);
    if kind == "status" {
        assert_eq!(
            letter["replyWith"],
            json!({"replyTo":question["messageId"]})
        );
    }
    let peer_question = st.run_command(json!({"action":"message.send","projectId":"p","sessionId":"a",
        "requestId":"other-question","type":"question","to":["writer"],"text":"Who reviews a second exhibit?"}), true);
    let independent = peer_question["deliveries"][0]["deliveryId"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(
        claim().is_none(),
        "the original process has not confirmed release"
    );
    work::finish_external_with_release(&st.c, &st.s, &original, "cancelled", "", true).unwrap();
    let other = claim().expect("unrelated mail should reach the idle member");
    assert_ne!(other.task_id, original.task_id);
    let batch = offer_external_mail(&st.c, &st.s, &other).unwrap();
    assert_eq!(batch.len(), 1);
    assert_eq!(batch[0]["deliveryId"], independent);
    resolve_external_mail(
        &st.c,
        &st.s,
        &other,
        &[independent],
        ExternalMailReceipt::Accepted,
    )
    .unwrap();

    let answer = st.run_command(
        json!({"action":"message.send","sessionId":"a","projectId":"p","requestId":"time",
        "to":["writer"],"type":"handoff","replyTo":letter["replyWith"]["replyTo"],"text":"Evening"}),
        true,
    );
    assert!(
        claim().is_none(),
        "a second process must wait for the active turn"
    );
    let delivery = &answer["deliveries"][0]["deliveryId"];
    let other_inbox = external_message(
        &st.c,
        &st.s,
        "p",
        "writer",
        &other.attempt_id,
        json!({"action":"message.recv"}),
    )
    .unwrap();
    assert!(!other_inbox["deliveries"]
        .as_array()
        .unwrap()
        .iter()
        .any(|m| &m["deliveryId"] == delivery));
    assert!(external_message(
        &st.c,
        &st.s,
        "p",
        "writer",
        &other.attempt_id,
        json!({"action":"message.ack","deliveryId":delivery})
    )
    .is_err());
    work::finish_external_with_release(&st.c, &st.s, &other, "succeeded", "reviewed", true)
        .unwrap();
    let resumed = claim().expect("the matching answer belongs to the checkpoint");
    assert_eq!(resumed.task_id, original.task_id);
    assert!(resumed.prompt.contains("write the final label"));
    let batch = offer_external_mail(&st.c, &st.s, &resumed).unwrap();
    assert_eq!(batch.len(), 1);
    assert_eq!(batch[0]["messageId"], answer["messageId"]);
}

fn cluster_coordinator() -> Store {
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
        json!({"messageId":"exhibit","role":"user","content":"Coordinate the exhibit"}),
    );
    st.fact(
        "a",
        3,
        "run.started",
        "plan",
        json!({"inputMessageId":"exhibit","runtimeSnapshot":{"collaborationRole":"planner"}}),
    );
    st.run_command(
        json!({"action":"team.activate","projectId":"p","scopeSessionId":"a"}),
        false,
    );
    st.run_command(json!({"action":"team.setCustomizationPolicy","projectId":"p","scopeSessionId":"a","requestId":"allow","enabled":true}),false);
    st.run_command(
        json!({"action":"registry.save","expectedRevision":0,
        "entity":{"id":"cli","kind":"codex","name":"CLI","executable":"codex","enabled":true}}),
        false,
    );
    st
}

fn cluster_command(st: &Store, mut command: Value) -> Value {
    command["projectId"] = json!("p");
    command["sessionId"] = json!("a");
    command["runId"] = json!("plan");
    st.run_command(command, true)
}

#[test]
fn external_auto_offer_keeps_queued_and_live_letters_with_their_human_order() {
    let st = cluster_coordinator();
    cluster_command(
        &st,
        json!({"action":"member.createForSession","registrationId":"cli","name":"editor","firstWork":"inbox","requestId":"editor"}),
    );
    st.fact(
        "a",
        4,
        "message.committed",
        "",
        json!({"messageId":"second","role":"user","content":"Second label"}),
    );
    st.fact(
        "a",
        5,
        "run.started",
        "second",
        json!({"inputMessageId":"second","runtimeSnapshot":{"collaborationRole":"planner"}}),
    );
    let mail = |run: &str, key: &str| {
        st.run_command(
            json!({"action":"message.send","projectId":"p","sessionId":"a","runId":run,
            "type":"question","to":["editor"],"requestId":key,"text":key}),
            true,
        )["deliveries"][0]["deliveryId"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    let a = mail("plan", "a");
    let b = mail("second", "b");
    let first = claimed_external(&st.c, &st.s).unwrap().unwrap();
    let b2 = mail("second", "b2");
    let a2 = mail("plan", "a2");
    let take = |job: &ExternalJob, expected: &[String]| {
        let batch = offer_external_mail(&st.c, &st.s, job).unwrap();
        let got: Vec<_> = batch
            .iter()
            .map(|row| id(row, "deliveryId").unwrap())
            .collect();
        assert_eq!(got, expected);
        resolve_external_mail(&st.c, &st.s, job, expected, ExternalMailReceipt::Accepted).unwrap();
        finish_external(&st.c, &st.s, job, "succeeded", "Read letters").unwrap();
    };
    take(&first, &[a, a2]);
    let second = claimed_external(&st.c, &st.s).unwrap().unwrap();
    assert_ne!(first.task_id, second.task_id);
    let db = Connection::open(&st.c).unwrap();
    assert_eq!(
        work::task(&db, "p", &second.task_id).unwrap()["userRequest"]["messageId"],
        "second"
    );
    take(&second, &[b, b2]);
    assert!(claimed_external(&st.c, &st.s).unwrap().is_none());
}

#[test]
fn queued_work_cannot_take_an_investigations_notice_for_the_same_order() {
    let st = cluster_coordinator();
    let create = |name: &str| {
        cluster_command(
            &st,
            json!({"action":"member.createForSession","registrationId":"cli",
            "name":name,"requestId":name}),
        )
    };
    let reviewer = create("reviewer");
    create("writer");
    for member in ["writer", "reviewer"] {
        st.run_command(
            json!({"action":"task.create","projectId":"p","sessionId":"a","runId":"plan",
            "member":member,"title":member,"requestId":format!("job-{member}"),
            "failureReviewerId":if member=="writer" {reviewer["id"].clone()} else {Value::Null}}),
            true,
        );
    }
    let writer = claimed_external(&st.c, &st.s).unwrap().unwrap();
    finish_external(&st.c, &st.s, &writer, "failed", "write failed").unwrap();
    let queued = claimed_external(&st.c, &st.s).unwrap().unwrap();
    assert_eq!(queued.member_id, reviewer["id"]);
    let db = Connection::open(&st.c).unwrap();
    assert_eq!(
        work::task(&db, "p", &queued.task_id).unwrap()["title"],
        "reviewer"
    );
    assert!(offer_external_mail(&st.c, &st.s, &queued)
        .unwrap()
        .is_empty());
    finish_external(&st.c, &st.s, &queued, "succeeded", "done").unwrap();
    let investigation = claimed_external(&st.c, &st.s).unwrap().unwrap();
    let batch = offer_external_mail(&st.c, &st.s, &investigation).unwrap();
    assert_eq!(batch.len(), 1);
    assert_eq!(batch[0]["supervisionNotice"], true);
    assert_eq!(batch[0]["resultRef"]["attemptId"], writer.attempt_id);
}

#[test]
fn external_auto_offer_binds_failure_notices_to_their_investigation_across_orders() {
    let st = cluster_coordinator();
    let create = |name: &str| {
        cluster_command(
            &st,
            json!({"action":"member.createForSession","registrationId":"cli",
            "name":name,"requestId":name}),
        )
    };
    let reviewer = create("reviewer");
    create("writer");
    st.fact(
        "a",
        4,
        "message.committed",
        "",
        json!({"messageId":"second","role":"user","content":"Second label"}),
    );
    st.fact(
        "a",
        5,
        "run.started",
        "second",
        json!({"inputMessageId":"second","runtimeSnapshot":{"collaborationRole":"planner"}}),
    );
    let fail = |run: &str| {
        st.run_command(
            json!({"action":"task.create","projectId":"p","sessionId":"a","runId":run,
            "member":"writer","title":"Write","requestId":run,"failureReviewerId":reviewer["id"]}),
            true,
        );
        let job = claimed_external(&st.c, &st.s).unwrap().unwrap();
        finish_external(&st.c, &st.s, &job, "failed", run).unwrap();
        job
    };
    let first = fail("plan");
    let review = claimed_external(&st.c, &st.s).unwrap().unwrap();
    assert_eq!(review.member_id, reviewer["id"]);
    let second = fail("second");
    let db = Connection::open(&st.c).unwrap();
    for (job, order) in [(&first, "exhibit"), (&second, "second")] {
        assert_eq!(
            work::task(&db, "p", &job.task_id).unwrap()["userRequest"]["messageId"],
            order
        );
    }
    // A stale attempt binding must not consume either notification.
    let bind = |attempt: &str| {
        db.execute("UPDATE collab_tasks SET data=json_set(data,'$.supervises.attemptId',?) WHERE project='p' AND id=?",
            params![attempt,review.task_id]).unwrap();
    };
    bind(&second.attempt_id);
    assert!(offer_external_mail(&st.c, &st.s, &review)
        .unwrap()
        .is_empty());
    bind(&first.attempt_id);
    let take = |review: &ExternalJob, failed: &ExternalJob| {
        let batch = offer_external_mail(&st.c, &st.s, review).unwrap();
        assert_eq!(batch.len(), 1);
        assert_eq!(batch[0]["supervisionNotice"], true);
        assert_eq!(batch[0]["resultRef"]["taskId"], failed.task_id);
        assert_eq!(batch[0]["resultRef"]["attemptId"], failed.attempt_id);
        resolve_external_mail(
            &st.c,
            &st.s,
            review,
            &[id(&batch[0], "deliveryId").unwrap().to_owned()],
            ExternalMailReceipt::Accepted,
        )
        .unwrap();
        finish_external(&st.c, &st.s, review, "succeeded", "Reviewed").unwrap();
    };
    take(&review, &first);
    let next = claimed_external(&st.c, &st.s).unwrap().unwrap();
    assert_eq!(next.member_id, review.member_id);
    take(&next, &second);
}

#[test]
fn handed_off_checkpoint_retires_only_after_its_worker_releases() {
    let st = cluster_coordinator();
    let member = cluster_command(
        &st,
        json!({"action":"member.createForSession","registrationId":"cli","name":"editor","requestId":"editor"}),
    );
    cluster_command(
        &st,
        json!({"action":"task.create","member":"editor","title":"Ask and edit","requestId":"assignment"}),
    );
    let first = claimed_external(&st.c, &st.s).unwrap().unwrap();
    let ask = |v| {
        external_message(
            &st.c,
            &st.s,
            &first.project_id,
            &first.member_id,
            &first.attempt_id,
            v,
        )
        .unwrap()
    };
    let question = ask(
        json!({"action":"message.send","type":"question","to":[member["managerId"]],"requestId":"ask","text":"Which title?"}),
    );
    assert_eq!(
        ask(
            json!({"action":"message.wait","replyTo":question["messageId"],"checkpoint":"Use the title"})
        )["waiting"],
        true
    );
    cluster_command(
        &st,
        json!({"action":"message.send","type":"answer","to":["editor"],"replyTo":question["messageId"],"requestId":"answer","text":"Morning"}),
    );
    let second = claimed_external(&st.c, &st.s).unwrap().unwrap();
    assert_eq!(first.task_id, second.task_id);
    let batch = offer_external_mail(&st.c, &st.s, &second).unwrap();
    resolve_external_mail(
        &st.c,
        &st.s,
        &second,
        &[id(&batch[0], "deliveryId").unwrap().to_owned()],
        ExternalMailReceipt::Accepted,
    )
    .unwrap();
    finish_external(&st.c, &st.s, &second, "succeeded", "Morning").unwrap();
    let removal = || {
        st.run_command(
            json!({"action":"registry.remove.preview","id":"cli","expectedRevision":1}),
            false,
        )
    };
    assert!(removal()["references"]
        .as_array()
        .unwrap()
        .iter()
        .any(|r| r["id"] == first.attempt_id));
    let pending=st.run_command(json!({"action":"member.retire","projectId":"p","scopeSessionId":"a","memberId":first.member_id,
        "requestId":"retire","policy":"stop","expectedRevision":1}),false);
    assert_eq!(pending["state"], "stopping");
    assert_eq!(
        pending["affectedAttempts"][0]["attemptId"],
        first.attempt_id
    );
    finish_external(&st.c, &st.s, &first, "cancelled", "parked process released").unwrap();
    assert_eq!(removal()["status"], "ready");
    let db = Connection::open(&st.c).unwrap();
    let task = work::task(&db, "p", &first.task_id).unwrap();
    assert_eq!(task["attempts"][0]["status"], "waiting");
    assert_eq!(task["attempts"][1]["status"], "succeeded");
}

#[test]
fn cluster_early_mistyped_handoff_waits_for_its_assignment_while_an_independent_recipient_runs() {
    let st = cluster_coordinator();
    for (name, first) in [("editor", None), ("proof", Some("inbox")), ("writer", None)] {
        let mut create = json!({"action":"member.createForSession","registrationId":"cli","name":name,"requestId":name});
        if let Some(first) = first {
            create["firstWork"] = json!(first);
        }
        if name == "writer" {
            create["contacts"] = json!(["editor", "proof"]);
        }
        cluster_command(&st, create);
    }
    cluster_command(
        &st,
        json!({"action":"task.create","member":"writer","title":"Prepare","requestId":"start-writer"}),
    );
    let writer = claimed_external(&st.c, &st.s).unwrap().unwrap();
    let send = |to, key| {
        external_message(&st.c,&st.s,&writer.project_id,&writer.member_id,&writer.attempt_id,
        json!({"action":"message.send","to":[to],"type":"handoff","requestId":key,"text":"same opaque payload"})).unwrap()
    };
    let early = send("editor", "ready-as-handoff");
    let notice = cluster_command(&st, json!({"action":"message.recv"}))["deliveries"]
        .as_array()
        .unwrap()
        .clone();
    assert_eq!(notice.len(), 1);
    assert_eq!(notice[0]["type"], "assignment.required");
    assert_eq!(notice[0]["from"], "@host");
    assert_eq!(notice[0]["sourceMessageId"], early["messageId"]);
    assert!(!notice[0]["text"]
        .as_str()
        .unwrap()
        .contains("same opaque payload"));
    cluster_command(
        &st,
        json!({"action":"message.ack","deliveryId":notice[0]["deliveryId"]}),
    );
    assert_eq!(
        send("editor", "ready-as-handoff")["messageId"],
        early["messageId"]
    );
    assert!(
        cluster_command(&st, json!({"action":"message.recv"}))["deliveries"]
            .as_array()
            .unwrap()
            .is_empty()
    );

    assert!(
        claimed_external(&st.c, &st.s).unwrap().is_none(),
        "an early letter started a second editorial mandate"
    );
    let independent = send("proof", "independent");
    let proof = claimed_external(&st.c, &st.s).unwrap().unwrap();
    assert!(proof.inbox_wake);
    assert_eq!(
        offer_external_mail(&st.c, &st.s, &proof).unwrap()[0]["messageId"],
        independent["messageId"]
    );
    let task = cluster_command(
        &st,
        json!({"action":"task.create","member":"editor","title":"Ask for the period","requestId":"start-editor"}),
    );
    let editor = claimed_external(&st.c, &st.s).unwrap().unwrap();
    assert_eq!(task["id"], editor.task_id);
    for job in [&editor, &proof] {
        assert!(job.prompt.contains("For text and mailbox assignments"));
        assert!(job.prompt.contains("project_mailbox with member.contacts"));
        assert!(job
            .prompt
            .contains("Use workspace tools only for requested file work"));
    }
    let batch = offer_external_mail(&st.c, &st.s, &editor).unwrap();
    assert_eq!(batch.len(), 1);
    assert_eq!(batch[0]["messageId"], early["messageId"]);
    resolve_external_mail(
        &st.c,
        &st.s,
        &editor,
        &[id(&batch[0], "deliveryId").unwrap().into()],
        ExternalMailReceipt::Accepted,
    )
    .unwrap();
    assert!(claimed_external(&st.c, &st.s).unwrap().is_none());
    // The earlier order's editor assignment must not unlock a later order's letter.
    finish_external(&st.c, &st.s, &writer, "succeeded", "first order done").unwrap();
    finish_external(&st.c, &st.s, &editor, "succeeded", "first order done").unwrap();
    st.fact(
        "a",
        4,
        "message.committed",
        "",
        json!({"messageId":"next","role":"user","content":"Second exhibit"}),
    );
    st.fact(
        "a",
        5,
        "run.started",
        "second",
        json!({"inputMessageId":"next","runtimeSnapshot":{"collaborationRole":"planner"}}),
    );
    st.run_command(json!({"projectId":"p","sessionId":"a","runId":"second","action":"task.create","member":"writer","title":"Prepare the next exhibit","requestId":"writer-two"}),true);
    let next_writer = claimed_external(&st.c, &st.s).unwrap().unwrap();
    external_message(&st.c,&st.s,&next_writer.project_id,&next_writer.member_id,&next_writer.attempt_id,
        json!({"action":"message.send","to":["editor"],"type":"handoff","requestId":"ready-two","text":"same opaque payload"})).unwrap();
    assert!(claimed_external(&st.c, &st.s).unwrap().is_none());
}

fn reviewed_cluster() -> Store {
    let st = cluster_coordinator();
    let worker = cluster_command(
        &st,
        json!({"action":"member.createForSession","registrationId":"cli","name":"writer","requestId":"writer"}),
    );
    st.save("critic", "native", opt(&worker, "managerId"), None);
    st
}

#[test]
fn cluster_acceptance_does_not_turn_opinions_or_message_reviews_into_deliveries() {
    let st = reviewed_cluster();
    let opinion = cluster_command(
        &st,
        json!({"action":"task.opinion","reviewerId":"critic",
        "proposal":"Check the label","requestId":"ask"}),
    );
    let job = opinion_tests::isolated(&st);
    assert_eq!(job["taskId"], opinion["id"]);
    opinion_tests::finish(&st, &job, "Check the dates too.");
    st.run_command(json!({"action":"reviewRoute.save","projectId":"p","scopeSessionId":"a",
        "expectedRevision":0,"entity":{"messageType":"plan.changed","enabled":true,"reviewerId":"critic"}}),false);
    let letter = cluster_command(
        &st,
        json!({"action":"message.send","to":["writer"],
        "type":"plan.changed","text":"Check dates","requestId":"letter"}),
    );
    assert_eq!(letter["status"], "pending_review");
    assert_eq!(letter["deliveries"], json!([]));
    let accept = |key| cluster_command(&st, json!({"action":"project.accept","requestId":key}));
    let empty =
        json!({"accepted":false,"requiredCount":0,"pending":[],"reason":"no_required_deliveries"});
    assert_eq!(accept("only-reviews"), empty);
    let job = opinion_tests::isolated(&st);
    assert_eq!(job["taskId"], letter["reviewTaskId"]);
    opinion_tests::finish(
        &st,
        &job,
        r#"{"decision":"pass","reason":"Dates verified"}"#,
    );
    assert_eq!(accept("reviewed"), empty);
    transaction(&st.c, &st.s, |db| {
        for tid in [id(&opinion, "id")?, id(&letter, "reviewTaskId")?] {
            let task = work::task(db, "p", tid)?;
            assert_eq!(task["requiredForAcceptance"], false);
            assert_eq!(task["userRequest"]["messageId"], "exhibit");
            assert_eq!(task["status"], "succeeded");
            assert!(work::current_attempt(&task)?.get("review").is_none());
        }
        Ok(())
    })
    .unwrap();
}

#[test]
fn cluster_acceptance_of_an_open_legacy_order_still_requires_its_reviewed_delivery() {
    let st = reviewed_cluster();
    let task = cluster_command(
        &st,
        json!({"action":"task.create","member":"writer",
        "title":"Write the label","reviewerId":"critic","requestId":"deliver"}),
    );
    let job = claimed_external(&st.c, &st.s).unwrap().unwrap();
    assert_eq!(job.task_id, task["id"]);
    finish_external(&st.c, &st.s, &job, "succeeded", "Exhibit label").unwrap();
    // Both rows predate the explicit flag. Only the delivery needs a signature.
    let updated = Connection::open(&st.c)
        .unwrap()
        .execute(
            "UPDATE collab_tasks SET data=json_remove(data,'$.requiredForAcceptance')
         WHERE project='p' AND data->>'$.userRequest.messageId'='exhibit'",
            [],
        )
        .unwrap();
    assert_eq!(updated, 2);
    let inspect = cluster_command(
        &st,
        json!({"action":"attempt.read","taskId":job.task_id,"attemptId":job.attempt_id}),
    );
    let review = &inspect["attempt"]["review"];
    assert_eq!(review["opinionStatus"], "waiting");
    let sign = json!({"action":"task.review","projectId":"p","sessionId":"a","runId":"plan",
        "taskId":job.task_id,"attemptId":job.attempt_id,"decisionId":review["decisionId"],
        "requestId":"sign","decision":"accept","note":"Verified the label"});
    assert!(st
        .cmd(sign.clone(), true)
        .unwrap_err()
        .0
        .contains("Independent opinion pending"));
    let reviewer = opinion_tests::isolated(&st);
    assert_eq!(reviewer["taskId"], review["opinionTaskId"]);
    opinion_tests::finish(&st, &reviewer, "Dates verified.");
    let accept = |key| cluster_command(&st, json!({"action":"project.accept","requestId":key}));
    let unsigned = accept("unsigned");
    assert_eq!(unsigned["accepted"], false);
    assert_eq!(unsigned["requiredCount"], 1);
    assert_eq!(
        unsigned["pending"],
        json!([{"taskId":job.task_id,"status":"succeeded","review":"pending"}])
    );
    let signed = st.run_command(sign, true);
    assert_eq!(
        signed["orderAcceptance"],
        json!({"status":"ready","requiredCount":1,"pendingCount":0})
    );
    let receipt = accept("signed");
    assert_eq!(receipt["accepted"], true);
    assert_eq!(receipt["requiredCount"], 1);
    assert_eq!(accept("again"), receipt);
}

#[test]
fn cluster_acceptance_requires_current_signed_deliveries_and_ignores_optional_background_tasks() {
    let st = cluster_coordinator();
    for name in ["required", "background"] {
        cluster_command(
            &st,
            json!({"action":"member.createForSession","registrationId":"cli","canDelegate":true,"name":name,"requestId":name}),
        );
    }
    let untouched = cluster_command(&st, json!({"action":"project.accept","requestId":"empty"}));
    assert_eq!(untouched["accepted"], false);
    assert_eq!(untouched["reason"], "no_required_deliveries");
    let task = cluster_command(
        &st,
        json!({"action":"task.create","member":"required","title":"Produce the artifact","requestId":"assign"}),
    );
    let job = claimed_external(&st.c, &st.s).unwrap().unwrap();
    cluster_command(
        &st,
        json!({"action":"task.create","member":"background","title":"Optional follow-up","requiredForAcceptance":false,"requestId":"optional"}),
    );
    let background = claimed_external(&st.c, &st.s).unwrap().unwrap();
    st.run_command(json!({"action":"member.save","projectId":"p","scopeSessionId":"a","rememberAsDefault":false,"expectedRevision":0,
        "entity":{"id":"helper","name":"helper","registrationId":"cli","managerId":background.member_id}}),false);
    let delegated=external_message(&st.c,&st.s,&background.project_id,&background.member_id,&background.attempt_id,
        json!({"action":"task.create","member":"helper","title":"Optional detail","requestId":"nested"})).unwrap();
    assert_eq!(delegated["requiredForAcceptance"], false);
    let helper = claimed_external(&st.c, &st.s).unwrap().unwrap();
    assert_eq!(helper.task_id, delegated["id"]);

    let publish =
        |key: &str| cluster_command(&st, json!({"action":"project.accept","requestId":key}));
    let pending = publish("early");
    assert_eq!(pending["accepted"], false);
    assert_eq!(pending["pending"][0]["taskId"], task["id"]);
    assert_eq!(pending["pending"].as_array().unwrap().len(), 1);
    finish_external(&st.c, &st.s, &job, "succeeded", "delivered").unwrap();
    assert_eq!(publish("unsigned")["accepted"], false);
    let inspect = cluster_command(
        &st,
        json!({"action":"attempt.read","taskId":job.task_id,"attemptId":job.attempt_id}),
    );
    let pending = json!({"status":"pending","requiredCount":1,"pendingCount":1});
    assert_eq!(inspect["orderAcceptance"], pending);
    let revision = cluster_command(
        &st,
        json!({"action":"task.review","taskId":job.task_id,"attemptId":job.attempt_id,"decisionId":inspect["attempt"]["review"]["decisionId"],"decision":"revise","note":"Revise the copy","requestId":"revise"}),
    );
    assert_eq!(revision["orderAcceptance"], pending);
    assert_eq!(publish("revising")["accepted"], false);
    let revised = claimed_external(&st.c, &st.s).unwrap().unwrap();
    assert_eq!(revised.task_id, job.task_id);
    assert_ne!(revised.attempt_id, job.attempt_id);
    finish_external(&st.c, &st.s, &revised, "succeeded", "revised").unwrap();
    let job = revised;
    let read = json!({"action":"attempt.read","taskId":job.task_id,"attemptId":job.attempt_id});
    let inspect = cluster_command(&st, read.clone());
    let signed = cluster_command(
        &st,
        json!({"action":"task.review","taskId":job.task_id,"attemptId":job.attempt_id,"decisionId":inspect["attempt"]["review"]["decisionId"],"decision":"accept","note":"verified","requestId":"review"}),
    );
    let ready = json!({"status":"ready","requiredCount":1,"pendingCount":0});
    assert_eq!(signed["orderAcceptance"], ready);
    assert_eq!(cluster_command(&st, read.clone())["orderAcceptance"], ready);
    st.fact(
        "a",
        4,
        "message.committed",
        "",
        json!({"role":"user","messageId":"independent-order","content":"A different order"}),
    );
    st.fact("a",5,"run.started","second",json!({"inputMessageId":"independent-order","runtimeSnapshot":{"collaborationRole":"planner"}}));
    st.run_command(json!({"projectId":"p","sessionId":"a","runId":"second","action":"task.create","member":"required","title":"Separate order","requestId":"another-order"}),true);
    let mut other = read.clone();
    other["projectId"] = json!("p");
    other["sessionId"] = json!("a");
    other["runId"] = json!("second");
    assert!(st.run_command(other, true).get("orderAcceptance").is_none());
    let accepted = publish("complete");
    assert_eq!(accepted["accepted"], true);
    assert_eq!(accepted["requiredCount"], 1);
    assert_eq!(accepted, publish("complete"));
    assert_eq!(accepted, publish("again"));
    assert!(accepted["acceptanceSequence"].as_i64().unwrap() > 0);
    let published = cluster_command(&st, read);
    assert_eq!(published["orderAcceptance"]["status"], "accepted");
    assert_eq!(
        published["orderAcceptance"]["acceptanceSequence"],
        accepted["acceptanceSequence"]
    );
    let late = json!({"projectId":"p","sessionId":"a","runId":"plan","action":"task.create","member":"required","title":"Late requirement","requestId":"late"});
    assert!(st
        .cmd(late, true)
        .unwrap_err()
        .0
        .contains("already been accepted"));
    let late_optional = cluster_command(
        &st,
        json!({"action":"task.create","member":"required","title":"Optional follow-up","requiredForAcceptance":false,"requestId":"late-optional"}),
    );
    assert_eq!(late_optional["requiredForAcceptance"], false);
    let separate=st.run_command(json!({"projectId":"p","sessionId":"a","runId":"second","action":"project.accept","requestId":"scope-two"}),true);
    assert_eq!(separate["accepted"], false);
    assert_eq!(separate["requiredCount"], 1);
    assert!(!external_cancelled(&st.c, &background).unwrap());
}

#[test]
fn cluster_coordinator_inbox_continuation_keeps_the_order_when_dispatching() {
    let st = cluster_coordinator();
    let writer = cluster_command(
        &st,
        json!({"action":"member.createForSession","registrationId":"cli","name":"writer","requestId":"writer"}),
    );
    cluster_command(
        &st,
        json!({"action":"task.create","member":"writer","title":"Prepare","requestId":"one"}),
    );
    let job = claimed_external(&st.c, &st.s).unwrap().unwrap();
    external_message(&st.c,&st.s,&job.project_id,&job.member_id,&job.attempt_id,json!({
        "action":"message.send","to":[writer["managerId"]],"type":"handoff","text":"Ready","requestId":"return"
    })).unwrap();
    st.fact(
        "a",
        4,
        "run.settled",
        "plan",
        json!({"outcome":"completed"}),
    );
    let wake = next(&st);
    assert!(wake["taskId"].is_string(), "{wake}");
    let run = wake["runId"].as_str().unwrap();
    st.fact(
        "a",
        5,
        "message.committed",
        run,
        json!({"messageId":"inbox-input","role":"system","content":"Process a letter"}),
    );
    st.fact("a",6,"run.started",run,json!({"inputMessageId":"inbox-input","runtimeSnapshot":{"collaborationRole":"planner","projectAssignment":true}}));
    st.run_command(json!({"projectId":"p","sessionId":"a","runId":wake["runId"],"action":"native.bind","attemptId":wake["attemptId"],"taskId":wake["taskId"]}),true);
    let second=st.run_command(json!({"projectId":"p","sessionId":"a","runId":wake["runId"],"action":"task.create","member":"writer","title":"Copy","requestId":"two"}),true);
    assert_eq!(second["userRequest"]["messageId"], "exhibit");
    let status=st.run_command(json!({"projectId":"p","sessionId":"a","runId":wake["runId"],"action":"project.accept","requestId":"try"}),true);
    assert_eq!(status["accepted"], false);
    assert_eq!(status["requiredCount"], 2);
}

#[test]
fn cluster_subsequent_work_gets_only_this_members_returned_choice_for_the_same_order() {
    let st = cluster_coordinator();
    for name in ["editor", "writer"] {
        cluster_command(
            &st,
            json!({"action":"member.createForSession","registrationId":"cli","name":name,"requestId":name}),
        );
    }
    let assign = |member: &str, key: &str| {
        cluster_command(
            &st,
            json!({"action":"task.create","member":member,"title":"Exhibit work","requestId":key}),
        )
    };
    assign("editor", "ask");
    let editor = claimed_external(&st.c, &st.s).unwrap().unwrap();
    bind_history(
        &st.c,
        &st.s,
        &editor,
        &json!({"kind":"official","driver":"codex","sessionId":"vendor","turnId":"turn"}),
    )
    .unwrap();
    let ids=vendor_inputs::open(&st.c,&st.s,&editor,"vendor","turn",&json!(4),&[
        json!({"prompt":"Which period?","options":[{"id":"dawn","label":"First light"}]}),
        json!({"prompt":"Unanswered concurrent question","options":[{"id":"x","label":"Hidden"}]})
    ]).unwrap();
    st.run_command(json!({"action":"vendor.input.respond","requestId":"answer-period","projectId":"p","scopeSessionId":"a","interactionId":ids[0],
        "memberId":editor.member_id,"taskId":editor.task_id,"attemptId":editor.attempt_id,"vendorSessionId":"vendor",
        "vendorTurnId":"turn","vendorRequestId":4,"response":"dawn"}),false);
    vendor_inputs::finish(&st.c, &st.s, &editor, &ids[..1], true).unwrap();
    finish_external(&st.c, &st.s, &editor, "succeeded", "Sent the period").unwrap();
    assign("writer", "write");
    let writer = claimed_external(&st.c, &st.s).unwrap().unwrap();
    assert!(!writer.prompt.contains("First light"));
    assign("editor", "edit");
    let follow = claimed_external(&st.c, &st.s).unwrap().unwrap();
    assert!(follow.prompt.contains("Which period?") && follow.prompt.contains("First light"));
    assert!(!follow.prompt.contains("Unanswered concurrent question"));
    finish_external(&st.c, &st.s, &follow, "succeeded", "Edited").unwrap();
    st.fact(
        "a",
        4,
        "message.committed",
        "",
        json!({"role":"user","messageId":"other","content":"Second exhibit"}),
    );
    st.fact(
        "a",
        5,
        "run.started",
        "second",
        json!({"inputMessageId":"other","runtimeSnapshot":{"collaborationRole":"planner"}}),
    );
    st.run_command(json!({"action":"task.create","projectId":"p","sessionId":"a","runId":"second","member":"editor","title":"A new order","requestId":"other-order"}),true);
    let separate = claimed_external(&st.c, &st.s).unwrap().unwrap();
    assert!(!separate.prompt.contains("First light"));
}

#[test]
fn cluster_order_handoff_continues_the_unique_formal_work_without_answering_its_status_letter() {
    let st = cluster_coordinator();
    let member = cluster_command(
        &st,
        json!({"action":"member.createForSession","registrationId":"cli","name":"proof","firstWork":"inbox","requestId":"proof"}),
    );
    cluster_command(
        &st,
        json!({"action":"member.createForSession","registrationId":"cli","name":"writer","contacts":["proof"],"requestId":"writer"}),
    );
    cluster_command(
        &st,
        json!({"action":"task.create","member":"proof","title":"Proof the writer's text","requestId":"proof-task"}),
    );
    let proof = claimed_external(&st.c, &st.s).unwrap().unwrap();
    cluster_command(
        &st,
        json!({"action":"task.create","member":"writer","title":"Send the exhibit","requestId":"writer-task"}),
    );
    let writer = claimed_external(&st.c, &st.s).unwrap().unwrap();
    let cmd = |job: &ExternalJob, args| {
        external_message(
            &st.c,
            &st.s,
            &job.project_id,
            &job.member_id,
            &job.attempt_id,
            args,
        )
        .unwrap()
    };
    let ready = cmd(
        &proof,
        json!({"action":"message.send","type":"status","to":[member["managerId"]],"requestId":"standing-by","text":"Ready"}),
    );
    assert_eq!(
        cmd(
            &proof,
            json!({"action":"message.wait","replyTo":ready["messageId"],"checkpoint":"Read the manuscript and return my proof"})
        )["waiting"],
        true
    );
    finish_external(&st.c, &st.s, &proof, "succeeded", "parked").unwrap();
    // A letter from a different human request starts independent work while the proof stays parked.
    st.fact(
        "a",
        4,
        "message.committed",
        "",
        json!({"messageId":"another-order","role":"user","content":"A different label"}),
    );
    st.fact(
        "a",
        5,
        "run.started",
        "another-run",
        json!({"inputMessageId":"another-order","runtimeSnapshot":{"collaborationRole":"planner"}}),
    );
    st.run_command(json!({"projectId":"p","sessionId":"a","runId":"another-run","action":"message.send","to":["proof"],
        "type":"message","text":"A separate request","requestId":"other-message"}),true);
    let other = claimed_external(&st.c, &st.s).unwrap().unwrap();
    assert!(other.inbox_wake);
    assert_ne!(other.task_id, proof.task_id);
    let independent = offer_external_mail(&st.c, &st.s, &other).unwrap();
    assert_eq!(independent.len(), 1);
    resolve_external_mail(
        &st.c,
        &st.s,
        &other,
        &[id(&independent[0], "deliveryId").unwrap().into()],
        ExternalMailReceipt::Accepted,
    )
    .unwrap();
    finish_external(&st.c, &st.s, &other, "succeeded", "Handled separately").unwrap();
    let letter = cmd(
        &writer,
        json!({"action":"message.send","type":"handoff","to":["proof"],"requestId":"manuscript","text":"Uncorrelated manuscript"}),
    );
    let next = claimed_external(&st.c, &st.s).unwrap().unwrap();
    assert_eq!(
        next.task_id, proof.task_id,
        "the manuscript must resume the formal proof, not a separate inbox task"
    );
    assert_ne!(next.attempt_id, proof.attempt_id);
    let mails = offer_external_mail(&st.c, &st.s, &next).unwrap();
    assert_eq!(mails.len(), 1);
    assert_eq!(mails[0]["messageId"], letter["messageId"]);
    assert!(mails[0].get("replyTo").is_none());
    resolve_external_mail(
        &st.c,
        &st.s,
        &next,
        &[id(&mails[0], "deliveryId").unwrap().into()],
        ExternalMailReceipt::Accepted,
    )
    .unwrap();
    finish_external(&st.c, &st.s, &next, "succeeded", "Checked the manuscript").unwrap();
    assert!(claimed_external(&st.c, &st.s).unwrap().is_none());
}

#[test]
fn notifications_stay_unread_until_the_recipient_has_work() {
    let st = Store::new();
    st.save("lead", "native", None, Some("a"));
    st.save("member", "native", Some("lead"), Some("b"));
    let send_mode = |mode: &str, kind: &str| {
        st.cmd(json!({"action":"message.send","projectId":"p","sessionId":"a","requestId":format!("{mode}-{kind}"),
            "to":["member"],"text":"same body","type":kind,"deliveryMode":mode}),true)
    };
    assert!(send_mode("notify", "question").is_err());
    assert!(send_mode("unknown", "message").is_err());
    let note = send_mode("notify", "message").unwrap();
    let waiting = st.cmd(
        json!({"action":"message.await","projectId":"p","sessionId":"a",
        "requestId":"wait","runId":"run-a","replyTo":note["messageId"]}),
        true,
    );
    assert!(waiting.unwrap_err().to_string().contains("notification"));
    let waits: i64 = Connection::open(&st.c)
        .unwrap()
        .query_row("SELECT COUNT(*) FROM collab_waits", [], |row| row.get(0))
        .unwrap();
    assert_eq!(waits, 0);
    assert!(next(&st).is_null());
    let text = send_mode("text", "message").unwrap();
    let job = next(&st);
    assert_eq!(job["memberId"], "member");
    let inbox = st
        .cmd(
            json!({"action":"message.recv","projectId":"p","sessionId":"b"}),
            true,
        )
        .unwrap();
    let items = inbox["deliveries"].as_array().unwrap();
    assert_eq!(items.len(), 2);
    for (item, receipt, mode) in [(&items[0], note, "notify"), (&items[1], text, "text")] {
        assert_eq!(item["deliveryId"], receipt["deliveries"][0]["deliveryId"]);
        assert_eq!(mail::model_message(item)["deliveryMode"], mode);
        ack(&st, "b", item["deliveryId"].as_str().unwrap());
    }
    assert!(next(&st).is_null());
}
