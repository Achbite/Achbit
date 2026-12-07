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
    let one = json!({"id":"one","kind":"custom","name":"Echo","transport":"oneshot-stdio","executable":"/bin/cat","enabled":true});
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
            waiting_for_release.contains("外部执行器的回收尚无确认记录"),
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
