use super::*;

#[test]
fn settings_patch_requires_an_explicit_object() {
    let fixture = Fixture::new();
    let (path, before, changes) = {
        let gui = fixture.gui.lock().unwrap();
        (
            gui.paths.settings_path.clone(),
            gui.user_settings.clone(),
            gui.settings_changes.subscribe(),
        )
    };
    for body in [
        json!({"patch":{"workbench.language":"en-US"}}),
        json!({}),
        json!(null),
        json!([]),
        json!({"patches":null}),
        json!({"patches":[]}),
    ] {
        let response = fixture.publish_settings(body);
        assert!(!response.ok);
        assert_eq!(response.error.as_deref(), Some("invalid_user_settings"));
        assert!(!path.try_exists().unwrap());
        assert!(!changes.has_changed().unwrap());
        assert_eq!(fixture.gui.lock().unwrap().user_settings, before);
    }

    let saved = fixture.publish_settings(json!({"patches":{"workbench.language":"en-US"}}));
    assert!(saved.ok, "{:?}", saved.message);
    assert!(changes.has_changed().unwrap());
    let stored: Value = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
    assert_eq!(stored["workbench.language"], "en-US");
    let empty = fixture.publish_settings(json!({"patches":{}}));
    assert!(empty.ok);
    assert_eq!(empty.data.unwrap()["changedKeys"], json!([]));
}

#[test]
fn mcp_server_changes_match_one_snapshot_and_keep_other_connections() {
    let fixture = Fixture::new();
    let key = "mcp.servers";
    let original =
        json!({"id":"demo","name":"示例 Demo","command":"fixture","args":"--one","enabled":false});
    let mut edited = original.clone();
    edited["name"] = json!("重命名 Demo");
    let mut other = original.clone();
    other["id"] = json!("Demo");
    let change = |expected: &Value, replacement: &Value| {
        fixture.publish_settings(
            json!({"mcpServerChange":{ "expected":expected, "replacement":replacement }}),
        )
    };
    let set_all = |list: Value| {
        assert!(
            fixture
                .publish_settings(json!({"patches":{(key):list.to_string()}}))
                .ok
        );
    };
    set_all(json!([original]));
    assert!(change(&Value::Null, &other).ok);
    let mut updated = other.clone();
    updated["args"] = json!("--two");
    assert!(change(&other, &updated).ok);
    let saved = change(&original, &edited).data.unwrap();
    assert_eq!(saved["activation"], "nextRequest");
    assert_eq!(saved["changedKeys"], json!([key]));
    let current = json!([edited, updated]).to_string();
    assert_eq!(saved["settings"][key], current);
    let (path, changes) = {
        let gui = fixture.gui.lock().unwrap();
        (
            gui.paths.settings_path.clone(),
            gui.settings_changes.subscribe(),
        )
    };
    let before = std::fs::read(&path).unwrap();
    let mut toggled = other.clone();
    toggled["enabled"] = json!(true);
    let mut stale = other.clone();
    stale["name"] = json!("过期 Draft");
    for reply in [
        change(&other, &stale),
        change(&other, &toggled),
        change(&other, &Value::Null),
        change(&Value::Null, &other),
    ] {
        assert_eq!(reply.error.as_deref(), Some("mcp_server_changed"));
    }
    for malformed in [
        json!({"mcpServerChange":{"expected":edited}}),
        json!({"mcpServerChange":{"expected":edited,"replacement":null},"patches":{}}),
        json!({"mcpServerChange":{"expected":edited,"replacement":other}}),
    ] {
        assert!(!fixture.publish_settings(malformed).ok);
    }
    assert!(!changes.has_changed().unwrap());
    assert_eq!(std::fs::read(&path).unwrap(), before);
    assert_eq!(fixture.gui.lock().unwrap().user_settings[key], current);
    assert_eq!(
        fixture.runtime.active_runtime_settings().unwrap()[key],
        current
    );
    assert!(change(&updated, &Value::Null).ok);
    assert_eq!(
        fixture.runtime.active_runtime_settings().unwrap()[key],
        json!([edited]).to_string()
    );
    assert_eq!(
        change(&updated, &other).error.as_deref(),
        Some("mcp_server_changed")
    );
    set_all(json!([edited, edited]));
    assert_eq!(
        change(&edited, &Value::Null).error.as_deref(),
        Some("mcp_server_changed")
    );
}

