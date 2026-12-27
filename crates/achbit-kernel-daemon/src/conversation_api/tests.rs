use super::catalog::{catalog_session_ids, request_statuses, visible_session_ids};
use super::deletion::{deletion_cleanup_ids, partial_deletion_response};
use super::resources::{
    read_document_resource, read_file_change_response, read_provider_file, read_provider_image,
    read_reader_image,
};
use super::sessions::session_creation_failure;
use super::titles::title_request_excerpt;
use super::workspaces::prepare_session_workdir;
use super::*;
use std::future::ready;

fn status_rows(ids: &[Value]) -> Value {
    Value::Array(
        ids.iter()
            .map(|id| json!({"sessionId": id, "revision": 0, "run": null}))
            .collect(),
    )
}

#[tokio::test]
async fn status_batches_fit_the_transport_and_preserve_all_ids() {
    let ids: Vec<_> = (0..25_000).map(|i| format!("session:{i:032x}")).collect();
    let mut batches = 0;
    let (all, supported) = request_statuses(&ids, |data| {
        batches += 1;
        assert_eq!(data["includeReadingWindowCapability"], true);
        let frame = json!({
            "protocolVersion": "achbit.local-agent",
            "requestId": format!("host:{}", u64::MAX),
            "operation": "statuses",
            "data": data
        });
        assert!(frame.to_string().len() <= crate::session_service::MAX_FRAME_BYTES);
        let statuses = status_rows(data["sessionIds"].as_array().unwrap());
        ready(Ok(if batches == 1 {
            json!({"statuses": statuses, "readingWindowVersion": 1})
        } else {
            statuses
        }))
    })
    .await
    .unwrap();
    assert!(batches > 1);
    assert_eq!(
        Value::Array(all),
        status_rows(json!(ids).as_array().unwrap())
    );
    assert!(!supported, "a legacy batch cannot promise reading windows");
}

#[tokio::test]
async fn status_batches_negotiate_empty_catalogs_and_discard_partial_reads() {
    let empty = request_statuses(&[], |data| {
        assert_eq!(data["sessionIds"], json!([]));
        ready(Ok(json!({"statuses":[], "readingWindowVersion":1})))
    })
    .await
    .unwrap();
    assert_eq!(empty, (vec![], true));

    let ids = vec!["\\".repeat(300_000), "\"".repeat(300_000)];
    let error = request_statuses(&ids, |data| {
        if data["sessionIds"][0] == ids[1] {
            return ready(Err(SessionServiceError::new(
                "session_not_found",
                "deleted",
            )));
        }
        ready(Ok(status_rows(data["sessionIds"].as_array().unwrap())))
    })
    .await
    .unwrap_err();
    assert_eq!(error.code, "session_not_found");
    for bad in [json!({}), json!([])] {
        let error = request_statuses(&["a".into()], |_| ready(Ok(bad.clone())))
            .await
            .unwrap_err();
        assert_eq!(error.code, "session_service_response_invalid");
    }
}

#[tokio::test]
async fn status_batches_match_each_requested_id_once_even_when_reordered() {
    let ids = ["a".into(), "b".into(), "a".into()];
    let valid = status_rows(&[json!("a"), json!("a"), json!("b")]);
    let (all, _) = request_statuses(&ids, |_| ready(Ok(valid.clone())))
        .await
        .unwrap();
    assert_eq!(Value::Array(all), valid);

    for unexpected in [json!("b"), json!("c"), Value::Null] {
        let bad = status_rows(&[json!("a"), json!("b"), unexpected]);
        let error = request_statuses(&ids, |_| ready(Ok(bad.clone())))
            .await
            .unwrap_err();
        assert_eq!(error.code, "session_service_response_invalid");
    }
}

#[test]
fn stale_catalog_after_neighbor_deletion_keeps_only_recoverable_roots() {
    let tree = TemporaryTree::new("catalog-neighbor-deleted");
    let gui = crate::GuiState::open_at(&tree.0).unwrap();
    let catalog = gui.paths.catalog_store_path;
    let db = crate::conversation_catalog::catalog_connection(&catalog).unwrap();
    let journal_path = tree.0.join("journal.sqlite3");
    let journal = crate::local_agent_store::LocalAgentJournal::open(&journal_path).unwrap();
    let reader = crate::local_agent_store::SessionCatalogReader::open(&journal_path).unwrap();
    let candidates = ["survivor", "pending", "child", "complete"];
    for id in candidates {
        db.execute(
            "INSERT INTO session_catalog VALUES (?1,'Title',NULL,'[]',NULL,'now','now')",
            [id],
        )
        .unwrap();
    }
    journal
        .create_session("survivor", "Title", &json!([]), None, None)
        .unwrap();
    db.execute_batch(
        "INSERT INTO session_family_cleanup VALUES ('pending','pending',0,NULL,'a','o'), ('child','pending',1,NULL,'b','p');
         DELETE FROM session_catalog WHERE session_id='complete';"
    ).unwrap();
    let list = |sidebar| catalog_session_ids(&reader, &catalog, &candidates, sidebar);
    assert_eq!(list(true).unwrap(), ["survivor", "pending"]);
    assert_eq!(list(false).unwrap(), ["survivor"]);
    db.execute(
        "DELETE FROM session_family_cleanup WHERE session_id='child'",
        [],
    )
    .unwrap();
    assert_eq!(list(true).unwrap_err().code, "session_not_found");
    assert_eq!(list(false).unwrap_err().code, "session_not_found");
}

