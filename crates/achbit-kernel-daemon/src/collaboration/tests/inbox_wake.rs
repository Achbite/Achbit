use super::*;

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