#[test]
fn project_environment_patch_preserves_the_encoded_settings_contract() {
    let fixture = Fixture::new();
    let key = "agent.projectEnvironments";
    let publish = |value: Value| fixture.publish_settings(json!({"patches":{(key):value}}));
    let projects =
        json!({"project":{"kind":"wsl","distribution":"Ubuntu","worker":"/opt/achbit/kernel"}});
    let encoded = json!(projects.to_string());
    assert!(publish(encoded.clone()).ok);
    let unrelated = fixture.publish_settings(json!({"patches":{"workbench.language":"en-US"}}));
    assert_eq!(unrelated.data.unwrap()["settings"][key], encoded);
    let (path, changes) = {
        let gui = fixture.gui.lock().unwrap();
        (
            gui.paths.settings_path.clone(),
            gui.settings_changes.subscribe(),
        )
    };
    let before = std::fs::read(&path).unwrap();
    for invalid in [projects, json!([]), json!(false), json!(5)] {
        let rejected = publish(invalid);
        assert_eq!(
            rejected.error.as_deref(),
            Some("invalid_agent_runtime_settings")
        );
        assert!(rejected.message.unwrap().contains(key));
    }
    let malformed = publish(json!("{"));
    assert_eq!(
        malformed.error.as_deref(),
        Some("invalid_agent_runtime_settings")
    );
    assert!(malformed
        .message
        .unwrap()
        .contains("Invalid project execution settings"));
    assert!(!changes.has_changed().unwrap());
    assert_eq!(std::fs::read(&path).unwrap(), before);
    assert_eq!(fixture.gui.lock().unwrap().user_settings[key], encoded);

    let removed = publish(Value::Null);
    assert!(removed.ok);
    assert!(removed.data.unwrap()["settings"].get(key).is_none());
    let stored: Value = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
    assert!(stored.get(key).is_none());
}

#[test]
fn project_environment_save_checks_the_original_value_before_publication() {
    let key = "agent.projectEnvironments";
    let legacy = json!({"a":{"kind":"native"}});
    let fixture = Fixture::with_settings(Some(json!({(key):legacy})));
    let winner = json!({"a":{"kind":"native"},"b":{"kind":"native"}}).to_string();
    let save = |expected: Value, patches: Value| {
        fixture
            .publish_settings(json!({"patches": patches, "expectedProjectEnvironments": expected}))
    };

    let unrelated = fixture.publish_settings(json!({"patches":{"workbench.language":"en-US"}}));
    assert!(unrelated.ok);
    let accepted = save(legacy.clone(), json!({(key):winner}));
    assert!(accepted.ok, "{:?}", accepted.message);
    let (path, settings, changes) = {
        let gui = fixture.gui.lock().unwrap();
        (
            gui.paths.settings_path.clone(),
            gui.user_settings.clone(),
            gui.settings_changes.subscribe(),
        )
    };
    let before = std::fs::read(&path).unwrap();
    assert_eq!(settings[key], winner);
    assert_eq!(settings["workbench.language"], "en-US");
    for stale in [legacy.clone(), Value::Null, json!("{}")] {
        let rejected = save(
            stale,
            json!({(key):legacy.to_string(),"workbench.language":"zh-CN"}),
        );
        assert_eq!(
            rejected.error.as_deref(),
            Some("project_environments_changed")
        );
        assert!(!changes.has_changed().unwrap());
        assert_eq!(std::fs::read(&path).unwrap(), before);
        assert_eq!(fixture.gui.lock().unwrap().user_settings, settings);
    }
    let misplaced = save(json!(winner), json!({"workbench.language":"zh-CN"}));
    assert_eq!(misplaced.error.as_deref(), Some("invalid_user_settings"));
    assert!(save(json!(winner), json!({(key):null})).ok);
    assert!(save(Value::Null, json!({(key):"{}"})).ok);
}