#[tokio::test(flavor = "current_thread")]
async fn startup_deletion_recovery_keeps_the_gui_and_async_worker_available() {
    let tree = TemporaryTree::new("startup-recovery");
    let state = crate::GuiState::open_at(&tree.0).unwrap();
    let lock =
        crate::conversation_catalog::catalog_connection(&state.paths.catalog_store_path).unwrap();
    let gui = Mutex::new(state);
    lock.execute_batch(
        "BEGIN EXCLUSIVE;
         INSERT INTO session_catalog VALUES ('pending','Title',NULL,'[]',NULL,'now','now');
         INSERT INTO session_family_cleanup VALUES ('pending','pending',0,NULL,'a','o');",
    )
    .unwrap();
    let roots = super::deletion::pending_deletion_roots(&gui);
    tokio::pin!(roots);
    tokio::select! {
        biased;
        _ = &mut roots => panic!("startup recovery returned while the catalog was locked"),
        _ = tokio::time::sleep(std::time::Duration::from_millis(20)) => {}
    }
    assert!(gui.try_lock().is_ok());
    lock.execute_batch("COMMIT").unwrap();
    assert_eq!(roots.await.unwrap(), ["pending"]);
}

#[tokio::test(flavor = "current_thread")]
async fn catalog_waiting_on_sqlite_leaves_the_gui_and_async_worker_available() {
    let tree = TemporaryTree::new("catalog-contention");
    let gui = Mutex::new(crate::GuiState::open_at(&tree.0).unwrap());
    let path = tree.0.join("catalog-reader.sqlite");
    let reader = crate::local_agent_store::SessionCatalogReader::open(&path).unwrap();
    let lock = rusqlite::Connection::open(&path).unwrap();
    lock.execute_batch("BEGIN EXCLUSIVE").unwrap();
    let response = visible_catalog_response(&gui, &reader, false);
    tokio::pin!(response);
    tokio::select! {
        biased;
        _ = &mut response => panic!("catalog returned while the database was locked"),
        _ = tokio::time::sleep(std::time::Duration::from_millis(20)) => {}
    }
    assert!(gui.try_lock().is_ok());
    lock.execute_batch("COMMIT").unwrap();
    assert!(response.await.0.ok);
}

#[tokio::test]
async fn sidebar_catalog_hides_provisioned_workers_and_reviewers_before_bind() {
    let tree = TemporaryTree::new("sidebar-owned-members");
    let mut gui = crate::GuiState::open_at(&tree.0).unwrap();
    let path = gui.paths.catalog_store_path.clone();
    assert!(sidebar_member_sessions(&path).unwrap().is_empty());
    let db = crate::conversation_catalog::catalog_connection(&path).unwrap();
    db.execute_batch(include_str!(
        "../../../../contracts/agent-runtime/collaboration.sql"
    ))
    .unwrap();
    db.execute(
        "INSERT INTO projects VALUES ('p','Project','now','now')",
        [],
    )
    .unwrap();
    let journal_path = tree.0.join("journal.sqlite3");
    let journal = crate::local_agent_store::LocalAgentJournal::open(&journal_path).unwrap();
    for id in ["center", "worker", "reviewer", "manual", "ordinary"] {
        journal
            .create_session(id, "New chat", &json!([]), None, None)
            .unwrap();
        db.execute(
            "INSERT INTO session_catalog VALUES (?1,'New chat','p','[]',NULL,'now','now')",
            [id],
        )
        .unwrap();
    }
    for (task, session, owner, provisioned) in [
        ("work", "worker", Some("center"), Some("worker")),
        ("review", "reviewer", Some("center"), Some("reviewer")),
        ("reuse", "manual", Some("center"), None),
        ("legacy", "ordinary", None, Some("ordinary")),
    ] {
        db.execute("INSERT INTO collab_tasks VALUES ('p',?1,'member','running',json_object('ownerSessionId',?2))",rusqlite::params![task,owner]).unwrap();
        // The worker has a lease but has not yet bound its run. The reviewer has a recorded Session.
        db.execute("INSERT INTO collab_attempts VALUES ('p',?1,?1,?2,NULL,'running',json_object('provisionedSessionId',?3))",
            rusqlite::params![task,(task != "work").then_some(session),provisioned]).unwrap();
    }
    gui.conversation_catalog = ConversationCatalog::load(&path).unwrap();
    assert!(gui.conversation_catalog.session("worker").is_some());
    let gui = Mutex::new(gui);
    let reader = crate::local_agent_store::SessionCatalogReader::open(&journal_path).unwrap();
    for management in [false, true] {
        let value = visible_catalog_response(&gui, &reader, management)
            .await
            .0
            .data
            .unwrap();
        let ids: HashSet<_> = value["sessions"]
            .as_array()
            .unwrap()
            .iter()
            .map(|s| s["id"].as_str().unwrap())
            .collect();
        assert_eq!(ids, HashSet::from(["center", "manual", "ordinary"]));
    }
    // The member plan/approval readers still subscribe to the real source Session by ID.
    assert_eq!(
        visible_session_ids(reader, path, vec!["worker".into()])
            .await
            .unwrap(),
        vec!["worker"]
    );
}

