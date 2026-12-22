use super::*;

fn interrupted_before(path: &FsPath, next: &str) {
    let ddl = &CATALOG_SCHEMA[CATALOG_SCHEMA.find("CREATE TABLE").unwrap()..];
    let (prefix, _) = ddl
        .split_once(&format!("CREATE TABLE IF NOT EXISTS {next}"))
        .unwrap();
    Connection::open(path)
        .unwrap()
        .execute_batch(&format!("PRAGMA user_version=2; {prefix}"))
        .unwrap();
}

#[test]
fn failed_initialization_rolls_back_schema_and_version_on_close() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("catalog.sqlite3");
    let broken = CATALOG_SCHEMA.replace(
        "CREATE TABLE IF NOT EXISTS project_workspace_bindings",
        "INVALID SQL",
    );
    assert!(Connection::open(&path)
        .unwrap()
        .execute_batch(&broken)
        .is_err());
    let db = Connection::open(&path).unwrap();
    assert_eq!(
        db.query_row("PRAGMA user_version", [], |r| r.get::<_, u32>(0))
            .unwrap(),
        0
    );
    assert_eq!(
        db.query_row("SELECT count(*) FROM sqlite_schema", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        0
    );
    drop(db);
    ConversationCatalog::load(&path).unwrap();
    catalog_connection(&path).unwrap();
}

#[test]
fn legacy_empty_prefix_recovers_once() {
    for next in ["projects", "project_workspace_bindings", "session_catalog"] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("catalog.sqlite3");
        interrupted_before(&path, next);
        ConversationCatalog::load(&path).unwrap();
        catalog_connection(&path)
            .unwrap()
            .execute_batch("INSERT INTO projects VALUES('p','keep','1','1')")
            .unwrap();
        let reopened = ConversationCatalog::load(&path).unwrap();
        assert_eq!(reopened.projects[0].title, "keep");
    }
}

#[test]
fn missing_index_is_derivable_with_existing_rows() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("catalog.sqlite3");
    ConversationCatalog::load(&path).unwrap();
    catalog_connection(&path)
        .unwrap()
        .execute_batch(
            "INSERT INTO projects VALUES('p','keep','1','1');
        INSERT INTO session_catalog VALUES('s','session','p','[]',NULL,'1','1');
        DROP INDEX session_catalog_project_idx;",
        )
        .unwrap();
    ConversationCatalog::load(&path).unwrap();
    let db = catalog_connection(&path).unwrap();
    let id: String = db.query_row("SELECT session_id FROM session_catalog INDEXED BY session_catalog_project_idx WHERE project_id='p'", [], |r| r.get(0)).unwrap();
    assert_eq!(id, "s");
}

#[test]
fn ambiguous_catalog_is_preserved_byte_for_byte() {
    for extra in [
        "INSERT INTO projects VALUES('p','keep','1','1')",
        "ALTER TABLE projects ADD COLUMN unknown TEXT",
        "CREATE TABLE unknown(id TEXT)",
        "DROP TABLE workspaces",
        "DROP TABLE projects; DROP TABLE workspaces",
        "PRAGMA user_version=0",
        "PRAGMA user_version=3",
        "CREATE VIEW project_workspace_bindings AS SELECT * FROM projects",
        "CREATE TRIGGER injected AFTER INSERT ON projects BEGIN DELETE FROM projects; END",
        "DROP TABLE projects; DROP TABLE workspaces; PRAGMA user_version=0; CREATE TABLE sqliteX(id TEXT)",
        "journal",
    ] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("catalog.sqlite3");
        interrupted_before(&path, "project_workspace_bindings");
        if extra == "journal" {
            Connection::open(dir.path().join("session.sqlite3")).unwrap().execute_batch(
                "CREATE TABLE sessions(session_id TEXT PRIMARY KEY); INSERT INTO sessions VALUES('keep');"
            ).unwrap();
        } else {
            Connection::open(&path).unwrap().execute_batch(extra).unwrap();
        }
        let before = fs::read(&path).unwrap();
        assert!(ConversationCatalog::load(&path).is_err(), "{extra}");
        assert_eq!(fs::read(&path).unwrap(), before, "{extra}");
    }
}

#[test]
fn interrupted_catalog_with_legacy_collaboration_tables_recovers_only_when_empty() {
    for used in [true, false] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("catalog.sqlite3");
        interrupted_before(&path, "project_workspace_bindings");
        let db = Connection::open(&path).unwrap();
        let err = crate::collaboration::install_schema(&db).unwrap_err();
        assert!(err.to_string().contains("session_catalog"), "{err}");
        if used {
            db.execute_batch("INSERT INTO collab_migrations VALUES ('keep')")
                .unwrap();
        }
        drop(db);
        let before = fs::read(&path).unwrap();
        let loaded = ConversationCatalog::load(&path);
        if used {
            assert!(loaded.unwrap_err().contains("project_workspace_bindings"));
            assert_eq!(fs::read(&path).unwrap(), before);
        } else {
            assert!(loaded.unwrap().sessions.is_empty());
        }
    }
}

#[test]
fn bad_reference_rolls_back_index_recovery() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("catalog.sqlite3");
    let db = Connection::open(&path).unwrap();
    db.execute_batch(CATALOG_SCHEMA).unwrap();
    db.execute_batch(
        "DROP INDEX session_catalog_project_idx; PRAGMA foreign_keys=OFF;
        INSERT INTO session_catalog VALUES('s','keep','orphan','[]',NULL,'1','1');",
    )
    .unwrap();
    drop(db);
    let before = fs::read(&path).unwrap();
    assert!(ConversationCatalog::load(&path)
        .unwrap_err()
        .contains("foreign key"));
    assert_eq!(fs::read(&path).unwrap(), before);
}

#[test]
fn concurrent_first_commit_cannot_mix_an_old_version_with_new_tables() {
    use rusqlite::hooks::{AuthAction, AuthContext, Authorization};

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("catalog.sqlite3");
    let mut reader = Connection::open(&path).unwrap();
    // WAL lets the other connection commit while the reader holds its snapshot.
    reader.execute_batch("PRAGMA journal_mode=WAL").unwrap();
    let mut writer = Some(Connection::open(&path).unwrap());
    reader
        .authorizer(Some(move |ctx: AuthContext<'_>| {
            // Pause at the first schema query, after reading user_version.
            if matches!(ctx.action, AuthAction::Select) {
                if let Some(db) = writer.take() {
                    db.execute_batch(CATALOG_SCHEMA).unwrap();
                    db.execute_batch("INSERT INTO projects VALUES('p','keep','1','1')")
                        .unwrap();
                }
            }
            Authorization::Allow
        }))
        .unwrap();

    schema::initialize(&mut reader, &path).unwrap();
    schema::verify(&reader).unwrap();
    let title: String = reader
        .query_row(
            "SELECT title FROM projects WHERE project_id='p'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(title, "keep");
}

#[test]
fn concurrent_loaders_only_complete_a_prefix_once() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("catalog.sqlite3");
    interrupted_before(&path, "project_workspace_bindings");
    let barrier = std::sync::Barrier::new(8);
    std::thread::scope(|scope| {
        for _ in 0..8 {
            scope.spawn(|| {
                let mut db = Connection::open(&path).unwrap();
                db.busy_timeout(Duration::from_secs(5)).unwrap();
                barrier.wait();
                schema::initialize(&mut db, &path).unwrap();
                schema::verify(&db).unwrap();
            });
        }
    });
    ConversationCatalog::load(&path).unwrap();
}
