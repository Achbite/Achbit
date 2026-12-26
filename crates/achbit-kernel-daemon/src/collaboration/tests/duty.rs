use super::*;

// Opening the catalog directly leaves pending source events untouched.
fn assert_durable_counts(st: &Store, received: i64, dispatched: i64) {
    let db = Connection::open(&st.c).unwrap();
    let count = |sql| db.query_row(sql, [], |row| row.get::<_, i64>(0)).unwrap();
    assert_eq!(
        count("SELECT count(*) FROM collab_events WHERE type='source.received'"),
        received
    );
    assert_eq!(count("SELECT count(*) FROM collab_firings"), dispatched);
    assert_eq!(count("SELECT count(*) FROM collab_tasks"), dispatched);
    assert_eq!(count("SELECT count(*) FROM collab_attempts"), dispatched);
}

#[test]
fn interrupted_triage_recovers_one_read_only_assignment_and_stays_idle_after_revocation() {
    let st = Store::new();
    st.save("alice", "native", None, Some("a"));
    let mut rule = json!({"id":"triage","name":"Review issue","targetId":"alice",
        "source":"event","eventType":"source.received","tag":"issue","enabled":true});
    st.run_command(
        json!({"action":"rule.save","projectId":"p","expectedRevision":0,"entity":rule}),
        false,
    );
    let mut report = json!({"action":"source.ingest","projectId":"p","requestId":"initial",
        "source":"issues","sourceId":"issue-51","text":"Issue 51","tags":["issue"]});
    let receipt = st.run_command(report.clone(), false);
    assert_durable_counts(&st, 1, 0);

    // Interrupt catch-up after it created the attempt, before the transaction commits.
    let recover = json!({"action":"native.recover"});
    let interrupted: R<()> = transaction(&st.c, &st.s, |db| {
        dispatch(db, &recover, true)?;
        assert!(
            db.query_row("SELECT EXISTS(SELECT 1 FROM collab_attempts)", [], |row| {
                row.get::<_, bool>(0)
            })?
        );
        fail("interrupted before dispatch")
    });
    assert_eq!(interrupted.unwrap_err().0, "interrupted before dispatch");
    assert_durable_counts(&st, 1, 0);

    assert_eq!(st.run_command(recover.clone(), true)["runs"], json!([]));
    assert_eq!(st.run_command(report.clone(), false), receipt);
    report["requestId"] = json!("rescan");
    assert_eq!(st.run_command(report.clone(), false), receipt);
    let mut conflict = report.clone();
    conflict["requestId"] = json!("conflict");
    conflict["text"] = json!("different issue");
    assert!(st.rejected(conflict));
    let next = json!({"action":"native.next"});
    let job = st.run_command(next.clone(), true)["job"].clone();
    assert_eq!(job["dutyReadOnly"], true);
    assert_eq!(job["sessionId"], "a");
    assert!(job["title"].as_str().unwrap().contains("Issue 51"));
    assert_durable_counts(&st, 1, 1);
    let run = job["runId"].as_str().unwrap();
    st.run_command(
        json!({"action":"native.bind","projectId":"p","taskId":job["taskId"],
            "attemptId":job["attemptId"],"sessionId":"a","runId":run}),
        true,
    );
    st.fact("a", 1, "run.started", run, json!({}));
    st.fact(
        "a",
        2,
        "message.committed",
        run,
        json!({"role":"assistant","messageId":"final","content":"Triaged"}),
    );
    st.fact(
        "a",
        3,
        "run.settled",
        run,
        json!({"outcome":"completed","finalMessageId":"final"}),
    );
    let assert_idle = || {
        assert_eq!(st.run_command(recover.clone(), true)["runs"], json!([]));
        for _ in 0..2 {
            let poll = st.run_command(next.clone(), true);
            assert!(poll["job"].is_null() && poll["cancel"].is_null());
        }
        assert!(next_duty_delay(&st.c).unwrap().is_none());
    };
    assert_idle();
    assert_durable_counts(&st, 1, 1);

    rule["enabled"] = json!(false);
    st.run_command(
        json!({"action":"rule.save","projectId":"p","expectedRevision":1,"entity":rule}),
        false,
    );
    report["requestId"] = json!("after-disable");
    report["sourceId"] = json!("issue-52");
    report["text"] = json!("Issue 52");
    st.run_command(report, false);
    assert_idle();
    assert_durable_counts(&st, 2, 1);
}