#[test]
fn partial_deletion_cleans_only_confirmed_sessions_and_keeps_failure() {
    let details =
        json!({"deletedSessionIds":["session:child"],"remainingSessionIds":["session:owner"]});
    let ids = deletion_cleanup_ids(&details, "session:owner", true).unwrap();
    assert_eq!(ids, vec!["session:child"]);
    let success = json!({"deleted":true,"deletedSessionIds":["session:child","session:owner"]});
    assert_eq!(
        deletion_cleanup_ids(&success, "session:owner", false)
            .unwrap()
            .len(),
        2
    );
    assert!(deletion_cleanup_ids(&details, "session:owner", false).is_err());
    for malformed in [
        json!({"deletedSessionIds":["session:child","session:child"],"remainingSessionIds":["session:owner"]}),
        json!({"deletedSessionIds":["session:child"],"remainingSessionIds":["session:child","session:owner"]}),
        json!({"deletedSessionIds":[""],"remainingSessionIds":["session:owner"]}),
    ] {
        assert!(deletion_cleanup_ids(&malformed, "session:owner", true).is_err());
    }
    let mut error = SessionServiceError::new("session_delete_partial", "original journal failure");
    error.details = Some(details.clone());
    let Json(cleaned) = partial_deletion_response(error.clone(), &ids, &[]);
    assert!(!cleaned.ok);
    assert_eq!(cleaned.error.as_deref(), Some("session_delete_partial"));
    assert_eq!(cleaned.message.as_deref(), Some("original journal failure"));
    let data = cleaned.data.unwrap();
    assert_eq!(data["deletedSessionIds"], details["deletedSessionIds"]);
    assert_eq!(data["remainingSessionIds"], details["remainingSessionIds"]);
    assert_eq!(data["hostCleanedSessionIds"], json!(["session:child"]));
    let Json(failed_cleanup) =
        partial_deletion_response(error, &[], &["original directory failure".into()]);
    assert!(!failed_cleanup.ok);
    assert_eq!(
        failed_cleanup.error.as_deref(),
        Some("session_delete_partial")
    );
    let message = failed_cleanup.message.unwrap();
    assert!(message.starts_with("original journal failure"));
    assert!(message.contains("original directory failure"));
    assert_eq!(
        failed_cleanup.data.unwrap()["hostCleanupErrors"],
        json!(["original directory failure"])
    );
}

#[test]
fn session_creation_failure_keeps_primary_and_failed_rollback_causes() {
    let code = "conversation_catalog_write_failed";
    let original = "original catalog write failure";
    let Json(rolled_back) = session_creation_failure(code, original.into(), Ok(json!({})));
    assert!(!rolled_back.ok);
    assert!(rolled_back.data.is_none());
    assert_eq!(rolled_back.error.as_deref(), Some(code));
    assert_eq!(rolled_back.message.as_deref(), Some(original));

    let Json(failed_rollback) = session_creation_failure(
        code,
        original.into(),
        Err(SessionServiceError::new(
            "session_service_response_timeout",
            "original delete failure",
        )),
    );
    assert!(!failed_rollback.ok);
    assert!(failed_rollback.data.is_none());
    assert_eq!(failed_rollback.error.as_deref(), Some(code));
    let message = failed_rollback.message.unwrap();
    assert!(message.starts_with(original));
    assert!(message.contains("session_service_response_timeout: original delete failure"));
}

#[test]
fn session_project_update_distinguishes_omitted_null_and_project_id() {
    let rename: UpdateConversationSessionRequest =
        serde_json::from_value(json!({"title": "Renamed"})).unwrap();
    assert_eq!(rename.title.as_deref(), Some("Renamed"));
    assert_eq!(rename.project_id, None);

    let independent: UpdateConversationSessionRequest =
        serde_json::from_value(json!({"projectId": null})).unwrap();
    assert_eq!(independent.project_id, Some(None));

    let moved: UpdateConversationSessionRequest =
        serde_json::from_value(json!({"projectId": "project:destination"})).unwrap();
    assert_eq!(moved.project_id, Some(Some("project:destination".into())));
    assert!(
        serde_json::from_value::<UpdateConversationSessionRequest>(json!({"projectId": 42}))
            .is_err()
    );
}

