use super::*;

fn save(st: &Store) -> Value {
    st.run_command(
        json!({"action":"registry.save","expectedRevision":0,
        "entity":{"id":"reviewer","kind":"pi","name":"Pi reviewer","executable":"pi"}}),
        false,
    )
}
fn request(entry: &Value, confirm: bool) -> Value {
    json!({"action":if confirm {"registry.remove"} else {"registry.remove.preview"},"id":entry["id"],
        "expectedRevision":entry["revision"],"instanceId":entry["instanceId"].as_str().unwrap_or("legacy")})
}
fn finish(st: &Store, req: &Value) -> R<()> {
    registry_removal::finish(&st.c, &st.s, st._root.path(), req)
}

#[test]
fn native_session_and_changed_revision_are_rejected_and_confirmation_rechecks_every_reference() {
    let st = Store::new();
    let native = st.run_command(json!({"action":"registry.resolve","id":"native"}), false);
    assert!(st.cmd(request(&native, true), false).is_err());
    let reg = save(&st);
    let confirm = request(&reg, true);
    assert!(st.cmd(confirm.clone(), true).is_err());
    let mut stale = confirm.clone();
    stale["expectedRevision"] = json!(0);
    assert!(st.cmd(stale, false).is_err());
    assert_eq!(
        st.run_command(request(&reg, false), false)["status"],
        "ready"
    );
    st.save("director", "native", None, Some("a"));
    st.save("reader", "reviewer", Some("director"), None);
    st.run_command(json!({"action":"task.create","projectId":"p","requestId":"r1","sessionId":"a","memberId":"reader","title":"Review design"}),true);
    st.run_command(json!({"action":"template.save","expectedRevision":0,"entity":{
            "id":"template","name":"Release reviewers","members":[{"id":"checker","name":"Check","registrationId":"reviewer"}]}}),false);
    transaction(&st.c,&st.s,|db|{
        db.execute("INSERT OR REPLACE INTO collab_team_defaults VALUES('p',?)", [json!({"members":[{"key":"m1","name":"Project reviewer","registrationId":"reviewer"}]}).to_string()])?;
        Ok(())
    }).unwrap();
    let result = st.run_command(confirm, false);
    assert_eq!(result["status"], "blocked");
    let refs = result["references"].as_array().unwrap();
    for (kind, key, name) in [
        ("member", "id", "reader"),
        ("team", "name", "Project reviewer"),
        ("template", "templateName", "Release reviewers"),
        ("attempt", "name", "Review design"),
    ] {
        assert!(
            refs.iter()
                .any(|reference| reference["kind"] == kind && reference[key] == name),
            "{kind}: {refs:?}"
        );
    }
    assert_eq!(
        st.run_command(json!({"action":"registry.resolve","id":"reviewer"}), false)["name"],
        "Pi reviewer"
    );
}

#[test]
fn failed_cleanup_remains_fenced_until_retry_and_new_registration_cannot_inherit_or_be_removed_by_old_request(
) {
    let st = Store::new();
    let reg = save(&st);
    let req = request(&reg, true);
    let storage = crate::external_agent::registration_storage_key(&reg).unwrap();
    let home = crate::external_agent::account_home_path(st._root.path(), &storage);
    std::fs::create_dir_all(home.parent().unwrap()).unwrap();
    let official = st._root.path().join("official-account-fixture");
    let executable = st._root.path().join("installed-cli-fixture");
    std::fs::write(&official, "keep official").unwrap();
    std::fs::write(&executable, "keep program").unwrap();
    // The unexpected file makes cleanup fail identically on Windows, Linux and macOS.
    std::fs::write(&home, "unexpected file").unwrap();
    assert_eq!(st.run_command(req.clone(), false)["status"], "pending");
    assert!(finish(&st, &req).is_err());
    assert!(st
        .cmd(json!({"action":"registry.resolve","id":"reviewer"}), false)
        .is_err());
    assert!(st
        .cmd(
            json!({"action":"registry.save","expectedRevision":1,"entity":reg}),
            false
        )
        .is_err());
    assert!(st
        .cmd(
            json!({"action":"registry.save","expectedRevision":0,"entity":reg}),
            false
        )
        .is_err());
    std::fs::remove_file(&home).unwrap();
    std::fs::create_dir_all(&home).unwrap();
    std::fs::write(home.join("private-login-fixture"), "registered").unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(&official, home.join("external-link")).unwrap();
    assert_eq!(st.run_command(req.clone(), false)["status"], "pending");
    let staging = transaction(&st.c, &st.s, |db| {
        registry_removal::detach(db, st._root.path(), &req)
    })
    .unwrap()
    .unwrap();
    assert!(!home.exists());
    assert!(staging.join("private-login-fixture").is_file());
    // Resume from the on-disk state after rename and before recursive reclamation.
    finish(&st, &req).unwrap();
    assert!(!staging.exists());
    assert!(!home.exists());
    assert_eq!(std::fs::read_to_string(official).unwrap(), "keep official");
    assert_eq!(std::fs::read_to_string(executable).unwrap(), "keep program");
    assert_eq!(st.run_command(req.clone(), false)["status"], "removed");
    let new_reg = save(&st);
    assert_ne!(new_reg["instanceId"], reg["instanceId"]);
    let new_storage = crate::external_agent::registration_storage_key(&new_reg).unwrap();
    let new_home = crate::external_agent::account_home_path(st._root.path(), &new_storage);
    assert_ne!(new_home, home);
    assert!(!new_home.exists());
    assert!(st.cmd(req.clone(), false).is_err());
    assert!(finish(&st, &req).is_err());
    assert_eq!(
        st.run_command(request(&new_reg, false), false)["status"],
        "ready"
    );
}

