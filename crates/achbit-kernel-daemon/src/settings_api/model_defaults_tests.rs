use super::*;
use std::fs;

fn pending_install(root: &FsPath) -> GuiState {
    let mut gui = GuiState::open_at(root).unwrap();
    let mut profiles = crate::llm_profiles::fixture_profiles();
    let mut second = profiles["profiles"][0].clone();
    second["id"] = json!("model:second");
    second["model"] = json!("second");
    profiles["profiles"].as_array_mut().unwrap().push(second);
    profiles["connections"][0]["credentialRef"] = json!("local-secret:first");
    model_connections::store(
        &mut gui,
        profiles.clone(),
        Some([("first".into(), Some("first".into()))].into()),
    )
    .unwrap();

    // Only profile delivery fails. The committed index owns the replacement key.
    let path = &gui.paths.llm_profiles_path;
    fs::rename(path, path.with_extension("saved")).unwrap();
    fs::create_dir(path).unwrap();
    profiles["connections"][0]["credentialRef"] = json!("local-secret:second");
    model_connections::store(
        &mut gui,
        profiles.clone(),
        Some(
            [
                ("first".into(), None),
                ("second".into(), Some("second".into())),
            ]
            .into(),
        ),
    )
    .unwrap_err();
    assert_eq!(gui.llm_profiles.usable().unwrap(), &profiles);
    gui
}

fn unblock(gui: &GuiState) {
    let path = &gui.paths.llm_profiles_path;
    fs::remove_dir(path).unwrap();
    fs::rename(path.with_extension("saved"), path).unwrap();
}

fn assert_reopened(root: &FsPath, expected: &Value) {
    let gui = GuiState::open_at(root).unwrap();
    let connection = model_connections::connection(&gui, "connection:fixture").unwrap();
    assert_eq!(
        model_connections::read_secret(&gui, &connection)
            .unwrap()
            .as_deref(),
        Some("second")
    );
    assert_eq!(gui.llm_profiles.usable().unwrap(), expected);
}

#[test]
fn selection_survives_replay_of_a_committed_key() {
    let root = tempfile::tempdir().unwrap();
    let mut gui = pending_install(root.path());
    unblock(&gui);
    select_default_profile(&mut gui, "model:second").unwrap();
    let expected = gui.llm_profiles.usable().unwrap().clone();
    assert_eq!(expected["defaultProfileId"], "model:second");
    drop(gui);
    assert_reopened(root.path(), &expected);
}

#[test]
fn conversation_effort_survives_replay_of_a_committed_key() {
    let root = tempfile::tempdir().unwrap();
    let gui = pending_install(root.path());
    unblock(&gui);
    let previous = gui.llm_profiles.usable().unwrap();
    let mut expected = previous.clone();
    expected["profiles"][0]["reasoningEffort"] = json!("high");
    let (raw, _) = crate::managed_plugins::preference_snapshot(&gui.paths.settings_path).unwrap();
    persist_conversation_defaults(&gui, previous, &expected, &raw, &json!({})).unwrap();
    drop(gui);
    assert_reopened(root.path(), &expected);
}

#[test]
fn unchanged_defaults_cannot_acknowledge_a_blocked_install() {
    let root = tempfile::tempdir().unwrap();
    let mut gui = pending_install(root.path());
    assert!(select_default_profile(&mut gui, "model:fixture").is_err());
    let previous = gui.llm_profiles.usable().unwrap();
    let (raw, _) = crate::managed_plugins::preference_snapshot(&gui.paths.settings_path).unwrap();
    assert!(persist_conversation_defaults(&gui, previous, previous, &raw, &json!({})).is_err());
}

#[test]
fn failed_second_file_restores_the_committed_profile() {
    let root = tempfile::tempdir().unwrap();
    let mut gui = pending_install(root.path());
    unblock(&gui);
    let previous = gui.llm_profiles.usable().unwrap().clone();
    let mut next = previous.clone();
    next["defaultProfileId"] = json!("model:second");
    gui.paths.settings_path = root.path().join("blocked-settings");
    fs::create_dir(&gui.paths.settings_path).unwrap();
    let settings = json!({"agent.subagents.enabled":true});
    persist_conversation_defaults(&gui, &previous, &next, &json!({}), &settings).unwrap_err();
    assert_eq!(
        read_optional_json_file(&gui.paths.llm_profiles_path)
            .unwrap()
            .as_ref(),
        Some(&previous)
    );
    drop(gui);
    assert_reopened(root.path(), &previous);
}