#[test]
fn document_resource_preserves_full_text_and_rejects_invalid_pdf_bytes() {
    let tree = TemporaryTree::new("document-read");
    for (name, media, content) in [
        (
            "报告.html",
            "text/html; charset=utf-8",
            "<!doctype html><h1>报告</h1>",
        ),
        (
            "report.md",
            "text/markdown; charset=utf-8",
            "# Report\n\n中文内容",
        ),
    ] {
        let path = tree.0.join(name);
        std::fs::write(&path, content).unwrap();
        let (actual_media, bytes) = read_document_resource(&path).unwrap();
        assert_eq!(actual_media, media);
        assert_eq!(bytes, content.as_bytes());
    }
    let pdf = tree.0.join("invalid.pdf");
    std::fs::write(&pdf, b"not a PDF").unwrap();
    assert!(read_document_resource(&pdf).is_err());
    assert!(read_document_resource(&tree.0.join("missing.html")).is_err());
    let text = tree.0.join("invalid.md");
    std::fs::write(&text, [0xff, 0xfe]).unwrap();
    assert!(read_document_resource(&text).is_err());
}

struct TemporaryTree(PathBuf);

impl TemporaryTree {
    fn new(label: &str) -> Self {
        let path = std::env::temp_dir().join(
            random_id(label)
                .expect("temporary tree identity")
                .replace(':', "-"),
        );
        std::fs::create_dir_all(&path).expect("create temporary tree");
        Self(path)
    }
}

impl Drop for TemporaryTree {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[tokio::test]
async fn reader_serves_display_images_without_changing_provider_formats() {
    let dir = tempfile::tempdir().unwrap();
    let svg =
        br#"<?xml version="1.0"?><svg xmlns="http://www.w3.org/2000/svg" width="1" height="1"/>"#;
    let mut bmp = vec![0; 58]; // One padded 24-bit pixel.
    bmp[..2].copy_from_slice(b"BM");
    bmp[2] = 58;
    bmp[10] = 54;
    bmp[14] = 40;
    bmp[18] = 1;
    bmp[22] = 1;
    bmp[26] = 1;
    bmp[28] = 24;
    for (name, bytes, media) in [
        ("图像.SVG", svg.as_slice(), "image/svg+xml"),
        ("图像.bmp", bmp.as_slice(), "image/bmp"),
    ] {
        let path = dir.path().join(name);
        fs::write(&path, bytes).unwrap();
        assert_eq!(
            read_reader_image(&path).await.unwrap(),
            (media, bytes::Bytes::copy_from_slice(bytes))
        );
        assert!(read_image_resource(&path).is_err());
    }
}

#[test]
fn conversation_title_reads_bounded_pasted_text_and_keeps_input_errors() {
    let tree = TemporaryTree::new("title-input");
    let path = tree.0.join("user-input.txt");
    fs::write(
        &path,
        format!("数据库检索与分析方案：{}", "中文响应耗时".repeat(4_000)),
    )
    .unwrap();
    let request =
        title_request_excerpt("请分析下面的产品需求", std::slice::from_ref(&path)).unwrap();
    let excerpt = request.split_once('\n').unwrap().1;
    assert!(excerpt.starts_with("请分析下面的产品需求\n数据库检索与分析方案："));
    assert_eq!(excerpt.chars().count(), 8_000);
    fs::remove_file(&path).unwrap();
    assert!(title_request_excerpt("请分析", &[path])
        .unwrap_err()
        .starts_with("conversation_title_input_read_failed:"));
}

#[test]
fn session_workdir_is_separate_stable_and_retains_contents_after_catalog_reopen() {
    let tree = TemporaryTree::new("session-workdir");
    let store = tree.0.join("catalog.sqlite3");
    let root = tree.0.join("working");
    let mut catalog = ConversationCatalog::load(&store).unwrap();
    catalog
        .write_rows(
            &store,
            vec![],
            None,
            Some(ConversationSessionRecord {
                id: "session:working".into(),
                title: "Preview".into(),
                title_source: Some(crate::conversation_catalog::ConversationTitleSource::Initial),
                workspace_bindings: vec![],
                project_id: None,
                profile_id: None,
                created_at: "now".into(),
                updated_at: "now".into(),
            }),
        )
        .unwrap();
    let (first, workspace) =
        prepare_session_workdir(&catalog, &root, "session:working", &store).unwrap();
    let workspace = workspace.unwrap();
    let directory = registered_workdir_root(&root, &workspace).unwrap();
    assert!(!directory
        .file_name()
        .unwrap()
        .to_string_lossy()
        .contains(':'));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            fs::metadata(&directory).unwrap().permissions().mode() & 0o077,
            0
        );
    }
    let draft = directory.join("preview.html");
    fs::write(&draft, "<h1>Edited draft</h1>").unwrap();
    catalog
        .write_rows(&store, vec![workspace], None, None)
        .unwrap();
    let mut reopened = ConversationCatalog::load(&store).unwrap();
    let (second, added) =
        prepare_session_workdir(&reopened, &root, "session:working", &store).unwrap();
    assert_eq!(first, second);
    assert!(added.is_none());
    assert_eq!(fs::read_to_string(&draft).unwrap(), "<h1>Edited draft</h1>");
    assert!(
        reopened
            .workspace(&first.workspace_id)
            .unwrap()
            .session_workdir
    );
    assert_eq!(reopened.management_value()["workspaces"], json!([]));
    reopened.remove_session(&store, "session:working").unwrap();
    assert!(ConversationCatalog::load(&store)
        .unwrap()
        .workspace(&first.workspace_id)
        .is_none());
}

