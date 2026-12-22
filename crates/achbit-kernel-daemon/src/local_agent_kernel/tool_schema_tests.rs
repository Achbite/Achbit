use super::*;

const ROW: &str = r#"INSERT INTO tool_records VALUES('record','session','run','call','attempt','fs.read',NULL,NULL,'[]',NULL,'completed','{"data":"keep"}','1','2')"#;

#[test]
fn failed_script_leaves_neither_version_nor_ddl() {
    for token in ["CREATE TABLE", "CREATE INDEX", "CREATE TRIGGER"] {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("tool-record.sqlite3");
        let sql = TOOL_RECORD_SCHEMA.replacen(token, "INVALID", 1);
        assert!(Connection::open(&p).unwrap().execute_batch(&sql).is_err());
        let db = Connection::open(&p).unwrap();
        assert_eq!(
            db.query_row("PRAGMA user_version", [], |r| r.get::<_, u32>(0))
                .unwrap(),
            0
        );
        assert!(!db
            .prepare("SELECT 1 FROM sqlite_schema")
            .unwrap()
            .exists([])
            .unwrap());
        drop(db);
        LocalToolRecordStore::open(&p).unwrap();
    }
}

#[test]
fn interrupted_legacy_creation_and_missing_derived_objects_recover() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("tool-record.sqlite3");
    Connection::open(&p)
        .unwrap()
        .execute_batch("PRAGMA auto_vacuum=INCREMENTAL; PRAGMA user_version=1;")
        .unwrap();
    LocalToolRecordStore::open(&p).unwrap();
    let db = Connection::open(&p).unwrap();
    db.execute_batch(ROW).unwrap();
    db.execute_batch("DROP TRIGGER tool_records_are_not_updated; DROP INDEX tool_records_run_idx; DROP INDEX tool_records_call_idx;").unwrap();
    drop(db);
    for _ in 0..2 {
        LocalToolRecordStore::open(&p).unwrap();
        let db = Connection::open(&p).unwrap();
        for idx in ["tool_records_run_idx", "tool_records_call_idx"] {
            assert_eq!(
                db.query_row(
                    &format!("SELECT record_json FROM tool_records INDEXED BY {idx}"),
                    [],
                    |r| r.get::<_, String>(0)
                )
                .unwrap(),
                r#"{"data":"keep"}"#
            );
        }
        assert!(db
            .execute("UPDATE tool_records SET operation='change'", [])
            .unwrap_err()
            .to_string()
            .contains("immutable"));
    }
}

#[test]
fn tool_record_repair_preserves_the_existing_vacuum_mode() {
    for mode in [0, 1, 2] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("tool-record.sqlite3");
        LocalToolRecordStore::open(&path).unwrap();
        let db = Connection::open(&path).unwrap();
        let vacuum = |db: &Connection| {
            db.query_row("PRAGMA auto_vacuum", [], |r| r.get::<_, u32>(0))
                .unwrap()
        };
        assert_eq!(vacuum(&db), 2);
        db.execute_batch(ROW).unwrap();
        db.execute_batch(&format!(
            "PRAGMA auto_vacuum={mode}; VACUUM; DROP INDEX tool_records_call_idx;"
        ))
        .unwrap();
        assert_eq!(vacuum(&db), mode);
        drop(db);
        LocalToolRecordStore::open(&path).unwrap();
        let db = Connection::open(&path).unwrap();
        assert_eq!(vacuum(&db), mode);
        assert_eq!(
            db.query_row(
                "SELECT record_json FROM tool_records INDEXED BY tool_records_call_idx",
                [],
                |r| r.get::<_, String>(0)
            )
            .unwrap(),
            r#"{"data":"keep"}"#
        );
    }
}

#[test]
fn unknown_or_conflicting_stores_are_unchanged() {
    for extra in [
        "PRAGMA user_version=1; CREATE TABLE user_data(id TEXT)",
        "CREATE TABLE sqliteX(id TEXT)",
        "PRAGMA user_version=1; CREATE TABLE tool_records(id TEXT)",
        "PRAGMA user_version=1; PRAGMA application_id=123",
        "PRAGMA user_version=3",
        "PRAGMA user_version=1; CREATE TABLE old(x); DROP TABLE old",
        "outputs",
        "journal",
        "conflict",
    ] {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("tool-record.sqlite3");
        let db = Connection::open(&p).unwrap();
        db.execute_batch("PRAGMA auto_vacuum=INCREMENTAL;").unwrap();
        match extra {
            "outputs" => {
                db.execute_batch("PRAGMA user_version=1;").unwrap();
                let out = p.with_extension("outputs");
                std::fs::create_dir(&out).unwrap();
                std::fs::write(out.join("keep"), b"output").unwrap();
            }
            "journal" => {
                db.execute_batch("PRAGMA user_version=1;").unwrap();
                let session = Connection::open(dir.path().join("session.sqlite3")).unwrap();
                session
                    .execute_batch(include_str!(
                        "../../../../contracts/agent-runtime/session.sql"
                    ))
                    .unwrap();
                session.execute_batch("INSERT INTO sessions VALUES ('s','keep',NULL,'1');
                    INSERT INTO session_events(session_id,sequence,event_id,event_type,run_id,call_id,payload_json,occurred_at)
                    VALUES('s',1,'event','tool.completed','run','call','{}','1')").unwrap();
            }
            "conflict" => {
                db.execute_batch(TOOL_RECORD_SCHEMA).unwrap();
                db.execute_batch(ROW).unwrap();
                db.execute_batch(
                    "DROP INDEX tool_records_call_idx; DROP INDEX tool_records_run_idx;
                    CREATE INDEX tool_records_run_idx ON tool_records(operation)",
                )
                .unwrap();
            }
            _ => db.execute_batch(extra).unwrap(),
        }
        drop(db);
        let before = std::fs::read(&p).unwrap();
        assert!(LocalToolRecordStore::open(&p).is_err(), "{extra}");
        assert_eq!(std::fs::read(&p).unwrap(), before, "{extra}");
    }
}

#[test]
fn simultaneous_openers_complete_the_same_store_once() {
    for initial in ["new", "interrupted", "populated"] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("tool-record.sqlite3");
        let db = Connection::open(&path).unwrap();
        if initial == "interrupted" {
            db.execute_batch("PRAGMA auto_vacuum=INCREMENTAL; PRAGMA user_version=1;")
                .unwrap();
        } else if initial == "populated" {
            db.execute_batch(TOOL_RECORD_SCHEMA).unwrap();
            db.execute_batch(ROW).unwrap();
            db.execute_batch("DROP INDEX tool_records_run_idx;")
                .unwrap();
        }
        drop(db);
        let ready = std::sync::Barrier::new(8);
        std::thread::scope(|scope| {
            for _ in 0..8 {
                scope.spawn(|| {
                    let mut db = Connection::open(&path).unwrap();
                    ready.wait();
                    tool_schema::initialize(&mut db, &path).unwrap();
                    let count: u32 = db
                        .query_row(
                            "SELECT count(*) FROM tool_records INDEXED BY tool_records_run_idx",
                            [],
                            |row| row.get(0),
                        )
                        .unwrap();
                    assert_eq!(count, u32::from(initial == "populated"));
                });
            }
        });
    }
}
