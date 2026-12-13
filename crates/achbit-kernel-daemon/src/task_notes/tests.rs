use super::*;

fn db() -> (tempfile::TempDir, PathBuf, Connection) {
    let dir = tempfile::tempdir().unwrap();
    let paths = crate::state::HostPaths::at(dir.path());
    crate::conversation_catalog::ConversationCatalog::load(&paths.catalog_store_path).unwrap();
    crate::local_agent_store::SessionCatalogReader::open(&paths.session_store_path).unwrap();
    let events = Connection::open(&paths.session_store_path).unwrap();
    events
        .execute_batch(include_str!(
            "../../../../contracts/agent-runtime/history.sql"
        ))
        .unwrap();
    events.execute_batch("INSERT INTO sessions(session_id,display_title,created_at) VALUES('s','test','0');
      INSERT INTO session_events VALUES('s',1,'e1','session.created',NULL,NULL,'{}','0');
      INSERT INTO session_events VALUES('s',2,'e2','message.committed',NULL,NULL,'{\"role\":\"user\",\"content\":\"original\"}','0');
      INSERT INTO session_events VALUES('s',3,'e3','run.started','r',NULL,'{}','0');
      INSERT INTO session_events VALUES('s',4,'e4','message.committed','r',NULL,'{\"role\":\"assistant\",\"content\":\"result\"}','0');
      INSERT INTO session_events VALUES('s',5,'e5','run.settled','r',NULL,'{\"outcome\":\"completed\"}', CAST((unixepoch()-130)*1000 AS TEXT));
      INSERT INTO history_locations VALUES(1,'s',2,'m','r','0','original');
      INSERT INTO history_runs VALUES('s','r',3,NULL,1,'completed');
      UPDATE history_cursor SET through_sequence=latest;").unwrap();
    let db = sources(&paths.catalog_store_path).unwrap();
    db.execute_batch("INSERT INTO session_catalog(session_id,title,workspace_bindings_json,created_at,updated_at) VALUES('s','Test','[]','0','0');").unwrap();
    (dir, paths.catalog_store_path, db)
}
fn enable(db: &Connection) {
    db.execute(
        "UPDATE task_note_policy SET enabled=1,selection=?1,epoch=epoch+1",
        [
            json!({"profileId":"fixed","model":"small","connectionId":"local","route":"pin"})
                .to_string(),
        ],
    )
    .unwrap();
}
#[test]
fn default_off_then_publish_once_and_invalidate_revision() {
    let (_dir, path, db) = db();
    assert!(next_source(&path).unwrap().is_none());
    enable(&db);
    let source = next_source(&path).unwrap().unwrap();
    assert_eq!(source.choice.profile_id, "fixed");
    assert!(source.text.contains("original") && source.text.contains("result"));
    assert!(commit(&path, &source, Ok("note")).unwrap());
    assert_eq!(lookup(&path, "s", "r").as_deref(), Some("note"));
    assert!(next_source(&path).unwrap().is_none());
    db.execute_batch("INSERT INTO journal.session_events VALUES('s',6,'e6','conversation.revised',NULL,NULL,'{\"fromSequence\":4,\"throughSequence\":5}','0');").unwrap();
    assert!(lookup(&path, "s", "r").is_none());
    assert!(!commit(&path, &source, Ok("late")).unwrap());
}
#[test]
fn stale_result_never_reappears_after_opt_out_or_delete() {
    let (_dir, path, db) = db();
    enable(&db);
    let source = next_source(&path).unwrap().unwrap();
    db.execute_batch(
        "INSERT INTO history_disabled_sessions VALUES('s'); DELETE FROM history_disabled_sessions;",
    )
    .unwrap();
    assert!(!commit(&path, &source, Ok("late")).unwrap());
    let next = next_source(&path).unwrap().unwrap();
    assert!(commit(&path, &next, Ok("fresh")).unwrap());
    db.execute_batch("DELETE FROM session_catalog WHERE session_id='s'")
        .unwrap();
    assert!(lookup(&path, "s", "r").is_none());
    assert_eq!(
        db.query_row("SELECT count(*) FROM task_notes", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        0
    );
    assert!(!commit(&path, &next, Ok("stale")).unwrap());
}
#[test]
fn skip_plain_chat_and_only_send_visible_evidence_for_eligible_tasks() {
    let (_dir, path, db) = db();
    enable(&db);
    db.execute_batch("UPDATE journal.history_runs SET failed=0")
        .unwrap();
    assert!(next_source(&path).unwrap().is_none());
    db.execute_batch("UPDATE journal.session_events SET payload_json='{\"outcome\":\"failed\"}' WHERE sequence=5").unwrap();
    assert!(next_source(&path).unwrap().unwrap().text.contains("failed"));
    db.execute_batch(r#"UPDATE journal.session_events SET payload_json='{"outcome":"completed"}' WHERE sequence=5;
      UPDATE journal.session_events SET sequence=sequence+10 WHERE sequence>1;
      UPDATE journal.history_locations SET sequence=12;
      INSERT INTO journal.session_events VALUES('s',10,'e10','conversation.revised',NULL,NULL,'{"commandId":"ed","fromSequence":2,"throughSequence":9}','0');
      INSERT INTO journal.session_events VALUES('s',11,'e11','input.accepted',NULL,NULL,'{"commandId":"ed","messageId":"m"}','0');
      UPDATE journal.history_cursor SET through_sequence=15,latest=15;"#).unwrap();
    assert!(next_source(&path)
        .unwrap()
        .unwrap()
        .text
        .contains("original"));
    db.execute_batch(r#"DELETE FROM journal.session_events WHERE sequence=10;
      UPDATE journal.session_events SET sequence=18 WHERE sequence=15;
      INSERT INTO journal.session_events VALUES('s',15,'e15','tool.completed','r',NULL,'{"record":{"toolName":"fs.read","outcome":"completed","output":"private detail"}}','0');
      INSERT INTO journal.session_events VALUES('s',16,'e16','message.committed','r',NULL,'{"role":"assistant","providerRequestId":"q","content":"internal response"}','0');
      INSERT INTO journal.session_events VALUES('s',17,'e17','provider.turn.settled','r',NULL,'{"providerRequestId":"q","outputAudience":"internal"}','0');
      UPDATE journal.history_cursor SET through_sequence=18,latest=18;"#).unwrap();
    let text = next_source(&path).unwrap().unwrap().text;
    assert!(
        text.contains("fs.read")
            && !text.contains("private detail")
            && !text.contains("internal response")
    );
    db.execute_batch("UPDATE journal.session_events SET occurred_at=CAST((unixepoch()-31*86400)*1000 AS TEXT) WHERE sequence=18").unwrap();
    assert!(next_source(&path).unwrap().is_none());
}

#[test]
fn usage_ranking_counts_runs_not_transport_or_maintenance() {
    let (_dir, path, db) = db();
    let usage = Connection::open(path.with_file_name("provider-usage.sqlite3")).unwrap();
    usage
        .execute_batch(
            "CREATE TABLE provider_usage(session_id,started_at,connection_id,model,record);",
        )
        .unwrap();
    for purpose in [
        "agent",
        "agent",
        "taskNote",
        "conversationTitle",
        "approvalReview",
        "contextCompaction",
    ] {
        let record = json!({"profileId":"fixed","purpose":purpose,"runId":"r"});
        usage
            .execute(
                "INSERT INTO provider_usage VALUES('s',?1,'local',?2,?3)",
                params![
                    i64::try_from(crate::model_auth::now_ms()).unwrap(),
                    if purpose == "agent" { "small" } else { "other" },
                    record.to_string()
                ],
            )
            .unwrap();
    }
    let ranked = popular(&db, &path).unwrap();
    assert_eq!(ranked.len(), 1);
    assert_eq!(ranked[&("fixed".into(), "local".into(), "small".into())], 1);
}
