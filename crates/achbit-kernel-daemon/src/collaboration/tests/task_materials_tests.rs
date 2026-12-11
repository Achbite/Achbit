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
