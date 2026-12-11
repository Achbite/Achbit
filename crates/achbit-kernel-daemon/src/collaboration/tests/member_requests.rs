use super::*;

#[test]
fn member_provider_requests_resolve_scoped_inputs_and_page_the_original_journal() {
    let store = Store::new();
    store.fact(
        "a",
        1,
        "run.started",
        "planner",
        json!({"runtimeSnapshot":{"collaborationRole":"planner"}}),
    );
    store.run_command(
        json!({"action":"coordinator.bind","projectId":"p","sessionId":"a","runId":"planner"}),
        true,
    );
    store.save("worker", "native", Some("coordinator-a"), None);
    let task = store.run_command(
        json!({"action":"task.create","projectId":"p","scopeSessionId":"a",
        "requestId":"task1","memberId":"worker","title":"Read original inputs"}),
        false,
    );
    let attempt = task["attempts"][0]["id"].as_str().unwrap();
    transaction(&store.c,&store.s,|db|{
        db.execute("UPDATE collab_attempts SET data=json_set(data,'$.sessionId','b','$.runId','member-run') WHERE project='p' AND id=?",[attempt])?;
        Ok(())
    }).unwrap();
    let base = json!({"action":"attempt.requests.list","projectId":"p","scopeSessionId":"a","memberId":"worker","taskId":task["id"],"attemptId":attempt});
    let payload = |id: &str, content: &str| {
        json!({
        "providerRequestId":id,"purpose":"agent","partitions":[{"kind":"journalMessages","itemCount":2}],
        "messages":[{"role":"user","label":"first","contributionId":"message:a","contributionKind":"journalMessages"},
                    {"role":"user","label":"second","contributionId":"message:b","contributionKind":"journalMessages"}],
        "modelView":{"additions":[{"contributionId":"message:a","message":{"role":"user","content":content}}]}})
    };
    store.fact(
        "b",
        1,
        "context.composed",
        "old",
        payload("duplicate", "old scope"),
    );
    let mut stale = payload("previous", "unused");
    stale["modelView"]["additions"][0]["contributionId"] = json!("message:b");
    store.fact("b", 2, "context.composed", "old", stale);
    store.fact("b",3,"run.started","member-run",json!({"contextStart":{"historyThroughSequence":2},
        "runtimeSnapshot":{"provider":{"model":"deepseek-test","profileId":"native-test","apiSurface":"chatCompletions"}}}));
    let long = "界".repeat(8201);
    store.fact(
        "b",
        4,
        "context.composed",
        "member-run",
        payload("duplicate", &long),
    );
    store.fact("b",5,"provider.turn.settled","member-run",json!({"providerRequestId":"duplicate","purpose":"agent","outcome":"completed","orderedCallIds":["call:actual"]}));
    store.fact(
        "a",
        2,
        "context.composed",
        "member-run",
        payload("other-session", "private"),
    );
    let list = store.run_command(base.clone(), false);
    assert_eq!(list["requests"].as_array().unwrap().len(), 1);
    assert_eq!(list["requests"][0]["toolCallIds"], json!(["call:actual"]));
    assert_eq!(list["requests"][0]["model"], "deepseek-test");
    assert_eq!(list["requests"][0]["outcome"], "completed");
    assert!(!list.to_string().contains("界"));
    let mut read = base.clone();
    read["action"] = json!("attempt.request.read");
    read["providerRequestId"] = json!("duplicate");
    let detail = store.run_command(read.clone(), false);
    assert_eq!(detail["partitions"][0]["count"], 2);
    assert_eq!(detail["messages"][1]["contributionId"], "message:b");
    read["messageIndex"] = json!(0);
    let page = store.run_command(read.clone(), false);
    assert_eq!(page["nextOffset"], 8192);
    read["offset"] = json!(8192);
    assert_eq!(
        store.run_command(read.clone(), false)["text"],
        "界".repeat(9)
    );
    read["offset"] = json!(0);
    read["messageIndex"] = json!(1);
    assert_eq!(store.run_command(read.clone(), false)["available"], false);
    for (key, value) in [
        ("memberId", "different"),
        ("scopeSessionId", "b"),
        ("providerRequestId", "other-session"),
    ] {
        let mut outside = read.clone();
        outside[key] = json!(value);
        assert!(store.cmd(outside, false).is_err(), "{key}");
    }
    assert!(store.cmd(read, true).is_err());
}

#[test]
fn passive_reader_sees_committed_scope_while_catalog_writer_is_reserved() {
    use crate::collaboration::reader_snapshot::Query;
    let store = Store::new();
    store.save("worker", "native", None, Some("a"));
    let command = json!({"action":"bus.routes.audit","projectId":"p","scopeSessionId":"a"});
    let query = Query::user("bus.routes.audit", false).unwrap();
    let committed = query.snapshot(&store.c, &store.s, &command).unwrap();
    let mut writer = Connection::open(&store.c).unwrap();
    let tx = writer
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .unwrap();
    tx.execute(
        "UPDATE session_catalog SET project_id='other' WHERE session_id='a'",
        [],
    )
    .unwrap();
    assert_eq!(
        query.snapshot(&store.c, &store.s, &command).unwrap(),
        committed
    );
    tx.commit().unwrap();
    assert!(query.snapshot(&store.c, &store.s, &command).is_err());
    for action in [
        "bus.query",
        "bus.detail",
        "bus.routes.audit",
        "attempt.requests.list",
        "attempt.request.read",
    ] {
        assert!(Query::user(action, false).is_some());
        assert!(Query::user(action, true).is_none());
    }
    for action in ["project.snapshot", "attempt.read", "task.create"] {
        assert!(Query::user(action, false).is_none());
    }
}
