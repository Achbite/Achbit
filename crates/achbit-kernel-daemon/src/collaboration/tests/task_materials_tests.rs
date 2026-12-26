use super::*;

#[test]
fn assignment_delivers_only_attached_records_selected_by_the_issuer() {
    let st = Store::new();
    st.save("lead", "native", None, Some("a"));
    st.save("reader", "native", Some("lead"), Some("b"));
    let file = json!({"referenceId":"ref:one","kind":"file","displayName":"brief.md","logicalPath":"brief.md","workspaceId":"outside","byteLength":6,"mediaType":"text/markdown"});
    let extra = json!({"referenceId":"ref:other","kind":"directory","logicalPath":".","workspaceId":"dir","displayName":"extra"});
    st.fact("a",1,"message.committed","r",json!({"messageId":"m","role":"user","content":"Read the selected brief","filesystemReferences":[file]}));
    st.fact("b",1,"message.committed","t",json!({"messageId":"other","role":"user","content":"Other input","filesystemReferences":[extra]}));
    let input = json!({"projectId":"p","action":"task.create","sessionId":"a","runId":"r","memberId":"reader","title":"Read brief","requestId":"a1","referenceIds":["ref:one"]});
    let mut wrong = input.clone();
    wrong["referenceIds"] = json!(["ref:other"]);
    wrong["requestId"] = json!("bad");
    assert!(st.cmd(wrong, true).is_err());
    let task = st.run_command(input, true);
    assert_eq!(task["filesystemReferences"], json!([file]));
    let job = st.run_command(json!({"action":"native.next"}), true);
    assert_eq!(job["job"]["filesystemReferences"], json!([file]));
    let outside = st._root.path().join("attached");
    std::fs::create_dir(&outside).unwrap();
    std::fs::write(outside.join("brief.md"), "sample").unwrap();
    transaction(&st.c, &st.s, |db| {
        db.execute(
            "INSERT INTO workspaces VALUES('outside','outside',?,NULL,'now')",
            [outside.to_str().unwrap()],
        )?;
        let materials = task_materials::external_paths(db, "p", &task).unwrap();
        assert_eq!(materials.len(), 1);
        assert_eq!(
            materials[0].1,
            outside.join("brief.md").canonicalize().unwrap()
        );
        let opinion = json!({"opinionFor":{"taskId":task["id"]}});
        assert_eq!(task_materials::references(db, "p", &opinion)?, vec![file]);
        Ok(())
    })
    .unwrap();
}

fn external_reader() -> Store {
    let st = Store::new();
    st.run_command(
        json!({"action":"registry.save","expectedRevision":0,"entity":{
            "id":"pi","name":"Pi","kind":"pi","executable":"pi","enabled":true
        }}),
        false,
    );
    st.save("lead", "native", None, Some("a"));
    st.save("reader", "pi", Some("lead"), None);
    st
}

fn queue_read(st: &Store, request: &str, references: &[&str]) -> Value {
    st.run_command(
        json!({"projectId":"p","action":"task.create","sessionId":"a","runId":"r",
            "memberId":"reader","title":request,"requestId":request,"referenceIds":references}),
        true,
    )
}

