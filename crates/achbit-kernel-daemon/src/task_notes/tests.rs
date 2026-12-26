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

fn task_with_additions() -> (tempfile::TempDir, PathBuf, Connection) {
    let (dir, path, db) = db();
    enable(&db);
    db.execute_batch(
        r#"UPDATE journal.session_events SET sequence=17 WHERE sequence=5;
        UPDATE journal.session_events SET sequence=16 WHERE sequence=4;
        UPDATE journal.session_events SET sequence=4,payload_json='{"inputMessageId":"m"}' WHERE sequence=3;
        UPDATE journal.session_events SET sequence=3,payload_json=json_set(payload_json,'$.messageId','m') WHERE sequence=2;
        UPDATE journal.history_locations SET sequence=3;
        UPDATE journal.history_runs SET first_sequence=4;
        INSERT INTO journal.session_events VALUES
          ('s',2,'accepted','input.accepted',NULL,NULL,'{"messageId":"m","text":"original"}','0'),
          ('s',5,'unasked','message.committed','r',NULL,'{"role":"user","messageId":"extra","content":"unrequested"}','0'),
          ('s',6,'a6','input.accepted',NULL,NULL,'{"messageId":"edited","text":"real"}','0'),
          ('s',7,'m7','message.committed','r',NULL,'{"role":"user","messageId":"edited","content":"replaced"}','0'),
          ('s',8,'a8','input.accepted',NULL,NULL,'{"messageId":"expected","text":"wrong ID"}','0'),
          ('s',9,'m9','message.committed','r',NULL,'{"role":"user","messageId":"different","content":"wrong ID"}','0'),
          ('s',10,'a10','input.accepted',NULL,NULL,'{"messageId":"copy","text":"inherited"}','0'),
          ('s',11,'m11','message.committed','r',NULL,'{"role":"user","messageId":"copy","content":"inherited","branchOrigin":{"sessionId":"parent"}}','0'),
          ('s',12,'a12','input.accepted',NULL,NULL,'{"messageId":"task","text":"dispatch"}','0'),
          ('s',13,'m13','message.committed','r',NULL,'{"role":"user","messageId":"task","content":"dispatch","assignmentTaskId":"job"}','0'),
          ('s',14,'a14','input.accepted',NULL,NULL,'{"messageId":"added","text":"followup"}','0'),
          ('s',15,'m15','message.committed','r',NULL,'{"role":"user","messageId":"added","content":"followup"}','0');
        INSERT INTO journal.history_locations VALUES(2,'s',15,'added','r','0','followup');
        UPDATE journal.history_cursor SET through_sequence=17,latest=17;"#,
    )
    .unwrap();
    (dir, path, db)
}

#[test]
fn task_evidence_only_includes_accepted_user_additions() {
    let (_dir, path, _db) = task_with_additions();
    let source = next_source(&path).unwrap().unwrap();
    let evidence: Vec<Value> = serde_json::from_str(&source.text).unwrap();
    let messages = evidence
        .into_iter()
        .filter(|event| event[0] == "message.committed")
        .collect::<Vec<_>>();
    assert_eq!(
        messages,
        [
            json!(["message.committed", "user", "original"]),
            json!(["message.committed", "user", "followup"]),
            json!(["message.committed", "assistant", "result"]),
        ]
    );
}

#[test]
fn task_evidence_excludes_additions_claimed_by_another_assignment() {
    let (_dir, path, db) = task_with_additions();
    db.execute_batch(
        r#"INSERT INTO journal.session_events VALUES
          ('s',18,'e18','run.started','dispatch',NULL,'{"inputMessageId":"other","runtimeSnapshot":{"projectAssignment":true}}','0'),
          ('s',19,'e19','run.settled','dispatch',NULL,'{"outcome":"completed"}','0');
        INSERT INTO journal.history_runs VALUES('s','dispatch',18,NULL,0,'completed');
        UPDATE journal.history_cursor SET through_sequence=latest;"#,
    )
    .unwrap();
    let unrelated = next_source(&path).unwrap().unwrap();
    assert!(unrelated.text.contains("followup"));
    db.execute_batch(
        "UPDATE journal.session_events SET payload_json=json_set(payload_json,'$.inputMessageId','added')
         WHERE session_id='s' AND sequence=18",
    )
    .unwrap();
    let source = next_source(&path).unwrap().unwrap();
    assert_eq!(source.run, "r");
    assert!(source.text.contains("original") && source.text.contains("result"));
    assert!(!source.text.contains("followup"));
}

