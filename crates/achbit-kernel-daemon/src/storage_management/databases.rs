//! A storage scan reports page accounting inside each file, not extra disk usage.
//! Reclaim is an explicit operation on the two large journals only.
use super::*;
use sha2::{Digest, Sha256};

const MIB: u64 = 1024 * 1024;

#[derive(Clone, Copy, Deserialize, Serialize, PartialEq, Debug)]
#[serde(rename_all = "camelCase")]
pub(crate) enum Database {
    Sessions,
    Tools,
    Catalog,
    Usage,
}

impl Database {
    fn path(self, storage: &Storage) -> &FsPath {
        match self {
            Self::Sessions => &storage.journal,
            Self::Tools => &storage.tools,
            Self::Catalog => &storage.catalog,
            Self::Usage => &storage.usage,
        }
    }
}

#[derive(Serialize, Debug)]
#[serde(rename_all = "camelCase")]
struct Space {
    database: Database,
    file_bytes: u64,
    used_bytes: u64,
    free_bytes: u64,
    maintenance: Option<&'static str>,
    preview: Option<String>,
    #[serde(skip)]
    page_size: u64,
}

fn space(db: &Connection, kind: Database) -> StorageResult<Space> {
    let (size,pages,free,mode):(u32,u32,u32,u32)=db.query_row(
        "SELECT page_size,page_count,freelist_count,auto_vacuum FROM pragma_page_size,pragma_page_count,pragma_freelist_count,pragma_auto_vacuum",
        [],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?))).map_err(error)?;
    let (size, pages, free) = (u64::from(size), u64::from(pages), u64::from(free));
    let file_bytes = pages * size;
    let free_bytes = free * size;
    let maintenance = if matches!(kind, Database::Sessions | Database::Tools)
        && free_bytes >= 64 * MIB
        && 4 * free >= pages
    {
        match mode {
            0 => Some("rebuild"),
            2 => Some("incremental"),
            _ => None,
        }
    } else {
        None
    };
    let preview = maintenance.map(|action| {
        let updated = db
            .path()
            .and_then(|p| fs::metadata(p).ok())
            .and_then(|m| m.modified().ok());
        let key = format!(
            "{:?}|{kind:?}|{action}|{size}|{pages}|{free}|{updated:?}",
            db.path()
        );
        format!("{:x}", Sha256::digest(key.as_bytes()))
    });
    Ok(Space {
        database: kind,
        file_bytes,
        used_bytes: file_bytes
            .checked_sub(free_bytes)
            .ok_or("storage_page_count_invalid")?,
        free_bytes,
        maintenance,
        preview,
        page_size: size,
    })
}

fn open(path: &FsPath, write: bool) -> StorageResult<Connection> {
    let meta = fs::symlink_metadata(path).map_err(error)?;
    if !meta.is_file() || inventory::linked(&meta) {
        return Err("storage_database_changed".into());
    }
    let mode = if write {
        OpenFlags::SQLITE_OPEN_READ_WRITE
    } else {
        OpenFlags::SQLITE_OPEN_READ_ONLY
    };
    let db =
        Connection::open_with_flags(path, mode | OpenFlags::SQLITE_OPEN_NOFOLLOW).map_err(error)?;
    db.busy_timeout(Duration::ZERO).map_err(error)?;
    Ok(db)
}

pub(super) fn overview(storage: &Storage) -> Value {
    let rows = [
        Database::Sessions,
        Database::Tools,
        Database::Catalog,
        Database::Usage,
    ]
    .map(
        |kind| match open(kind.path(storage), false).and_then(|db| space(&db, kind)) {
            Ok(row) => json!(row),
            Err(reason) => json!({"database":kind,"error":reason}),
        },
    );
    json!(rows)
}

pub(super) fn reclaim(storage: &Storage, kind: Database, preview: &str) -> StorageResult<Value> {
    if !matches!(kind, Database::Sessions | Database::Tools) {
        return Err("storage_database_read_only".into());
    }
    ensure_idle(storage)?;
    let db = open(kind.path(storage), true)?;
    compact(&db, kind, preview, || ensure_idle(storage))
}

