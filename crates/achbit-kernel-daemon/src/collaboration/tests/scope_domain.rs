use super::*;

#[test]
fn moving_scope_preserves_history_active_routes_and_frozen_attempt_workspaces() {
    let st = Store::new();
    st.fact(
        "a",
        1,
        "run.started",
        "r",
        json!({"runtimeSnapshot":{"collaborationRole":"planner"}}),
    );
    st.run_command(
        json!({"action":"coordinator.bind","projectId":"p","sessionId":"a","runId":"r"}),
        true,
    );
    st.save("m", "native", Some("coordinator-a"), None);
    let create = |p: &str, key: &str| {
        st.run_command(json!({"action":"task.create","projectId":p,"scopeSessionId":"a","requestId":key,"memberId":"m","title":"work"}),false)
    };
    let first = create("p", "first");
    let old_view = st.run_command(
        json!({"action":"bus.query","projectId":"p","scopeSessionId":"a"}),
        false,
    );
    transaction(&st.c, &st.s, |db| {
        db.execute(
            "INSERT INTO workspaces VALUES('next','next','/next',NULL,'1')",
            [],
        )?;
        db.execute(
            "INSERT INTO project_workspace_bindings VALUES('other',0,'next')",
            [],
        )?;
        db.execute(
            "UPDATE session_catalog SET project_id='other' WHERE session_id='a'",
            [],
        )?;
        Ok(())
    })
    .unwrap();
    let moved = st.run_command(
        json!({"action":"bus.query","projectId":"other","scopeSessionId":"a"}),
        false,
    );
    assert_eq!(old_view["events"], moved["events"]);
    let updated = create("other", "second");
    assert_eq!(updated["attempts"][0]["workspaceSnapshot"]["cwd"], "/next");
    assert_eq!(
        first["attempts"][0]["workspaceSnapshot"]["cwd"],
        "/workspace"
    );
    assert!(st
        .cmd(
            json!({"action":"bus.query","projectId":"p","scopeSessionId":"a"}),
            false
        )
        .is_err());
    transaction(&st.c, &st.s, |db| {
        crate::collaboration::scope_domain::remove_directory_project(db, "p").map_err(Failure)?;
        Ok(())
    })
    .unwrap();
    let saved=st.run_command(json!({"action":"attempt.read","projectId":"other","scopeSessionId":"a","memberId":"m","taskId":first["id"],"attemptId":first["attempts"][0]["id"]}),false);
    assert_eq!(saved["attempt"]["workspaceSnapshot"]["cwd"], "/workspace");
    assert!(st
        .cmd(json!({"action":"project.snapshot","projectId":"p"}), false)
        .is_err());
    let context = st.run_command(
        json!({"action":"project.context","sessionId":"a","runId":"r"}),
        true,
    );
    assert_eq!(context["memberId"], "coordinator-a");
    assert_eq!(
        st.run_command(
            json!({"action":"project.snapshot","projectId":"other","scopeSessionId":"a"}),
            false
        )["projectId"],
        "other"
    );
    transaction(&st.c, &st.s, |db| {
        db.execute("DELETE FROM session_catalog WHERE session_id='a'", [])?;
        assert_eq!(
            db.query_row(
                "SELECT count(*) FROM projects WHERE project_id='p'",
                [],
                |r| r.get::<_, i64>(0)
            )?,
            0
        );
        assert_eq!(
            db.query_row("SELECT count(*) FROM pragma_foreign_key_check", [], |r| r
                .get::<_, i64>(
                0
            ))?,
            0
        );
        Ok(())
    })
    .unwrap();
}

#[test]
fn private_cli_login_binds_the_current_scope_member_and_registration_incarnation() {
    let st = Store::new();
    let db = Connection::open(&st.c).unwrap();
    db.execute_batch(crate::session_deletion::SCHEMA).unwrap();
    for scope in ["a", "b"] {
        st.fact(
            scope,
            1,
            "run.started",
            "r",
            json!({"runtimeSnapshot":{"collaborationRole":"planner"}}),
        );
        st.run_command(
            json!({"action":"coordinator.bind","projectId":"p","sessionId":scope,"runId":"r"}),
            true,
        );
    }
    let reg = st.run_command(json!({"action":"registry.save","expectedRevision":0,"entity":{"kind":"dsh","id":"private-dsh","name":"Harness","enabled":true,"executable":"dsh"}}),false);
    st.save("owner-worker", "private-dsh", Some("coordinator-a"), None);
    let mut cmd = json!({"projectId":"p","scopeSessionId":"a","memberId":"owner-worker","id":reg["id"],"instanceId":reg["instanceId"]});
    assert!(verify_member_account(&st.c, &reg, &cmd).is_ok());
    cmd["scopeSessionId"] = json!("b");
    assert!(verify_member_account(&st.c, &reg, &cmd).is_err());
    cmd["scopeSessionId"] = json!("a");
    cmd["instanceId"] = json!("previous-installation");
    assert!(verify_member_account(&st.c, &reg, &cmd).is_err());
    cmd["instanceId"] = reg["instanceId"].clone();
    db.execute("INSERT INTO session_family_cleanup(root_session_id,session_id,ordinal,attachment_root,output_root) VALUES('a','a',0,'/tmp/a','/tmp/o')",[]).unwrap();
    assert!(verify_member_account(&st.c, &reg, &cmd)
        .unwrap_err()
        .contains("deleting"));
}