#[test]
fn registered_workdir_keeps_its_original_path_and_cleanup_stays_in_the_private_store() {
    let tree = TemporaryTree::new("existing-workdir");
    let root = tree.0.join("working");
    let session = "session:existing";
    let legacy = root.join(if cfg!(windows) {
        "sha256-legacy"
    } else {
        "sha256:legacy"
    });
    fs::create_dir_all(&legacy).unwrap();
    fs::write(legacy.join("notes.txt"), "retained").unwrap();
    let store = tree.0.join("catalog.sqlite3");
    let mut catalog = ConversationCatalog::load(&store).unwrap();
    let workspace = ConversationWorkspaceRecord {
        workspace_id: "workspace:existing".into(),
        display_name: "Existing working directory".into(),
        canonical_root: fs::canonicalize(&legacy)
            .unwrap()
            .to_string_lossy()
            .into_owned(),
        owner_session_id: Some(session.into()),
        session_workdir: true,
        created_at: "now".into(),
    };
    catalog
        .write_rows(
            &store,
            vec![workspace.clone()],
            None,
            Some(ConversationSessionRecord {
                id: session.into(),
                title: "Existing".into(),
                title_source: None,
                workspace_bindings: vec![],
                project_id: None,
                profile_id: None,
                created_at: "now".into(),
                updated_at: "now".into(),
            }),
        )
        .unwrap();
    let reopened = ConversationCatalog::load(&store).unwrap();
    let (binding, created) = prepare_session_workdir(&reopened, &root, session, &store).unwrap();
    assert_eq!(binding.workspace_id, workspace.workspace_id);
    assert!(created.is_none());
    assert_eq!(fs::read_dir(&root).unwrap().count(), 1);
    let recorded = reopened.session_workdir(session).unwrap();
    let cleanup = registered_workdir_root(&root, recorded).unwrap();
    assert_eq!(
        fs::read_to_string(cleanup.join("notes.txt")).unwrap(),
        "retained"
    );
    assert!(registered_workdir_root(&tree.0, recorded).is_err());
}

#[test]
fn change_read_distinguishes_binary_deletions_text_and_missing_snapshots() {
    let tree = TemporaryTree::new("change-read");
    let binary = tree.0.join("binary-before");
    let text = tree.0.join("text-before");
    std::fs::write(&binary, b"\x7fELF\x00\x01").unwrap();
    std::fs::write(&text, "first\nsecond\n").unwrap();
    let mut change = json!({"workspaceId":"workspace:test", "path":"bin/demo", "before":{"exists":true,"contentRef":binary}, "after":{"exists":false}});
    let response = read_file_change_response(&change).0;
    assert_eq!(
        response.error.as_deref(),
        Some("file_change_binary_content")
    );
    assert!(response.message.unwrap().contains("bin/demo"));
    assert!(
        response.data.is_none(),
        "binary content is not an empty text diff"
    );
    change["before"]["contentRef"] = json!(text);
    let response = read_file_change_response(&change).0;
    assert!(response.ok);
    assert_eq!(response.data.unwrap()["before"], "first\nsecond\n");
    change["before"]["contentRef"] = json!(tree.0.join("missing"));
    assert_eq!(
        read_file_change_response(&change).0.error.as_deref(),
        Some("file_change_content_unavailable")
    );
}

fn catalog_fixture() -> ConversationCatalog {
    ConversationCatalog {
        workspaces: vec![ConversationWorkspaceRecord {
            workspace_id: "workspace:test".to_string(),
            display_name: "Test".to_string(),
            canonical_root: "/private/host/Test".to_string(),
            owner_session_id: None,
            session_workdir: false,
            created_at: "1".to_string(),
        }],
        changes: tokio::sync::watch::channel(()).0,
        projects: Vec::new(),
        sessions: vec![ConversationSessionRecord {
            id: "session:test".to_string(),
            title: "Test".to_string(),
            title_source: Some(crate::conversation_catalog::ConversationTitleSource::Initial),
            workspace_bindings: Vec::new(),
            project_id: None,
            profile_id: Some("profile:test".to_string()),
            created_at: "1".to_string(),
            updated_at: "1".to_string(),
        }],
    }
}

#[test]
fn generic_attach_command_must_match_host_catalog_binding() {
    let catalog = catalog_fixture();
    let valid = json!({
        "workspaceBinding": {
            "workspaceId": "workspace:test",
            "displayName": "Test",
        }
    });
    assert!(validate_directory_index_attach_command(&catalog, "session:test", &valid,).is_ok());

    let forged_name = json!({
        "workspaceBinding": {
            "workspaceId": "workspace:test",
            "displayName": "Forged",
        }
    });
    assert_eq!(
        validate_directory_index_attach_command(&catalog, "session:test", &forged_name,)
            .expect_err("forged display rejected")
            .0,
        "conversation_directory_index_binding_mismatch"
    );

    let unknown = json!({
        "workspaceBinding": {
            "workspaceId": "workspace:unknown",
            "displayName": "Unknown",
        }
    });
    assert_eq!(
        validate_directory_index_attach_command(&catalog, "session:test", &unknown)
            .expect_err("unknown workspace rejected")
            .0,
        "conversation_workspace_not_found"
    );
}

