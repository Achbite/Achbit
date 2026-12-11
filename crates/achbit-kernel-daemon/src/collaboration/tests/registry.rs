use super::*;

#[test]
fn new_registry_has_only_achbit_and_external_registration_is_explicit() {
    let st = Store::new();
    let entries = st.run_command(json!({"action":"registry.list"}), false)["registrations"].clone();
    assert_eq!(entries.as_array().unwrap().len(), 1);
    assert_eq!(entries[0]["id"], "native");
    assert_eq!(entries[0]["enabled"], true);
    let save = json!({"action":"registry.save","expectedRevision":0,
        "entity":{"id":"pi","kind":"pi","name":"Pi CLI","executable":"pi","enabled":false}});
    assert_eq!(st.run_command(save.clone(), false)["revision"], 1);
    assert!(st.cmd(save, false).is_err());
    assert_eq!(
        st.run_command(json!({"action":"registry.resolve","id":"pi"}), false)["enabled"],
        false
    );
}

#[test]
fn legacy_seed_cleanup_preserves_user_registrations_and_dependencies_after_reopen() {
    for reason in [
        "untouched",
        "edited",
        "explicit",
        "probed",
        "member",
        "template",
        "team",
        "attempt",
        "account",
    ] {
        let st = Store::new();
        let root = st._root.path();
        let account = crate::external_agent::account_home_path(root, "pi");
        transaction(&st.c, &st.s, |db| {
            for (id, name) in [("pi","Pi CLI"), ("dsh","DeepSeek Harness"), ("codex","Codex CLI")] {
                let old = json!({"id":id,"name":name,"kind":id,"enabled":false,"executable":id,
                    "model":"","effort":"","networkAccess":false,"revision":1});
                db.execute("INSERT INTO collab_registry VALUES(?,?)",params![id,old.to_string()])?;
            }
            let pi = registration(db, "pi")?;
            match reason {
                "edited" => {
                    dispatch(db, &json!({"action":"registry.save","expectedRevision":1,"entity":pi}), false)?;
                }
                "explicit" => {
                    // A user can deliberately register the old display name, PATH command and disabled state.
                    db.execute("DELETE FROM collab_registry WHERE id='pi'", [])?;
                    dispatch(db, &json!({"action":"registry.save","expectedRevision":0,"entity":pi}), false)?;
                }
                "probed" => save_probe(db, &pi, &Err("program unavailable".into()))?,
                "member" => {
                    db.execute("INSERT INTO collab_members VALUES('p','reviewer',NULL,'{\"registrationId\":\"pi\"}')", [])?;
                }
                "template" => {
                    dispatch(db, &json!({"action":"template.save","expectedRevision":0,
                        "entity":{"id":"team","name":"Team","members":[{"id":"reviewer","name":"Reviewer","registrationId":"pi"}]}}), false)?;
                }
                "team" => {
                    db.execute("INSERT INTO collab_team_defaults VALUES('p','{\"members\":[{\"registrationId\":\"pi\"}]}')", [])?;
                }
                "attempt" => {
                    db.execute("INSERT INTO collab_tasks VALUES('p','task','member','completed','{}')", [])?;
                    db.execute("INSERT INTO collab_attempts VALUES('p','task','attempt',NULL,NULL,'completed','{\"registration\":{\"id\":\"pi\"}}')", [])?;
                }
                "account" => std::fs::create_dir_all(&account).unwrap(),
                "untouched" => {}
                _ => unreachable!(),
            }
            Ok(())
        }).unwrap();
        let before = st.run_command(json!({"action":"registry.resolve","id":"pi"}), false);
        let migrate =
            || transaction(&st.c, &st.s, |db| entities::retire_external_seeds(db, root)).unwrap();
        migrate();
        if reason == "account" {
            std::fs::remove_dir(account).unwrap();
        }
        migrate();
        let entries =
            st.run_command(json!({"action":"registry.list"}), false)["registrations"].clone();
        let rows = entries.as_array().unwrap();
        assert_eq!(
            rows.len(),
            if reason == "untouched" { 1 } else { 2 },
            "{reason}"
        );
        assert_eq!(rows[0]["id"], "native");
        if reason != "untouched" {
            assert_eq!(rows[1], before, "{reason}");
        }
    }
}
