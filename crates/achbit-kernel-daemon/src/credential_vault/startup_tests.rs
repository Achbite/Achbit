use super::*;
use crate::conversation_catalog::{ConversationCatalog, ConversationSessionRecord};
use crate::{llm_profiles, model_connections, GuiState};
use serde_json::json;

#[test]
fn locked_legacy_host_opens_history_and_retries_the_original_model_credential_after_unlock() {
    let root = tempfile::tempdir().unwrap();
    let paths = HostPaths::at(root.path());
    let legacy = &paths.llm_secrets_path;
    let mut old_profiles = llm_profiles::fixture_profiles();
    old_profiles.as_object_mut().unwrap().remove("connections");
    old_profiles["profiles"][0]
        .as_object_mut()
        .unwrap()
        .remove("connectionId");
    let model = old_profiles["defaultProfileId"].as_str().unwrap();
    crate::atomic_write_json(&paths.llm_profiles_path, &old_profiles).unwrap();
    crate::atomic_write_json(&paths.settings_path, &json!({"gui.colorTheme":"dark"})).unwrap();
    crate::atomic_write_json(legacy, &json!({(model): "fixture original"})).unwrap();
    let old_secret_bytes = fs::read(legacy).unwrap();

    // A previous Host can leave an intent on disk before the native write is allowed.
    let pending = Index {
        garbage: vec![Item {
            id: "fixture-precommit".into(),
            parts: 1,
            storage: Storage::System,
        }],
        ..Index::default()
    };
    persist(&index_path(legacy), &pending).unwrap();
    let mut catalog = ConversationCatalog::load(&paths.catalog_store_path).unwrap();
    let saved = ConversationSessionRecord {
        id: "session:previous".into(),
        title: "Previous conversation".into(),
        title_source: None,
        workspace_bindings: vec![],
        project_id: None,
        profile_id: Some(model.into()),
        created_at: "2026-12-03T10:00:00Z".into(),
        updated_at: "2026-12-03T10:00:00Z".into(),
    };
    catalog
        .write_rows(&paths.catalog_store_path, vec![], None, Some(saved))
        .unwrap();

    let scope = service(legacy);
    native::lock(&scope, true);
    let mut gui = GuiState::open_at(root.path()).expect("open existing host while vault is locked");
    assert_eq!(gui.user_settings["gui.colorTheme"], "dark");
    assert_eq!(
        gui.conversation_catalog
            .session("session:previous")
            .unwrap()
            .title,
        "Previous conversation"
    );
    let connection = model_connections::connection(&gui, &format!("connection:{model}")).unwrap();
    assert_eq!(
        connection.credential_ref,
        Some(format!("local-secret:{model}"))
    );
    let document = model_connections::document(&gui).unwrap();
    let attempts = || load(legacy).unwrap().map_or(0, |index| index.garbage.len());
    let mut previous = None;
    for _ in 0..3 {
        let read_error = model_connections::read_secret(&gui, &connection).unwrap_err();
        assert!(read_error.contains("fixture vault locked"), "{read_error}");
        let rotation = [(model.to_owned(), Some("fixture replacement".into()))].into();
        let save_error =
            model_connections::store(&mut gui, document.clone(), Some(rotation)).unwrap_err();
        assert!(save_error.contains("fixture vault locked"), "{save_error}");
        assert_eq!(fs::read(legacy).unwrap(), old_secret_bytes);
        assert_eq!(model_connections::document(&gui).unwrap(), document);
        let count = attempts();
        if let Some(previous) = previous {
            assert_eq!(
                count, previous,
                "locked retries accumulated discarded entries"
            );
        }
        previous = Some(count);
    }

    native::lock(&scope, false);
    assert_eq!(
        model_connections::read_secret(&gui, &connection)
            .unwrap()
            .as_deref(),
        Some("fixture original")
    );
    assert!(!legacy.exists());
    let index = load(legacy).unwrap().unwrap();
    assert!(index.legacy_retired && index.items.contains_key(model) && index.garbage.is_empty());
    assert_eq!(
        gui.conversation_catalog
            .session("session:previous")
            .unwrap()
            .profile_id
            .as_deref(),
        Some(model)
    );
}