#[test]
fn message_filesystem_references_must_match_host_catalog() {
    let root = std::env::temp_dir().join(
        random_id("achbit-filesystem-reference-test")
            .expect("temporary reference identity")
            .replace(':', "-"),
    );
    std::fs::create_dir_all(&root).expect("create temporary reference directory");
    let mut catalog = catalog_fixture();
    catalog.workspaces[0].canonical_root =
        root.canonicalize().unwrap().to_string_lossy().to_string();
    let command = json!({
        "filesystemReferences": [{
            "referenceId": "reference:test",
            "workspaceId": "workspace:test",
            "logicalPath": ".",
            "displayName": "Test",
            "kind": "directory",
        }]
    });
    assert!(validate_message_filesystem_references(&catalog, "session:test", &command).is_ok());

    let forged = json!({
        "filesystemReferences": [{
            "referenceId": "reference:test",
            "workspaceId": "workspace:test",
            "logicalPath": ".",
            "displayName": "Forged",
            "kind": "directory",
        }]
    });
    assert_eq!(
        validate_message_filesystem_references(&catalog, "session:test", &forged)
            .expect_err("forged reference rejected")
            .0,
        "conversation_filesystem_reference_mismatch"
    );

    let projection = json!({
        "workspaceBindings": [],
        "messages": [{
            "filesystemReferences": [{
                "referenceId": "reference:test",
                "workspaceId": "workspace:test",
                "logicalPath": ".",
                "displayName": "Test",
                "kind": "directory",
            }]
        }]
    });
    assert!(projection_binds_directory(&projection, "workspace:test"));
    assert!(!projection_binds_directory(&projection, "workspace:other"));
    std::fs::remove_dir_all(root).expect("remove temporary reference directory");
}

#[cfg(unix)]
#[test]
fn selected_resource_resolves_user_links_once_and_rejects_later_substitution() {
    use std::os::unix::fs::symlink;

    let tree = tempfile::tempdir().unwrap();
    let root = tree.path().join("selection");
    std::fs::create_dir_all(root.join("other")).unwrap();
    let original = root.join("brief.md");
    std::fs::write(&original, "original").unwrap();
    std::fs::write(root.join("other/brief.md"), "replaced").unwrap();
    let alias = tree.path().join("link.md");
    symlink(&original, &alias).unwrap();
    let mut catalog = catalog_fixture();
    let inputs = [
        FilesystemReferencePathInput {
            kind: "file".into(),
            path: alias.display().to_string(),
        },
        FilesystemReferencePathInput {
            kind: "directory".into(),
            path: root.display().to_string(),
        },
    ];
    let mut workspaces = Vec::new();
    let refs = resolve_filesystem_references(&catalog, &mut workspaces, &inputs, "now").unwrap();
    catalog.workspaces.extend(workspaces);
    let validate = |item: &Value| {
        validate_message_filesystem_references(
            &catalog,
            "session:test",
            &json!({"filesystemReferences":[item]}),
        )
    };
    assert_eq!(refs[0]["logicalPath"], "brief.md");
    validate(&refs[0]).unwrap();
    validate(&refs[1]).unwrap();
    std::fs::remove_file(&original).unwrap();
    symlink("other/brief.md", &original).unwrap();
    assert_eq!(
        validate(&refs[0]).unwrap_err().0,
        "conversation_filesystem_reference_escape"
    );
    let moved = tree.path().join("moved");
    std::fs::rename(&root, &moved).unwrap();
    symlink(&moved, &root).unwrap();
    assert_eq!(
        validate(&refs[1]).unwrap_err().0,
        "conversation_filesystem_reference_escape"
    );
}