fn compact(
    db: &Connection,
    kind: Database,
    preview: &str,
    idle: impl Fn() -> StorageResult<()>,
) -> StorageResult<Value> {
    let before = space(db, kind)?;
    if before.preview.as_deref() != Some(preview) {
        return Err("storage_preview_changed".into());
    }
    idle()?;
    match before.maintenance {
        Some("rebuild") => {
            // Existing NONE stores need a one-time rewrite. No migration on open.
            db.execute_batch("PRAGMA auto_vacuum=INCREMENTAL; VACUUM;")
                .map_err(error)?;
        }
        Some("incremental") => {
            let reserve = (before.file_bytes / 10).max(16 * MIB);
            let mut remaining = before.free_bytes.saturating_sub(reserve) / before.page_size;
            // Each small statement releases the writer. Never spin on another writer.
            let start = std::time::Instant::now();
            while remaining > 0 && start.elapsed() < Duration::from_secs(2) {
                idle()?;
                let n = remaining.min(256);
                // SQLite returns one row per reclaimed page. Drain the statement before charging the batch.
                db.pragma(None, "incremental_vacuum", n as u32, |_| Ok(()))
                    .map_err(error)?;
                remaining -= n;
                std::thread::yield_now();
            }
        }
        _ => return Err("storage_preview_changed".into()),
    }
    let after = space(db, kind)?;
    Ok(json!({"releasedBytes":before.file_bytes.saturating_sub(after.file_bytes),"database":after}))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn storage_maintenance_does_not_rebuild_small_stores() {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(
            "CREATE TABLE events(n INTEGER PRIMARY KEY, body BLOB);
         INSERT INTO events VALUES (1,zeroblob(1048576)); DELETE FROM events;",
        )
        .unwrap();
        let info = space(&db, Database::Tools).unwrap();
        assert!(info.free_bytes > 0 && info.preview.is_none());
        assert!(compact(&db, Database::Tools, "", || Ok(())).is_err());
    }
    #[test]
    fn storage_maintenance_is_opt_in_for_legacy_and_incremental_databases() {
        for mode in [0, 2] {
            let root = tempfile::tempdir().unwrap();
            let path = root.path().join("session.sqlite3");
            let db = Connection::open(&path).unwrap();
            db.execute_batch(&format!("PRAGMA auto_vacuum={mode}; CREATE TABLE events(id INTEGER PRIMARY KEY, body BLOB);
                INSERT INTO events VALUES (1,x'1030'),(2,zeroblob(71303168)); DELETE FROM events WHERE id=2;")).unwrap();
            let before = space(&db, Database::Sessions).unwrap();
            assert_eq!(before.used_bytes + before.free_bytes, before.file_bytes);
            assert!(space(&db, Database::Usage).unwrap().preview.is_none());
            assert!(space(&db, Database::Catalog).unwrap().preview.is_none());
            let preview = before.preview.unwrap();
            assert!(compact(&db, Database::Sessions, "stale", || Ok(())).is_err());
            assert!(compact(&db, Database::Sessions, &preview, || Err("active".into())).is_err());
            let other = open(&path, true).unwrap();
            db.execute_batch("BEGIN IMMEDIATE").unwrap();
            assert!(compact(&other, Database::Sessions, &preview, || Ok(())).is_err());
            db.execute_batch("ROLLBACK").unwrap();
            drop(other);
            assert_eq!(path.metadata().unwrap().len(), before.file_bytes);
            let result = compact(&db, Database::Sessions, &preview, || Ok(())).unwrap();
            assert!(result["releasedBytes"].as_u64().unwrap() > 0);
            if mode == 2 {
                let after = space(&db, Database::Sessions).unwrap();
                assert!(before.free_bytes - after.free_bytes >= 256 * before.page_size);
                assert!(after.free_bytes >= 16 * MIB);
            }
            drop(db);
            let db = open(&path, false).unwrap();
            assert_eq!(
                db.query_row("PRAGMA auto_vacuum", [], |r| r.get::<_, u32>(0))
                    .unwrap(),
                2
            );
            assert_eq!(
                db.query_row("SELECT hex(body) FROM events WHERE id=1", [], |r| r
                    .get::<_, String>(0))
                    .unwrap(),
                "1030"
            );
            assert_eq!(
                db.query_row("PRAGMA quick_check", [], |r| r.get::<_, String>(0))
                    .unwrap(),
                "ok"
            );
        }
    }
}