#[test]
fn selection_still_repairs_an_invalid_default() {
    let root = tempfile::tempdir().unwrap();
    let path = HostPaths::at(root.path()).llm_profiles_path;
    let mut profiles = crate::llm_profiles::fixture_profiles();
    profiles["defaultProfileId"] = json!("missing");
    atomic_write_json(&path, &profiles).unwrap();
    let mut gui = GuiState::open_at(root.path()).unwrap();
    assert!(gui.llm_profiles.usable().is_err());
    select_default_profile(&mut gui, "model:fixture").unwrap();
    profiles["defaultProfileId"] = json!("model:fixture");
    assert_eq!(
        read_optional_json_file(&path).unwrap().as_ref(),
        Some(&profiles)
    );
    assert_eq!(gui.llm_profiles.usable().unwrap(), &profiles);
}

#[test]
fn concurrent_plugin_disable_rolls_back_the_model_and_preserves_the_new_preference() {
    let root = tempfile::tempdir().unwrap();
    let gui = pending_install(root.path());
    unblock(&gui);
    let previous = gui.llm_profiles.usable().unwrap();
    let mut next = previous.clone();
    next["defaultProfileId"] = json!("model:second");
    let path = &gui.paths.settings_path;
    let (raw, _) = crate::managed_plugins::preference_snapshot(path).unwrap();
    let mut external = raw.clone();
    external["plugins.disabled"] =
        json!(r#"["plugin://documents@builtin","plugin://arxiv@first-party"]"#);
    atomic_write_json(path, &external).unwrap();

    for changes in [json!({"agent.subagents.maxConcurrent":2}), json!({})] {
        let error =
            persist_conversation_defaults(&gui, previous, &next, &raw, &changes).unwrap_err();
        assert!(error.contains("Preferences changed"), "{error}");
        assert_eq!(
            read_optional_json_file(path).unwrap().as_ref(),
            Some(&external)
        );
        assert_eq!(
            read_optional_json_file(&gui.paths.llm_profiles_path)
                .unwrap()
                .as_ref(),
            Some(previous)
        );
    }
    let expected = previous.clone();
    drop(gui);
    assert_reopened(root.path(), &expected);
}

#[test]
fn model_only_save_leaves_legacy_preferences_untouched() {
    let root = tempfile::tempdir().unwrap();
    let gui = pending_install(root.path());
    unblock(&gui);
    let previous = gui.llm_profiles.usable().unwrap();
    let mut next = previous.clone();
    next["defaultProfileId"] = json!("model:second");
    let path = &gui.paths.settings_path;
    let raw = json!({"plugins.disabled":r#"["plugin://documents@builtin"]"#});
    let bytes = serde_json::to_vec(&raw).unwrap();
    fs::write(path, &bytes).unwrap();
    persist_conversation_defaults(&gui, previous, &next, &raw, &json!({})).unwrap();
    assert_eq!(fs::read(path).unwrap(), bytes);
    drop(gui);
    assert_reopened(root.path(), &next);
}

#[test]
fn failed_save_refreshes_only_committed_plugin_disables() {
    let root = tempfile::tempdir().unwrap();
    let mut gui = GuiState::open_at(root.path()).unwrap();
    let original = gui.user_settings.clone();
    let mut notifications = gui.settings_changes.subscribe();
    let mut external = json!({
        "plugins.disabled":r#"["plugin://documents@builtin","plugin://arxiv@first-party"]"#,
        "agent.subagents.maxConcurrent":99
    });
    let mut expected = original.clone();
    expected["plugins.disabled"] = external["plugins.disabled"].clone();
    atomic_write_json(&gui.paths.settings_path, &external).unwrap();
    refresh_disabled_plugins(&mut gui);
    assert_eq!(gui.user_settings, expected);
    assert!(notifications.has_changed().unwrap());
    notifications.borrow_and_update();

    refresh_disabled_plugins(&mut gui);
    assert!(!notifications.has_changed().unwrap());
    external["plugins.disabled"] = json!("invalid");
    atomic_write_json(&gui.paths.settings_path, &external).unwrap();
    refresh_disabled_plugins(&mut gui);
    assert_eq!(gui.user_settings, expected);
    assert!(!notifications.has_changed().unwrap());

    atomic_write_json(&gui.paths.settings_path, &json!({})).unwrap();
    refresh_disabled_plugins(&mut gui);
    assert_eq!(gui.user_settings, original);
    assert!(notifications.has_changed().unwrap());
}