#[test]
fn file_reference_retains_original_target_and_catalog_identity() {
    let source_tree = TemporaryTree::new("achbit-reference-source");
    let source = source_tree.0.join("fixture.pdf");
    std::fs::write(&source, b"%PDF fixture bytes").expect("write source fixture");
    let mut catalog = catalog_fixture();
    let inputs = vec![FilesystemReferencePathInput {
        path: source.to_string_lossy().to_string(),
        kind: "file".to_string(),
    }];
    let mut workspaces = Vec::new();
    let references = resolve_filesystem_references(&catalog, &mut workspaces, &inputs, "now")
        .expect("resolve original file reference");
    assert_eq!(references.len(), 1);
    let reference = &references[0];
    assert_eq!(reference["kind"], "file");
    assert_eq!(reference["logicalPath"], "fixture.pdf");
    assert_eq!(reference["mediaType"], "application/pdf");
    assert_eq!(reference["byteLength"], 18);
    let workspace_id = reference["workspaceId"]
        .as_str()
        .expect("workspace identity");
    let workspace = workspaces
        .iter()
        .find(|workspace| workspace.workspace_id == workspace_id)
        .expect("resource address root");
    assert_eq!(workspace.owner_session_id, None);
    let referenced = PathBuf::from(&workspace.canonical_root).join("fixture.pdf");
    assert_eq!(referenced, source.canonicalize().unwrap());
    assert_eq!(
        std::fs::read(&referenced).expect("read original target"),
        b"%PDF fixture bytes"
    );

    std::fs::write(&source, b"changed source").expect("mutate source fixture");
    assert_eq!(
        std::fs::read(&referenced).expect("read changed original"),
        b"changed source"
    );
    catalog.workspaces.extend(workspaces);
    assert!(validate_message_filesystem_references(
        &catalog,
        "session:test",
        &json!({ "filesystemReferences": references.clone() }),
    )
    .is_ok());
    let mut additions = Vec::new();
    let again = resolve_filesystem_references(&catalog, &mut additions, &inputs, "later").unwrap();
    assert!(additions.is_empty());
    assert_eq!(again[0]["workspaceId"], references[0]["workspaceId"]);
    assert_ne!(again[0]["referenceId"], references[0]["referenceId"]);
}

#[test]
fn pdf_reference_requires_the_declared_media_type_plugin_selection() {
    let settings = json!({});
    let required_uri = crate::local_agent_plugins::plugin_uri_for_activation_media_type(
        &settings,
        "application/pdf",
        &HashSet::new(),
    )
    .expect("resolve activation owner")
    .expect("PDF activation owner");
    assert_eq!(required_uri, "plugin://pdf@first-party");
    let mut command = json!({
        "filesystemReferences": [{
            "referenceId": "reference:pdf",
            "workspaceId": "workspace:pdf",
            "logicalPath": "fixture.pdf",
            "displayName": "fixture.pdf",
            "kind": "file",
            "mediaType": "application/pdf",
            "byteLength": 18,
        }],
    });

    assert_eq!(
        validate_required_filesystem_plugins(&settings, &command, &[])
            .expect_err("missing PDF plugin selection")
            .0,
        "plugin_selection_required"
    );
    command["pluginSelections"] = json!([{
        "selectionId": "selection:pdf",
        "uri": required_uri,
        "label": "PDF reader",
    }]);
    assert!(validate_required_filesystem_plugins(&settings, &command, &[]).is_ok());
}

#[test]
fn native_pdf_reads_original_bytes_and_keeps_workspace_authority() {
    use base64::Engine;
    let tree = TemporaryTree::new("native-pdf");
    let bytes = b"%PDF-1.7\n\0\xffbinary";
    fs::write(tree.0.join("source.pdf"), bytes).unwrap();
    let mut workspace = catalog_fixture().workspaces.remove(0);
    workspace.canonical_root = tree.0.canonicalize().unwrap().to_string_lossy().to_string();
    workspace.owner_session_id = Some("session:pdf".into());
    let mut reference = crate::local_agent_api::LocalProviderFileReference {
        workspace_id: workspace.workspace_id.clone(),
        logical_path: "source.pdf".into(),
        media_type: "application/pdf".into(),
        display_name: "source.pdf".into(),
    };
    let file = read_provider_file(&workspace, "session:pdf", &reference).unwrap();
    assert_eq!(
        base64::engine::general_purpose::STANDARD
            .decode(&file.base64)
            .unwrap(),
        bytes
    );
    assert_eq!(file.filename, "source.pdf");
    assert!(read_provider_file(&workspace, "session:other", &reference).is_err());
    reference.logical_path = "../outside.pdf".into();
    assert!(read_provider_file(&workspace, "session:pdf", &reference).is_err());
    let other = b"%PDF-1.7\nother";
    fs::write(tree.0.join(" source.pdf"), other).unwrap();
    reference.logical_path = " source.pdf".into();
    let file = read_provider_file(&workspace, "session:pdf", &reference).unwrap();
    assert_eq!(
        base64::engine::general_purpose::STANDARD
            .decode(file.base64)
            .unwrap(),
        other
    );
    #[cfg(unix)]
    {
        fs::remove_file(tree.0.join(" source.pdf")).unwrap();
        std::os::unix::fs::symlink("source.pdf", tree.0.join(" source.pdf")).unwrap();
        assert!(read_provider_file(&workspace, "session:pdf", &reference)
            .unwrap_err()
            .contains("selected location"));
    }
    reference.logical_path = "missing.pdf".into();
    let cause = tree.0.join("missing.pdf").canonicalize().unwrap_err();
    assert!(read_provider_file(&workspace, "session:pdf", &reference)
        .unwrap_err()
        .contains(&cause.to_string()));
    reference.logical_path = "source.pdf".into();
    fs::write(tree.0.join("source.pdf"), b"not a PDF").unwrap();
    assert!(read_provider_file(&workspace, "session:pdf", &reference).is_err());
}

