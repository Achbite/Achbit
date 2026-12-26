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
    let outside = st._root.path().canonicalize().unwrap().join("attached");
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
        "SELECT json_array(type, attempt, payload->>'$.fromStatus') FROM collab_events
         WHERE project='p' AND task=? AND type IN ('attempt.running','attempt.failed') ORDER BY seq",
        [task["id"].as_str().unwrap()],
    )
    .unwrap();
    assert_eq!(
        events,
        vec![json!(["attempt.failed", attempt_id, "queued"])]
    );
}

fn queue_attached_read(st: &Store, workspace: &str, sequence: i64) -> (Value, PathBuf) {
    let dir = st._root.path().canonicalize().unwrap().join(workspace);
    std::fs::create_dir(&dir).unwrap();
    let file = dir.join("brief.md");
    std::fs::write(&file, "sample").unwrap();
    Connection::open(&st.c)
        .unwrap()
        .execute(
            "INSERT INTO workspaces VALUES(?,?,?,NULL,'now')",
            params![workspace, workspace, dir.to_str().unwrap()],
        )
        .unwrap();
    let reference = format!("ref:{workspace}");
    st.fact(
        "a",
        sequence,
        "message.committed",
        "r",
        json!({
            "messageId":workspace,"role":"user","content":"Read the selected brief",
            "filesystemReferences":[{"referenceId":reference,"kind":"file","displayName":"brief.md",
                "workspaceId":workspace,"logicalPath":"brief.md"}]
        }),
    );
    (queue_read(st, workspace, &[&reference]), file)
}

fn corrupt_workspace(db: &Connection, workspace: &str) -> String {
    db.execute(
        "UPDATE workspaces SET canonical_root=CAST(x'80' AS TEXT) WHERE workspace_id=?",
        [workspace],
    )
    .unwrap();
    db.query_row(
        "SELECT canonical_root FROM workspaces WHERE workspace_id=?",
        [workspace],
        |row| row.get::<_, String>(0),
    )
    .unwrap_err()
    .to_string()
}

fn assert_single_reply(st: &Store, task: &Value, reason: &str) {
    let result = st.run_command(
        json!({"action":"message.wait","sessionId":"a","projectId":"p","replyTo":task["id"]}),
        true,
    );
    assert_eq!(result["deliveries"].as_array().unwrap().len(), 1);
    assert_eq!(result["deliveries"][0]["text"], reason);
}

#[test]
fn selected_resource_from_a_revised_input_cannot_be_delegated_again() {
    let st = external_reader();
    st.fact("a",1,"message.committed","r",json!({"role":"user","messageId":"m","content":"Read",
        "filesystemReferences":[{"referenceId":"ref:old","kind":"file","workspaceId":"w","logicalPath":"brief.md",
         "displayName":"brief.md","mediaType":"text/markdown","byteLength":6}]}));
    let original = queue_read(&st, "before", &["ref:old"]);
    st.fact(
        "a",
        2,
        "conversation.revised",
        "",
        json!({"fromSequence":1,"throughSequence":1}),
    );
    let error = st
        .cmd(
            json!({"action":"task.create","sessionId":"a","projectId":"p","memberId":"reader",
        "requestId":"after","title":"Read","referenceIds":["ref:old"]}),
            true,
        )
        .unwrap_err();
    assert!(error.to_string().contains("Attachment is unavailable"));
    transaction(&st.c, &st.s, |db| {
        let task = work::task(db, "p", id(&original, "id")?)?;
        assert_eq!(
            task["filesystemReferences"],
            original["filesystemReferences"]
        );
        Ok(())
    })
    .unwrap();
}

#[test]
fn missing_attachment_fails_only_its_queued_attempt_and_claims_the_next_once() {
    let st = external_reader();
    let (first, file) = queue_attached_read(&st, "outside", 1);
    let second = queue_read(&st, "second", &[]);
    std::fs::rename(&file, file.with_extension("moved")).unwrap();
    let original_error = format!(
        "Cannot open attachment brief.md: {}",
        file.canonicalize().unwrap_err()
    );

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
    assert_single_reply(&st, &first, &original_error);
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
    let (task, file) = queue_attached_read(&st, "outside", 1);
    let db = Connection::open(&st.c).unwrap();
    let expected = corrupt_workspace(&db, "outside");
    assert_eq!(claimed_external(&st.c, &st.s).unwrap_err(), expected);
    db.execute(
        "UPDATE workspaces SET canonical_root=? WHERE workspace_id='outside'",
        [file.parent().unwrap().to_str().unwrap()],
    )
    .unwrap();
    let job = claimed_external(&st.c, &st.s).unwrap().unwrap();
    assert_eq!(task["attempts"][0]["id"], job.attempt_id);
    assert_eq!(job.reference_paths, [file.canonicalize().unwrap()]);
}