#[test]
fn invalid_legacy_project_environment_blocks_only_project_runs_until_corrected() {
    use crate::conversation_catalog::{ConversationProjectRecord, ConversationSessionRecord};

    let key = "agent.projectEnvironments";
    let projects =
        json!({"project":{"kind":"wsl","distribution":"Ubuntu","worker":"/opt/achbit/kernel"}});
    let fixture = Fixture::with_settings(Some(json!({(key):projects})));
    {
        let mut gui = fixture.gui.lock().unwrap();
        assert_eq!(gui.user_settings[key], projects);
        crate::session_environment::prepare(&gui.user_settings, None, false).unwrap();
        let catalog = gui.paths.catalog_store_path.clone();
        gui.conversation_catalog
            .write_rows(
                &catalog,
                vec![],
                Some(ConversationProjectRecord {
                    id: "project".into(),
                    title: "Project".into(),
                    workspace_ids: vec![],
                    created_at: crate::now_text(),
                    updated_at: crate::now_text(),
                }),
                Some(ConversationSessionRecord {
                    id: "session:parent".into(),
                    title: "Project".into(),
                    title_source: None,
                    workspace_bindings: vec![],
                    project_id: Some("project".into()),
                    profile_id: None,
                    created_at: crate::now_text(),
                    updated_at: crate::now_text(),
                }),
            )
            .unwrap();
    }
    let other = fixture.prepare("child", false).unwrap();
    assert_eq!(other["environment"]["executionTarget"]["kind"], "native");
    Fixture::release(&fixture.runtime, "child", &other).unwrap();
    let unrelated = fixture.publish_settings(json!({"patches":{"workbench.language":"en-US"}}));
    assert_eq!(unrelated.data.unwrap()["settings"][key], projects);
    let error = fixture
        .prepare("parent", false)
        .err()
        .expect("invalid project target must not run natively");
    assert_eq!(error.code, "session_environment_invalid");
    assert!(error.message.contains(key));
    assert!(fixture.runtime.prepared_runs.lock().unwrap().is_empty());

    let corrected = json!({"project":{"kind":"native"}}).to_string();
    assert!(
        fixture
            .publish_settings(json!({"patches":{(key):corrected}}))
            .ok
    );
    let prepared = fixture.prepare("parent", false).unwrap();
    assert_eq!(prepared["environment"]["executionTarget"]["kind"], "native");
    Fixture::release(&fixture.runtime, "parent", &prepared).unwrap();
}

#[test]
fn shared_config_mcp_edit_keeps_external_additions_and_checks_the_latest_server() {
    let original = json!({"id":"demo","name":"Demo","command":"fixture","enabled":false});
    let fixture = Fixture::new();
    assert!(
        fixture
            .publish_settings(json!({"patches":{"mcp.servers":json!([original]).to_string()}}))
            .ok
    );
    let path = fixture.gui.lock().unwrap().paths.settings_path.clone();
    let other = json!({"id":"other","name":"Other","command":"fixture","enabled":false,"custom":7});
    let mut external =
        json!({"mcp.servers":json!([other,original]).to_string(),"workbench.language":"en-US"});
    crate::atomic_write_json(&path, &external).unwrap();
    let mut edited = original.clone();
    edited["name"] = json!("Renamed");
    let reply = fixture
        .publish_settings(json!({"mcpServerChange":{"expected":original,"replacement":edited}}));
    assert!(reply.ok, "{:?}", reply.message);
    external["mcp.servers"] = json!([other, edited]).to_string().into();
    assert_eq!(
        crate::read_optional_json_file(&path).unwrap().as_ref(),
        Some(&external)
    );
    assert_eq!(
        fixture.gui.lock().unwrap().user_settings["mcp.servers"],
        external["mcp.servers"]
    );

    external["mcp.servers"] = json!([other, original]).to_string().into();
    crate::atomic_write_json(&path, &external).unwrap();
    let before = std::fs::read(&path).unwrap();
    let changes = fixture.gui.lock().unwrap().settings_changes.subscribe();
    let stale =
        fixture.publish_settings(json!({"mcpServerChange":{"expected":edited,"replacement":null}}));
    assert_eq!(stale.error.as_deref(), Some("mcp_server_changed"));
    assert_eq!(std::fs::read(path).unwrap(), before);
    assert!(!changes.has_changed().unwrap());
}