#[tokio::test]
async fn native_image_reads_only_the_selected_file() {
    use base64::Engine;
    let tree = TemporaryTree::new("native-image");
    let root = tree.0.canonicalize().unwrap();
    let selected = root.join(" image.png");
    image::DynamicImage::new_rgba8(1, 1)
        .save(&selected)
        .unwrap();
    image::DynamicImage::new_rgba8(2, 2)
        .save(root.join("image.png"))
        .unwrap();
    fs::copy(&selected, root.join("clipboard.png")).unwrap();
    let mut reference = crate::local_agent_api::LocalProviderImageReference {
        workspace_id: "input-workspace-private".into(),
        logical_path: "clipboard.png".into(),
        media_type: "image/png".into(),
    };
    let private = read_provider_image(root.to_str().unwrap(), &reference)
        .await
        .unwrap();
    assert_eq!(
        base64::engine::general_purpose::STANDARD
            .decode(private.base64)
            .unwrap(),
        fs::read(&selected).unwrap()
    );
    reference.logical_path = " image.png".into();
    let image = read_provider_image(root.to_str().unwrap(), &reference)
        .await
        .unwrap();
    assert_eq!(
        base64::engine::general_purpose::STANDARD
            .decode(image.base64)
            .unwrap(),
        fs::read(&selected).unwrap()
    );
    #[cfg(unix)]
    {
        fs::remove_file(&selected).unwrap();
        std::os::unix::fs::symlink("image.png", &selected).unwrap();
        assert!(read_provider_image(root.to_str().unwrap(), &reference)
            .await
            .unwrap_err()
            .contains("selected location"));
    }
}

#[test]
fn native_pdf_declaration_removes_only_the_redundant_reader_plugin_gate() {
    let command = json!({"filesystemReferences":[{"kind":"file", "mediaType":"application/pdf"}]});
    assert!(validate_required_filesystem_plugins(&json!({}), &command, &[]).is_err());
    assert!(validate_required_filesystem_plugins(
        &json!({}),
        &command,
        &["application/pdf".into()]
    )
    .is_ok());
    let disabled = json!({"plugins.disabled":json!(["plugin://pdf@first-party"]).to_string()});
    let (code, message) =
        validate_required_filesystem_plugins(&disabled, &command, &[]).unwrap_err();
    assert_eq!(code, "plugin_selection_unavailable");
    assert!(
        message.contains(
            if achbit_host_connection::plugin_artifact::bundles_pdf_reader() {
                "plugins enable native:achbit-pdf --plan"
            } else {
                "plugins install --market achbit-pdf --plan"
            }
        ),
        "{message}"
    );
    assert!(
        validate_required_filesystem_plugins(&disabled, &command, &["application/pdf".into()])
            .is_ok()
    );
}

#[tokio::test]
async fn background_cleanup_never_reopens_a_failed_archive_and_clears_only_on_settlement() {
    let tree = TemporaryTree::new("background-cleanup");
    let mut gui = crate::GuiState::open_at(&tree.0).unwrap();
    let path = gui.paths.catalog_store_path.clone();
    let db = crate::conversation_catalog::catalog_connection(&path).unwrap();
    db.execute_batch(
        "INSERT INTO session_catalog VALUES ('owner','Example',NULL,'[]',NULL,'now','now');
         INSERT INTO session_family_cleanup VALUES ('owner','owner',0,NULL,'a','o');
         INSERT INTO session_background_cleanup VALUES ('owner',NULL);",
    )
    .unwrap();
    gui.conversation_catalog = ConversationCatalog::load(&path).unwrap();
    let gui = Mutex::new(gui);
    let reader =
        crate::local_agent_store::SessionCatalogReader::open(&tree.0.join("empty.sqlite")).unwrap();
    let catalog = || async {
        visible_catalog_response(&gui, &reader, false)
            .await
            .0
            .data
            .unwrap()
    };
    assert!(catalog_session_ids(&reader, &path, &["owner"], true)
        .unwrap()
        .is_empty());
    assert_eq!(catalog().await["sessions"], json!([]));
    assert!(check_session_write(&gui.lock().unwrap(), "owner").is_err());
    assert!(crate::session_deletion::retry_background(&path, "owner").is_err());
    assert!(
        crate::session_deletion::record_failure(&path, "owner", "private directory changed")
            .unwrap()
    );
    let failed = catalog().await;
    assert_eq!(failed["sessions"], json!([]));
    assert_eq!(
        failed["deletionFailures"],
        json!([{"sessionId":"owner","title":"Example","message":"private directory changed"}])
    );
    crate::session_deletion::retry_background(&path, "owner").unwrap();
    assert!(catalog().await.get("deletionFailures").is_none());
    assert_eq!(
        crate::session_deletion::pending_root(&path, "owner")
            .unwrap()
            .as_deref(),
        Some("owner")
    );
    db.execute("DELETE FROM session_family_cleanup", [])
        .unwrap();
    assert!(crate::session_deletion::retry_background(&path, "owner").is_err());
    assert!(!crate::session_deletion::record_failure(&path, "owner", "stale").unwrap());
}