fn assert_rejected_before_launch(st: &Store, task: &Value, reason: &str) {
    let attempt_id = &task["attempts"][0]["id"];
    let read = st.run_command(
        json!({"action":"attempt.read","projectId":"p","taskId":task["id"],"attemptId":attempt_id}),
        false,
    );
    assert_eq!(read["task"]["status"], "failed");
    let attempt = &read["attempt"];
    assert_eq!(attempt["status"], "failed");
    assert_eq!(attempt["result"], reason);
    assert!(attempt.get("externalProcessRelease").is_none());
    let db = Connection::open(&st.c).unwrap();
    let assignment: String = db
        .query_row(
            "SELECT state FROM collab_assignments WHERE project='p' AND attempt=?",
            [attempt_id.as_str().unwrap()],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(assignment, "withdrawn");
    let events = json_rows(
        &db,
        "SELECT json_array(type, payload->>'$.fromStatus') FROM collab_events
         WHERE project='p' AND attempt=? AND type IN ('attempt.running','attempt.failed') ORDER BY seq",
        [attempt_id.as_str().unwrap()],
    )
    .unwrap();
    assert_eq!(events, vec![json!(["attempt.failed", "queued"])]);
}

fn queue_attached_read(st: &Store) -> Value {
    let file = st._root.path().join("brief.md");
    std::fs::write(&file, "sample").unwrap();
    Connection::open(&st.c)
        .unwrap()
        .execute(
            "INSERT INTO workspaces VALUES('outside','outside',?,NULL,'now')",
            [st._root.path().to_str().unwrap()],
        )
        .unwrap();
    st.fact(
        "a",
        1,
        "message.committed",
        "r",
        json!({
            "messageId":"m","role":"user","content":"Read the selected brief",
            "filesystemReferences":[{"referenceId":"ref:one","kind":"file","displayName":"brief.md",
                "workspaceId":"outside","logicalPath":"brief.md"}]
        }),
    );
    queue_read(st, "first", &["ref:one"])
}

#[test]
fn missing_attachment_fails_only_its_queued_attempt_and_claims_the_next_once() {
    let st = external_reader();
    let first = queue_attached_read(&st);
    let second = queue_read(&st, "second", &[]);
    let file = st._root.path().join("brief.md");
    std::fs::rename(&file, file.with_extension("moved")).unwrap();
    let original_error = file.canonicalize().unwrap_err().to_string();

    let job = claimed_external(&st.c, &st.s).unwrap().unwrap();
    assert_eq!(second["id"], job.task_id);
    assert_eq!(second["attempts"][0]["id"], job.attempt_id);
    assert!(claimed_external(&st.c, &st.s).unwrap().is_none());
    finish_external(&st.c, &st.s, &job, "succeeded", "done").unwrap();
    recover_external(&st.c, &st.s).unwrap();
    assert!(claimed_external(&st.c, &st.s).unwrap().is_none());
    assert_rejected_before_launch(&st, &first, &original_error);
    let starts: i64 = Connection::open(&st.c).unwrap().query_row(
        "SELECT COUNT(*) FROM collab_events WHERE project='p' AND attempt=? AND type='attempt.running'",
        [&job.attempt_id],
        |row| row.get(0),
    ).unwrap();
    assert_eq!(starts, 1);
    let result = st.run_command(
        json!({"action":"message.wait","sessionId":"a","projectId":"p","replyTo":first["id"]}),
        true,
    );
    assert_eq!(result["deliveries"].as_array().unwrap().len(), 1);
    assert_eq!(result["deliveries"][0]["text"], original_error);
}

#[test]
fn unbound_workspace_fails_before_launch_and_storage_errors_roll_back() {
    let st = external_reader();
    let db = Connection::open(&st.c).unwrap();
    db.execute(
        "DELETE FROM project_workspace_bindings WHERE project_id='p'",
        [],
    )
    .unwrap();
    let task = queue_read(&st, "unbound", &[]);
    db.execute_batch(
        "CREATE TRIGGER reject_failure BEFORE UPDATE OF status ON collab_attempts
         WHEN NEW.status='failed' BEGIN SELECT RAISE(ABORT,'fixture-write-unavailable'); END;",
    )
    .unwrap();
    let failure = claimed_external(&st.c, &st.s).unwrap_err();
    assert!(failure.contains("fixture-write-unavailable"), "{failure}");
    let pending = work::task(&db, "p", id(&task, "id").unwrap()).unwrap();
    assert_eq!(pending["status"], "queued");
    assert_eq!(pending["attempts"][0]["status"], "queued");
    db.execute_batch("DROP TRIGGER reject_failure").unwrap();
    assert!(claimed_external(&st.c, &st.s).unwrap().is_none());
    assert_rejected_before_launch(&st, &task, "Project has no bound workspace");
    assert!(
        failure.contains("Project has no bound workspace"),
        "{failure}"
    );
}

#[test]
fn unreadable_workspace_record_is_not_an_attachment_failure() {
    let st = external_reader();
    let task = queue_attached_read(&st);
    let db = Connection::open(&st.c).unwrap();
    db.execute(
        "UPDATE workspaces SET canonical_root=CAST(x'80' AS TEXT) WHERE workspace_id='outside'",
        [],
    )
    .unwrap();
    let expected = db
        .query_row(
            "SELECT canonical_root FROM workspaces WHERE workspace_id='outside'",
            [],
            |row| row.get::<_, String>(0),
        )
        .unwrap_err()
        .to_string();
    assert_eq!(claimed_external(&st.c, &st.s).unwrap_err(), expected);
    db.execute(
        "UPDATE workspaces SET canonical_root=? WHERE workspace_id='outside'",
        [st._root.path().to_str().unwrap()],
    )
    .unwrap();
    let job = claimed_external(&st.c, &st.s).unwrap().unwrap();
    assert_eq!(task["attempts"][0]["id"], job.attempt_id);
    assert_eq!(
        job.reference_paths,
        [st._root.path().join("brief.md").canonicalize().unwrap()]
    );
}
