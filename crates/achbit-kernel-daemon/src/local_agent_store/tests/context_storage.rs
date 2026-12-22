use super::*;

#[test]
fn context_storage_restores_random_reads_and_refuses_an_invalid_snapshot() {
    let store = Store::new();
    let id = "session:storage";
    let run = "run:storage";
    let journal = LocalAgentJournal::open(&store.path()).unwrap();
    journal
        .create_session(id, "Storage", &json!([]), None, None)
        .unwrap();
    journal.append(&json!({"type":"run.started","sessionId":id,"runId":run,
        "payload":{"inputMessageId":"message:input","workspaceBindings":[],"runtimeSnapshot":runtime_snapshot()}})).unwrap();
    let mut messages: Vec<Value> = Vec::new();
    let mut expected = Vec::new();
    for i in 0..32 {
        // Replacing the last item must not lose the still-identical prefix.
        if i == 21 {
            messages[19]["label"] = json!("edited tail");
        }
        messages.push(json!({"messageIndex":i,"label":"保留历史与顺序","contributionId":format!("message:{i}"),
            "contributionKind":"journalMessages","role":"user","blocks":[{"blockIndex":0,"kind":"text"}],"filesystemReferences":[]}));
        let parts:Vec<_>=["instructions","sessionControls","tools","workspaceBindings","contextProviders","journalMessages","filesystemReferences"]
            .iter().map(|k|json!({"kind":k,"itemCount":if *k=="journalMessages"{messages.len()}else{0},"requestShapeUnits":1})).collect();
        let e = json!({"type":"context.composed","sessionId":id,"runId":run,
            "payload":{"providerRequestId":format!("req:{i}"),"purpose":"agent","responseConstraint":"normal","dynamicInstructionBytes":0,
            "messages":messages,"workspaceBindings":[],"tools":[],"partitions":parts}});
        let appended = journal.append(&e).unwrap();
        assert_eq!(appended["payload"], e["payload"]);
        expected.push(appended);
    }
    drop(journal);
    let db = Connection::open(store.path()).unwrap();
    db.execute_batch("DROP INDEX session_context_request")
        .unwrap();
    let journal = LocalAgentJournal::open(&store.path()).unwrap();
    let indexed: bool = db
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE name='session_context_request')",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert!(indexed);
    let (seq,base):(i64,i64)=db.query_row("SELECT sequence,json_extract(payload_json,'$.messages.baseV1') FROM session_events WHERE json_type(payload_json,'$.messages.baseV1')='integer' ORDER BY sequence DESC LIMIT 1",[],|r|Ok((r.get(0)?,r.get(1)?))).expect("at least one compact row");
    assert_eq!(journal.read_events(id, 2).unwrap(), expected);
    context_storage_decoder(&db, id, seq, &expected[(seq - 3) as usize]["payload"]);
    assert_eq!(journal.read_message_history(id).unwrap().revision, Some(34));
    assert_eq!(
        journal.read_events(id, (seq - 1) as u64).unwrap(),
        expected[(seq - 3) as usize..]
    );
    for req in ["req:0", "req:31"] {
        assert!(journal
            .provider_workspace_binding_ids(id, run, req)
            .unwrap()
            .is_empty());
    }
    assert!(journal
        .provider_workspace_binding_ids(id, run, "req:missing")
        .is_err());
    assert!(journal
        .provider_workspace_binding_ids(id, "run:wrong", "req:31")
        .is_err());

    let original: String = db
        .query_row(
            "SELECT payload_json FROM session_events WHERE sequence=?",
            [seq],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(db.execute("UPDATE session_events SET payload_json=json_set(payload_json,'$.messages.take',json_extract(payload_json,'$.messages.take')-1)
        WHERE sequence=? AND json_extract(payload_json,'$.messages.take')>1 AND json_array_length(payload_json,'$.messages.suffix')>0", [seq]).unwrap(), 1);
    assert_eq!(
        journal
            .read_events(id, (seq - 1) as u64)
            .err()
            .unwrap()
            .code,
        "session_event_corrupt"
    );
    assert_eq!(
        journal.read_message_history(id).err().unwrap().code,
        "session_event_corrupt"
    );
    db.execute(
        "UPDATE session_events SET payload_json=? WHERE sequence=?",
        params![original, seq],
    )
    .unwrap();
    db.execute("UPDATE session_events SET payload_json=json_set(payload_json,'$.messages[0].label','edited') WHERE sequence=?",[base]).unwrap();
    assert_eq!(
        journal.read_events(id, (seq - 1) as u64).unwrap_err().code,
        "session_event_corrupt"
    );
    assert_eq!(
        journal.read_message_history(id).err().unwrap().code,
        "session_event_corrupt"
    );
    db.execute("DELETE FROM session_events WHERE sequence=?", [base])
        .unwrap();
    assert_eq!(
        journal.read_events(id, (seq - 1) as u64).unwrap_err().code,
        "session_event_corrupt"
    );
}

fn context_storage_decoder(db: &Connection, id: &str, seq: i64, expected: &Value) {
    super::super::context_storage::register(db).unwrap();
    let restored:String=db.query_row("SELECT achbit_context(e.payload_json,e.sequence,b.payload_json)
        FROM session_events e JOIN session_events b ON e.session_id=b.session_id AND b.sequence=json_extract(e.payload_json,'$.messages.baseV1')
        WHERE e.session_id=? AND e.sequence=?",params![id,seq],|r|r.get(0)).unwrap();
    assert_eq!(&serde_json::from_str::<Value>(&restored).unwrap(), expected);
}