#[test]
fn provider_import_and_catalog_are_independent_of_another_denied_legacy_entry() {
    let root = tempfile::tempdir().unwrap();
    let paths = HostPaths::at(root.path());
    let legacy = &paths.llm_secrets_path;
    let mut doc = llm_profiles::fixture_profiles();
    let mut second = doc["connections"][0].clone();
    second["id"] = json!("connection:other");
    second["credentialRef"] = json!("local-secret:unavailable");
    doc["connections"][0]["credentialRef"] = json!("local-secret:selected");
    doc["connections"].as_array_mut().unwrap().push(second);
    crate::atomic_write_json(&paths.llm_profiles_path, &doc).unwrap();
    crate::atomic_write_json(
        legacy,
        &json!({"selected":"fixture active", "unavailable":"fixture other"}),
    )
    .unwrap();
    let source = fs::read(legacy).unwrap();
    let scope = service(legacy);
    native::lock(&scope, true);
    let gui = GuiState::open_at(root.path()).unwrap();
    let pending = load(legacy).unwrap().unwrap().pending_imports.unwrap();
    let denied = format!("{}/{}", scope, account(&pending["unavailable"], 0));
    native::lock(&denied, true);
    let catalog = model_connections::summary(&gui).unwrap();
    assert_eq!(catalog["connections"].as_array().unwrap().len(), 2);
    assert!(catalog["connections"]
        .as_array()
        .unwrap()
        .iter()
        .all(|connection| connection["authStatus"] == "ready"));
    assert!(!catalog.to_string().contains("fixture active"));
    native::lock(&scope, false);
    let runtime = crate::resolve_llm_profile(&gui, Some("model:fixture")).unwrap();
    assert_eq!(runtime.api_key.as_deref(), Some("fixture active"));
    let state = load(legacy).unwrap().unwrap();
    assert!(state.items.contains_key("selected") && !state.items.contains_key("unavailable"));
    assert_eq!(fs::read(legacy).unwrap(), source);
    for _ in 0..2 {
        let error = read(&paths, "unavailable").unwrap_err();
        assert!(
            error.contains("write system credential") && error.contains("fixture vault locked")
        );
        assert_eq!(fs::read(legacy).unwrap(), source);
        let state = load(legacy).unwrap().unwrap();
        assert_eq!(
            state.pending_imports.as_ref().unwrap()["unavailable"].id,
            pending["unavailable"].id
        );
        assert!(state.garbage.is_empty());
    }
    drop(gui);
    let gui = GuiState::open_at(root.path()).unwrap();
    assert_eq!(
        crate::resolve_llm_profile(&gui, Some("model:fixture"))
            .unwrap()
            .api_key
            .as_deref(),
        Some("fixture active")
    );
    native::lock(&denied, false);
    assert_eq!(
        read(&paths, "unavailable").unwrap().as_deref(),
        Some("fixture other")
    );
    assert!(!legacy.exists());
    let state = load(legacy).unwrap().unwrap();
    assert!(state.legacy_retired && state.pending_imports.is_none() && state.items.len() == 2);
}

#[test]
fn partial_import_preserves_changed_source_and_revoked_references() {
    let root = tempfile::tempdir().unwrap();
    let paths = HostPaths::at(root.path());
    let legacy = &paths.llm_secrets_path;
    let source = json!({"one":"fixture one", "two":"fixture two"});
    crate::atomic_write_json(legacy, &source).unwrap();
    assert_eq!(read(&paths, "one").unwrap().as_deref(), Some("fixture one"));
    update(&paths, &json!({}), [("one".into(), None)].into(), None).unwrap();
    assert!(read(&paths, "one").unwrap().is_none());
    crate::atomic_write_json(
        legacy,
        &json!({"one":"fixture one","two":"new test bytes", "new":"new test entry"}),
    )
    .unwrap();
    assert!(read(&paths, "two")
        .unwrap_err()
        .contains("changed during migration"));
    assert!(legacy.exists());
    assert!(read(&paths, "one").unwrap().is_none());
    fs::remove_file(legacy).unwrap();
    assert!(read(&paths, "two")
        .unwrap_err()
        .contains("missing legacy credential file"));
    assert!(prepare_startup(&paths).is_ok());
    assert!(update(
        &paths,
        &json!({}),
        [("two".into(), Some("replacement".into()))].into(),
        None
    )
    .is_err());
}

#[test]
fn local_model_ignores_stale_credential_reference_while_vault_denies_access() {
    let root = tempfile::tempdir().unwrap();
    let paths = HostPaths::at(root.path());
    let mut doc = llm_profiles::fixture_profiles();
    doc["connections"][0] = json!({"id":"connection:fixture", "name":"Local", "adapterId":"ollama", "billingMode":"metered", "baseUrl":"http://127.0.0.1:11434", "credentialKind":"none","credentialRef":"local-secret:unused"});
    doc["profiles"][0]["kind"] = json!("ollama");
    crate::atomic_write_json(&paths.llm_profiles_path, &doc).unwrap();
    crate::atomic_write_json(&paths.llm_secrets_path, &json!({"unused":"fixture stale"})).unwrap();
    native::lock(&service(&paths.llm_secrets_path), true);
    let gui = GuiState::open_at(root.path()).unwrap();
    let runtime = crate::resolve_llm_profile(&gui, Some("model:fixture")).unwrap();
    assert!(runtime.api_key.is_none() && runtime.account_id.is_none());
    assert!(load(&paths.llm_secrets_path)
        .unwrap()
        .unwrap()
        .items
        .is_empty());
}