#[test]
fn dispatch_rechecks_the_settlement_window_after_authorization() {
    let (_dir, path, db) = db();
    enable(&db);
    let source = next_source(&path).unwrap().unwrap();
    assert!(can_send(&path, &source).unwrap());
    // Simulate crossing the cutoff while waiting for model authorization.
    db.execute_batch("UPDATE journal.session_events SET occurred_at=CAST((unixepoch()-31*86400)*1000 AS TEXT) WHERE sequence=5").unwrap();
    assert!(!can_send(&path, &source).unwrap());
    db.execute_batch("UPDATE journal.session_events SET occurred_at=strftime('%Y-%m-%dT%H:%M:%SZ','now','-2 days') WHERE sequence=5").unwrap();
    assert!(can_send(&path, &source).unwrap());
    db.execute_batch("UPDATE journal.session_events SET occurred_at=strftime('%Y-%m-%dT%H:%M:%SZ','now','+1 day') WHERE sequence=5").unwrap();
    assert!(!can_send(&path, &source).unwrap());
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

fn add_task(db: &Connection, session: &str) {
    // Copy the same task ID into a different conversation. Only the session
    // identifies the owner, its consent and the destination of its note.
    db.execute(
        "INSERT INTO journal.sessions(session_id,display_title,created_at) VALUES(?1,?1,'0')",
        [session],
    )
    .unwrap();
    db.execute("INSERT INTO session_catalog(session_id,title,workspace_bindings_json,created_at,updated_at) VALUES(?1,?1,'[]','0','0')", [session]).unwrap();
    db.execute("INSERT INTO journal.session_events
        SELECT ?1,sequence,?1||event_id,event_type,run_id,call_id,
            CASE WHEN sequence=2 THEN json_set(payload_json,'$.content',?1) ELSE payload_json END,occurred_at
        FROM journal.session_events WHERE session_id='s' ORDER BY sequence", [session]).unwrap();
    db.execute("INSERT INTO journal.history_locations(session_id,sequence,message_id,run_id,occurred_at,origin)
        VALUES(?1,2,'m','r','0',?1)", [session]).unwrap();
    db.execute(
        "INSERT INTO journal.history_runs VALUES(?1,'r',3,NULL,1,'completed')",
        [session],
    )
    .unwrap();
    db.execute(
        "UPDATE journal.history_cursor SET through_sequence=latest WHERE session_id=?1",
        [session],
    )
    .unwrap();
}

#[test]
fn usage_ranking_only_counts_recent_accessible_sessions() {
    let (_dir, path, db) = db();
    for session in ["private", "deleting", "old", "future"] {
        add_task(&db, session);
    }
    db.execute_batch(
        "INSERT INTO history_disabled_sessions VALUES('private');
         INSERT INTO session_family_cleanup(session_id,root_session_id,ordinal,attachment_root,output_root)
           VALUES('deleting','deleting',0,'a','o');",
    )
    .unwrap();
    let usage = Connection::open(path.with_file_name("provider-usage.sqlite3")).unwrap();
    usage
        .execute_batch(
            r#"CREATE TABLE provider_usage(session_id,started_at,connection_id,model,record);
               INSERT INTO provider_usage SELECT column1,(unixepoch()+column2*86400)*1000,
                 'local','small','{"profileId":"fixed","purpose":"agent","runId":"r"}'
                 FROM (VALUES ('s',-1),('private',-1),('deleting',-1),('old',-31),('future',1));"#,
        )
        .unwrap();
    let ranked = popular(&db, &path).unwrap();
    assert_eq!(ranked[&("fixed".into(), "local".into(), "small".into())], 1);
    db.execute_batch("UPDATE history_preferences SET enabled=0")
        .unwrap();
    assert!(popular(&sources(&path).unwrap(), &path).unwrap().is_empty());
}

#[test]
fn unrelated_history_does_not_block_an_idle_source() {
    let (_dir, path, db) = db();
    enable(&db);
    add_task(&db, "other");
    db.execute_batch("INSERT INTO journal.session_events VALUES('other',6,'next','run.started','open',NULL,'{}','0')").unwrap();
    let ready = next_source(&path).unwrap().expect("other cursor is behind");
    assert_eq!(ready.session, "s");
    db.execute_batch(
        "INSERT INTO journal.history_runs VALUES('other','open',6,NULL,0,NULL);
        UPDATE journal.history_cursor SET through_sequence=latest;",
    )
    .unwrap();
    let ready = next_source(&path)
        .unwrap()
        .expect("other run is interrupted");
    assert_eq!(ready.session, "s");
    assert!(commit(&path, &ready, Ok("note")).unwrap());
    assert!(
        next_source(&path).unwrap().is_none(),
        "other itself is still unsettled"
    );
    db.execute_batch("INSERT INTO journal.session_events VALUES('other',7,'done','run.settled','open',NULL,'{\"outcome\":\"cancelled\"}','0');
        UPDATE journal.history_runs SET outcome='cancelled' WHERE run_id='open';
        UPDATE journal.history_cursor SET through_sequence=latest;").unwrap();
    assert_eq!(next_source(&path).unwrap().unwrap().session, "other");
}

#[test]
fn an_empty_visible_excerpt_does_not_starve_the_next_task() {
    let (_dir, path, db) = db();
    enable(&db);
    add_task(&db, "empty");
    db.execute(
        "UPDATE journal.session_events SET payload_json=json_set(payload_json,'$.content',?1)
        WHERE session_id='empty' AND sequence=2",
        [format!("{}later", " \t\n\u{3000}".repeat(600))],
    )
    .unwrap();
    db.execute_batch(
        "UPDATE journal.session_events SET occurred_at=CAST((unixepoch()-90)*1000 AS TEXT)
        WHERE session_id='empty' AND sequence=5",
    )
    .unwrap();
    assert_eq!(
        next_source(&path)
            .unwrap()
            .expect("older readable source")
            .session,
        "s"
    );
}

#[test]
fn recheck_before_dispatch_and_accept_an_already_paid_note_during_new_activity() {
    let (_dir, path, db) = db();
    enable(&db);
    let source = next_source(&path).unwrap().unwrap();
    assert!(can_send(&path, &source).unwrap());
    db.execute_batch(
        "INSERT INTO journal.session_events VALUES('s',6,'new','run.started','next',NULL,'{}','0')",
    )
    .unwrap();
    assert!(!can_send(&path, &source).unwrap());
    assert!(commit(&path, &source, Ok("already paid")).unwrap());
    assert_eq!(lookup(&path, "s", "r").as_deref(), Some("already paid"));
    db.execute_batch("UPDATE journal.history_cursor SET through_sequence=latest;")
        .unwrap();
    assert!(!can_send(&path, &source).unwrap());
    db.execute_batch(
        "INSERT INTO history_disabled_sessions VALUES('s'); DELETE FROM history_disabled_sessions;",
    )
    .unwrap();
    assert!(!can_send(&path, &source).unwrap());
    assert!(!commit(&path, &source, Err("late failure")).unwrap());
    let fresh = next_source(&path).unwrap().unwrap();
    assert!(can_send(&path, &fresh).unwrap());
    assert!(commit(&path, &fresh, Err("provider unavailable")).unwrap());
    assert!(
        next_source(&path).unwrap().is_none(),
        "provider failure must still pause"
    );
}

#[test]
fn many_interrupted_chats_do_not_block_eligible_notes_after_restart() {
    let (_dir, path, db) = db();
    enable(&db);
    let tx = db.unchecked_transaction().unwrap();
    let mut expected = std::collections::HashSet::from(["s".to_string()]);
    for i in 0..256 {
        let session = format!("chat-{i:03}");
        add_task(&tx, &session);
        match i % 4 {
            0 => {
                expected.insert(session);
            }
            1 => {
                tx.execute(
                    "INSERT INTO history_disabled_sessions VALUES(?1)",
                    [session],
                )
                .unwrap();
            }
            2 => {
                tx.execute(
                    "UPDATE journal.history_cursor SET through_sequence=0 WHERE session_id=?1",
                    [session],
                )
                .unwrap();
            }
            _ => {
                tx.execute(
                    "INSERT INTO journal.history_runs VALUES(?1,'interrupted',6,NULL,0,NULL)",
                    [session],
                )
                .unwrap();
            }
        }
    }
    tx.commit().unwrap();
    drop(db);
    while let Some(source) = next_source(&path).unwrap() {
        assert!(
            expected.remove(&source.session),
            "unexpected or repeated task {}",
            source.session
        );
        if source.session != "s" {
            assert!(source.text.contains(&source.session));
        }
        assert!(can_send(&path, &source).unwrap());
        assert!(commit(&path, &source, Ok("summary")).unwrap());
        assert_eq!(
            lookup(&path, &source.session, "r").as_deref(),
            Some("summary")
        );
    }
    assert!(expected.is_empty());
}

#[test]
fn large_plain_history_only_selects_its_edited_task() {
    let (_dir, path, db) = db();
    enable(&db);
    // Thousands of plain turns should not turn one old revision into an
    // invitation to summarize every later request.
    let turns = 8192;
    let tx = db.unchecked_transaction().unwrap();
    tx.execute_batch(
        "UPDATE journal.history_runs SET failed=0;
        INSERT INTO journal.session_events VALUES('s',6,'edit','conversation.revised',NULL,NULL,
            '{\"commandId\":\"m1\",\"fromSequence\":2,\"throughSequence\":5}','0');",
    )
    .unwrap();
    tx.execute("WITH RECURSIVE turns(i) AS (VALUES(1) UNION ALL SELECT i+1 FROM turns WHERE i<?1),
        events(position,kind) AS (VALUES(1,'input.accepted'),(2,'message.committed'),(3,'run.started'),(4,'run.settled'))
        INSERT INTO journal.session_events
        SELECT 's',2+i*4+position,'event-'||i||'-'||position,kind,
            CASE WHEN position>2 THEN 'r'||i END,NULL,
            CASE position
                WHEN 1 THEN json_object('commandId','m'||i,'messageId','m'||i,'text','plain')
                WHEN 2 THEN json_object('role','user','messageId','m'||i,'content','plain')
                WHEN 3 THEN json_object('inputMessageId','m'||i)
                ELSE json_object('outcome','completed') END,
            CAST((unixepoch()-180)*1000 AS TEXT)
        FROM turns CROSS JOIN events ORDER BY i,position", [turns]).unwrap();
    tx.execute_batch("INSERT INTO journal.history_locations(session_id,sequence,message_id,run_id,occurred_at,origin)
        SELECT session_id,sequence,json_extract(payload_json,'$.messageId'),'r'||((sequence-4)/4),occurred_at,event_id
        FROM journal.session_events WHERE sequence>6 AND event_type='message.committed';
        INSERT INTO journal.history_runs SELECT session_id,run_id,sequence,NULL,0,'completed'
        FROM journal.session_events WHERE sequence>6 AND event_type='run.started';
        UPDATE journal.history_cursor SET through_sequence=latest;").unwrap();
    tx.commit().unwrap();
    let started = std::time::Instant::now();
    let edited = next_source(&path).unwrap().expect("edited task");
    eprintln!(
        "task-note selection over {turns} turns: {:?}",
        started.elapsed()
    );
    assert_eq!(edited.run, "r1");
    assert!(commit(&path, &edited, Ok("edited task")).unwrap());
    assert!(next_source(&path).unwrap().is_none());
}

#[test]
fn idle_admission_distinguishes_execution_from_passive_waits_and_legacy_services() {
    for response in [
        json!({"active":true,"keepAwake":false}),
        json!({"active":true,"executing":true}),
    ] {
        assert!(session_busy(&response).unwrap());
    }
    for response in [
        json!({"active":false}),
        json!({"active":true,"keepAwake":true,"executing":false}),
        json!({"active":true,"keepAwake":false,"executing":false}),
    ] {
        assert!(!session_busy(&response).unwrap());
    }
    assert!(session_busy(&json!({})).is_err());
    assert!(session_busy(&json!({"active":false,"executing":"no"})).is_err());
}

#[test]
fn earlier_notes_survive_timestamp_ties_forget_and_revocation() {
    let (_dir, path, db) = db();
    add_task(&db, "t");
    db.execute_batch(
        "WITH RECURSIVE ids(i) AS (VALUES(1) UNION ALL SELECT i+1 FROM ids WHERE i<101)
         INSERT INTO journal.history_locations(session_id,sequence,message_id,run_id,occurred_at,origin)
         SELECT session_id,10+i,'m'||i,printf('run%03d',i),'0',session_id FROM ids CROSS JOIN session_catalog;
         INSERT INTO task_notes SELECT session_id,run_id,message_id,sequence,sequence,100,'small',session_id||run_id
         FROM journal.history_locations WHERE sequence>10;"
    ).unwrap();
    let (first, cursor) = note_page(&db, 0, None).unwrap();
    assert_eq!(first.len(), 100);
    assert_eq!(first[99]["body"], "trun002");
    forget_note(&db, "t", "run002").unwrap();
    assert!(lookup(&path, "t", "run002").is_none());
    assert_eq!(lookup(&path, "s", "run002").as_deref(), Some("srun002"));
    db.execute_batch("INSERT INTO task_notes VALUES('t','r','m',2,5,101,'small','new')")
        .unwrap();
    let (second, next) = note_page(&db, 0, cursor.as_ref()).unwrap();
    let (end, none) = note_page(&db, 0, next.as_ref()).unwrap();
    let expected: Vec<_> = ["t", "s"]
        .into_iter()
        .flat_map(|session| (1..=101).rev().map(move |n| format!("{session}run{n:03}")))
        .collect();
    let shown: Vec<_> = first
        .iter()
        .chain(&second)
        .chain(&end)
        .map(|n| n["body"].as_str().unwrap())
        .collect();
    assert_eq!(shown, expected);
    assert_eq!(end.len(), 2);
    assert!(none.is_none());
    assert_eq!(note_page(&db, 0, None).unwrap().0[0]["body"], "new");
    db.execute_batch("INSERT INTO history_disabled_sessions VALUES('t')")
        .unwrap();
    // A continued read using the old second page must restart at the current first page.
    let epoch = db
        .query_row("SELECT epoch FROM task_note_policy", [], |row| row.get(0))
        .unwrap();
    let (reset, _) = note_page(&db, epoch, next.as_ref()).unwrap();
    assert_eq!(reset[0]["body"], "srun101");
    forget_note(&db, "s", "run002").unwrap();
    let (remaining, next) = note_page(&db, epoch, cursor.as_ref()).unwrap();
    assert_eq!(remaining.len(), 100);
    assert!(next.is_none());
    db.execute_batch("UPDATE history_preferences SET enabled=0")
        .unwrap();
    assert!(note_page(&db, 0, cursor.as_ref()).unwrap().0.is_empty());
}
