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
        let materials = task_materials::external_paths(db, "p", &task)?;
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
        json!({"action":"registry.save","expectedRevision":0,
        "entity":{"id":"pi","kind":"pi","name":"Pi","enabled":true,"executable":"pi"}}),
        false,
    );
    st.save("lead", "native", None, Some("a"));
    st.save("reader", "pi", Some("lead"), None);
    st
}

fn queue_read(st: &Store, request: &str, references: &[&str]) -> Value {
    st.run_command(
        json!({"action":"task.create","sessionId":"a","projectId":"p","memberId":"reader",
        "requestId":request,"title":"Read brief","referenceIds":references}),
        true,
    )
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

fn assert_rejected_before_launch(st: &Store, task: &Value, reason: &str) {
    let read = st.run_command(
        json!({"action":"attempt.read","projectId":"p","taskId":task["id"],
        "attemptId":task["attempts"][0]["id"]}),
        false,
    );
    let attempt = &read["attempt"];
    assert_eq!(read["task"]["status"], "failed");
    assert_eq!(attempt["status"], "failed");
    assert!(
        attempt["result"].as_str().unwrap().contains(reason),
        "{attempt}"
    );
    assert!(attempt.get("externalProcessRelease").is_none());
    let transitions: Vec<_> = Connection::open(&st.c).unwrap()
        .prepare("SELECT type FROM collab_events WHERE project='p' AND task=? AND type IN ('attempt.running','attempt.failed') ORDER BY seq").unwrap()
        .query_map([task["id"].as_str().unwrap()], |row| row.get::<_, String>(0)).unwrap()
        .collect::<Result<_,_>>().unwrap();
    assert_eq!(transitions, ["attempt.failed"]);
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
        &missing.canonicalize().unwrap_err().to_string(),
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
        assert!(task_materials::external_paths(db, "p", &task).is_err());
        let folder = json!({"filesystemReferences":[{"workspaceId":"outside","kind":"directory","logicalPath":"."}]});
        assert_eq!(task_materials::external_paths(db, "p", &folder)?[0].1,dir);
        #[cfg(unix)]
        {
            std::fs::remove_dir(&selected).unwrap();
            std::fs::write(dir.join("sibling"),"other").unwrap();
            std::os::unix::fs::symlink("sibling",&selected).unwrap();
            assert!(task_materials::external_paths(db, "p", &task).is_err());
        }
        Ok(())
    }).unwrap();
}