#[test]
fn missing_attachment_fails_before_launch_and_the_next_job_receives_its_exact_path() {
    let st = external_reader();
    let dir = st._root.path().canonicalize().unwrap();
    Connection::open(&st.c)
        .unwrap()
        .execute(
            "INSERT INTO workspaces VALUES('outside','outside',?,NULL,'now')",
            [dir.to_str().unwrap()],
        )
        .unwrap();
    let reference = |id: &str, name: &str| {
        json!({"referenceId":id,"kind":"file","displayName":name,
        "logicalPath":name,"workspaceId":"outside","byteLength":6,"mediaType":"text/markdown"})
    };
    let name = "开发 规划.md";
    let selected = dir.join(name);
    std::fs::write(&selected, "sample").unwrap();
    let missing = dir.join("lost.md");
    std::fs::write(&missing, "sample").unwrap();
    st.fact(
        "a",
        1,
        "message.committed",
        "r",
        json!({"messageId":"m","role":"user","content":"Read",
        "filesystemReferences":[reference("ref:lost","lost.md"),reference("ref:ok",name)]}),
    );
    let first = queue_read(&st, "first", &["ref:lost"]);
    let second = queue_read(&st, "second", &["ref:ok"]);
    std::fs::remove_file(&missing).unwrap();
    let job = claimed_external(&st.c, &st.s).unwrap().unwrap();
    assert_eq!(second["id"], job.task_id);
    assert_eq!(job.reference_paths, [selected.clone()]);
    assert!(job.prompt.contains(
        &json!(achbit_kernel_runtime::file_access::process_visible_path(
            &selected
        ))
        .to_string()
    ));
    assert_rejected_before_launch(
        &st,
        &first,
        &format!(
            "Cannot open attachment lost.md: {}",
            missing.canonicalize().unwrap_err()
        ),
    );
}

#[test]
fn missing_external_workspace_does_not_record_a_running_attempt() {
    let st = external_reader();
    Connection::open(&st.c)
        .unwrap()
        .execute(
            "DELETE FROM project_workspace_bindings WHERE project_id='p'",
            [],
        )
        .unwrap();
    let first = queue_read(&st, "no-root", &[]);
    assert!(claimed_external(&st.c, &st.s).unwrap().is_none());
    assert_rejected_before_launch(&st, &first, "Project has no bound workspace");
}

#[test]
fn a_file_attachment_cannot_become_a_directory_or_a_different_file() {
    let st = Store::new();
    let dir = st._root.path().canonicalize().unwrap();
    let selected = dir.join("brief.md");
    std::fs::create_dir(&selected).unwrap();
    transaction(&st.c, &st.s, |db| {
        db.execute("INSERT INTO workspaces VALUES('outside','outside',?,NULL,'now')", [dir.to_str().unwrap()])?;
        let task = json!({"filesystemReferences":[{"workspaceId":"outside","kind":"file","logicalPath":"brief.md"}]});
        assert!(matches!(task_materials::external_paths(db, "p", &task), Err(task_materials::ExternalPathError::Unavailable(_))));
        let folder = json!({"filesystemReferences":[{"workspaceId":"outside","kind":"directory","logicalPath":"."}]});
        assert_eq!(task_materials::external_paths(db, "p", &folder).unwrap()[0].1,dir);
        #[cfg(unix)]
        {
            std::fs::remove_dir(&selected).unwrap();
            std::fs::write(dir.join("sibling"),"other").unwrap();
            std::os::unix::fs::symlink("sibling",&selected).unwrap();
            assert!(matches!(task_materials::external_paths(db, "p", &task), Err(task_materials::ExternalPathError::Unavailable(_))));
        }
        Ok(())
    }).unwrap();
}

#[test]
fn workspace_failure_precedes_a_missing_attachment() {
    let st = external_reader();
    let db = Connection::open(&st.c).unwrap();
    db.execute(
        "DELETE FROM project_workspace_bindings WHERE project_id='p'",
        [],
    )
    .unwrap();
    let (task, file) = queue_attached_read(&st, "outside", 1);
    std::fs::remove_file(file).unwrap();
    assert!(claimed_external(&st.c, &st.s).unwrap().is_none());
    assert_rejected_before_launch(&st, &task, "Project has no bound workspace");
    assert_single_reply(&st, &task, "Project has no bound workspace");
}

#[test]
fn storage_failure_rolls_back_prior_rejection_in_the_same_claim() {
    let st = external_reader();
    let (first, missing) = queue_attached_read(&st, "first", 1);
    let (second, file) = queue_attached_read(&st, "second", 2);
    std::fs::remove_file(&missing).unwrap();
    let db = Connection::open(&st.c).unwrap();
    let error = corrupt_workspace(&db, "second");
    assert_eq!(claimed_external(&st.c, &st.s).unwrap_err(), error);

    for queued in [&first, &second] {
        let pending = work::task(&db, "p", id(queued, "id").unwrap()).unwrap();
        assert_eq!(pending["status"], "queued");
        assert_eq!(pending["attempts"][0]["status"], "queued");
        assert_eq!(pending["attempts"][0]["id"], queued["attempts"][0]["id"]);
    }
    let recorded: i64 = db.query_row(
        "SELECT COUNT(*) FROM collab_events WHERE project='p' AND task=? AND
            (type IN ('attempt.running','attempt.failed') OR (type='message.sent' AND payload->>'$.type'='task.result'))",
        [id(&first, "id").unwrap()], |row| row.get(0),
    ).unwrap();
    assert_eq!(recorded, 0);

    db.execute(
        "UPDATE workspaces SET canonical_root=? WHERE workspace_id='second'",
        [file.parent().unwrap().to_str().unwrap()],
    )
    .unwrap();
    let job = claimed_external(&st.c, &st.s).unwrap().unwrap();
    assert_eq!(job.task_id, second["id"]);
    assert_eq!(job.attempt_id, second["attempts"][0]["id"]);
    assert_eq!(job.reference_paths, [file]);
    assert!(claimed_external(&st.c, &st.s).unwrap().is_none());
    let reason = format!(
        "Cannot open attachment brief.md: {}",
        missing.canonicalize().unwrap_err()
    );
    assert_rejected_before_launch(&st, &first, &reason);
    assert_single_reply(&st, &first, &reason);
}