#[test]
fn successful_removal_leaves_frozen_execution_and_final_output_readable() {
    let st = Store::new();
    let reg = save(&st);
    st.save("director", "native", None, Some("a"));
    let mut member = st.save("reader", "reviewer", Some("director"), None);
    let task=st.run_command(json!({"action":"task.create","projectId":"p","requestId":"r","sessionId":"a","memberId":"reader","title":"Design review"}),true);
    let job = claimed_external(&st.c, &st.s).unwrap().unwrap();
    finish_external(&st.c, &st.s, &job, "succeeded", "Reviewed output").unwrap();
    member["registrationId"] = json!("native");
    st.run_command(json!({"action":"member.save","projectId":"p","expectedRevision":member["revision"],"entity":member}),false);
    let req = request(&reg, true);
    assert_eq!(st.run_command(req.clone(), false)["status"], "pending");
    finish(&st, &req).unwrap();
    let read=st.run_command(json!({"action":"attempt.read","projectId":"p","taskId":task["id"],"attemptId":job.attempt_id}),false);
    assert_eq!(read["attempt"]["registration"]["name"], "Pi reviewer");
    assert_eq!(read["attempt"]["result"], "Reviewed output");
}

#[test]
fn installed_program_inside_the_private_directory_blocks_removal_before_the_registration_is_fenced()
{
    let st = Store::new();
    let mut reg = save(&st);
    let storage = crate::external_agent::registration_storage_key(&reg).unwrap();
    let home = crate::external_agent::account_home_path(st._root.path(), &storage);
    std::fs::create_dir_all(&home).unwrap();
    let program = home.join("installed-program");
    std::fs::write(&program, "keep program").unwrap();
    reg["executable"] = json!(program);
    let saved = st.run_command(
        json!({"action":"registry.save","expectedRevision":1,"entity":reg}),
        false,
    );
    let command = request(&saved, true);
    let result = transaction(&st.c, &st.s, |db| {
        dispatch(db, &command, false)?;
        registry_removal::check_directories(db, st._root.path(), &command)
    });
    assert!(result.unwrap_err().to_string().contains("installation"));
    assert_eq!(
        st.run_command(json!({"action":"registry.resolve","id":"reviewer"}), false)["revision"],
        2
    );
    assert_eq!(std::fs::read_to_string(program).unwrap(), "keep program");
}

#[cfg(windows)]
#[test]
fn windows_nested_directory_junction_preserves_its_external_target() {
    let st = Store::new();
    let reg = save(&st);
    let storage = crate::external_agent::registration_storage_key(&reg).unwrap();
    let home = crate::external_agent::account_home_path(st._root.path(), &storage);
    std::fs::create_dir_all(&home).unwrap();
    let outside = st._root.path().join("outside");
    std::fs::create_dir(&outside).unwrap();
    std::fs::write(outside.join("keep.txt"), "outside").unwrap();
    // The arguments to the Windows builtin are fixed. No user-controlled path
    // is interpolated into its command line.
    let result = std::process::Command::new("cmd.exe")
        .args(["/d", "/c", "mklink", "/j", "inside", "..\\..\\outside"])
        .current_dir(&home)
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    assert_eq!(
        std::fs::read_to_string(home.join("inside/keep.txt")).unwrap(),
        "outside"
    );
    let req = request(&reg, true);
    assert_eq!(st.run_command(req.clone(), false)["status"], "pending");
    finish(&st, &req).unwrap();
    assert!(!home.exists());
    assert_eq!(
        std::fs::read_to_string(outside.join("keep.txt")).unwrap(),
        "outside"
    );
}
