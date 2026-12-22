//! Only the owner of the ToolRecord store installs or completes its schema.
use super::*;
use rusqlite::{OpenFlags, OptionalExtension, TransactionBehavior};

type Result<T> = std::result::Result<T, LocalAgentKernelError>;

fn verification(error: rusqlite::Error) -> LocalAgentKernelError {
    LocalAgentKernelError::new("tool_record_store_verify_failed", error.to_string())
}

fn incomplete(message: impl Into<String>) -> LocalAgentKernelError {
    LocalAgentKernelError::new("tool_record_store_schema_incomplete", message)
}

enum State {
    New,
    MissingTable,
    MissingDerived,
    Ready,
}

fn inspect(db: &Connection, reference: &[(String, String)]) -> Result<State> {
    let version: u32 = db
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .map_err(|error| {
            LocalAgentKernelError::new("tool_record_store_version_failed", error.to_string())
        })?;
    if version == 0
        && !db
            .prepare("SELECT 1 FROM sqlite_schema")
            .and_then(|mut s| s.exists([]))
            .map_err(verification)?
    {
        return Ok(State::New);
    }
    if version != TOOL_RECORD_STORE_VERSION {
        return Err(LocalAgentKernelError::new(
            "tool_record_store_version_unsupported",
            format!(
                "Unsupported ToolRecord schema {version}. Expected {TOOL_RECORD_STORE_VERSION}."
            ),
        ));
    }
    let mut existing = db
        .prepare("SELECT sql FROM sqlite_schema WHERE name=?1 COLLATE NOCASE")
        .map_err(verification)?;
    let mut state = State::Ready;
    for (name, definition) in reference {
        let sql: Option<String> = existing
            .query_row([name], |r| r.get(0))
            .optional()
            .map_err(verification)?;
        match sql {
            None if name == "tool_records" => return Ok(State::MissingTable),
            None => state = State::MissingDerived,
            Some(actual) if actual != *definition => {
                return Err(incomplete(format!(
                    "Conflicting ToolRecord schema object {name}."
                )))
            }
            _ => {}
        }
    }
    Ok(state)
}

// The old script committed user_version on an otherwise untouched first page.
// A dropped table, other objects, retained output or journal references contradict that history.
fn interrupted_creation(db: &Connection, path: &Path) -> Result<bool> {
    if path.file_name().and_then(|s| s.to_str()) != Some("tool-record.sqlite3") {
        return Ok(false);
    }
    let pristine: bool = db
        .query_row(
            "SELECT page_count=1 AND freelist_count=0 AND schema_version=0 AND application_id=0
          AND NOT EXISTS (SELECT 1 FROM sqlite_schema)
         FROM pragma_page_count,pragma_freelist_count,pragma_schema_version,pragma_application_id",
            [],
            |r| r.get(0),
        )
        .map_err(verification)?;
    if !pristine {
        return Ok(false);
    }
    let outputs = path.with_extension("outputs");
    match std::fs::read_dir(outputs) {
        Ok(mut entries) => {
            if entries.next().is_some() {
                return Ok(false);
            }
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => {
            return Err(incomplete(format!(
                "Cannot inspect ToolRecord outputs: {e}"
            )))
        }
    }
    let journal = path.with_file_name("session.sqlite3");
    if !journal
        .try_exists()
        .map_err(|e| incomplete(e.to_string()))?
    {
        // Older builds did not enable incremental vacuum. Without a sibling journal,
        // require the stronger file signature before accepting a version-only database.
        return db
            .query_row("PRAGMA auto_vacuum", [], |row| {
                row.get::<_, u32>(0).map(|n| n == 2)
            })
            .map_err(verification);
    }
    let sessions = Connection::open_with_flags(journal, OpenFlags::SQLITE_OPEN_READ_ONLY)
        .map_err(verification)?;
    sessions
        .query_row(
            "SELECT NOT EXISTS (SELECT 1 FROM session_events
        WHERE call_id IS NOT NULL OR event_type GLOB 'tool.*')",
            [],
            |row| row.get(0),
        )
        .map_err(verification)
}

pub(super) fn initialize(db: &mut Connection, path: &Path) -> Result<()> {
    // Compare SQLite's stored definitions from the shipped DDL. Do not execute SQL read from disk.
    let reference = Connection::open_in_memory().map_err(verification)?;
    reference
        .execute_batch(TOOL_RECORD_SCHEMA)
        .map_err(verification)?;
    let definitions = reference
        .prepare("SELECT name,sql FROM sqlite_schema WHERE sql IS NOT NULL ORDER BY rowid")
        .and_then(|mut stmt| {
            stmt.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
                .collect::<rusqlite::Result<Vec<_>>>()
        })
        .map_err(verification)?;
    // Another opener may commit between reading user_version and sqlite_schema.
    // Read both from one snapshot and release it before acquiring the write lock.
    let initial = {
        let snapshot = db.transaction().map_err(verification)?;
        let state = inspect(&snapshot, &definitions)?;
        snapshot.commit().map_err(verification)?;
        state
    };
    match initial {
        State::Ready => return Ok(()),
        State::New => db
            .execute_batch("PRAGMA journal_mode=DELETE; PRAGMA auto_vacuum=INCREMENTAL;")
            .map_err(verification)?,
        _ => {}
    }
    let tx = db
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(verification)?;
    let state = inspect(&tx, &definitions)?;
    match state {
        State::Ready => return Ok(()),
        State::MissingTable if !interrupted_creation(&tx, path)? => {
            return Err(incomplete(
                "Missing tool_records table in the ToolRecord store. Cannot confirm interrupted creation.",
            ));
        }
        _ => {}
    }
    tx.execute_batch(TOOL_RECORD_SCHEMA).map_err(|error| {
        LocalAgentKernelError::new(
            "tool_record_store_schema_failed",
            format!("Could not create the ToolRecord schema: {error}"),
        )
    })?;
    if !matches!(inspect(&tx, &definitions)?, State::Ready) {
        return Err(incomplete("ToolRecord schema is still incomplete."));
    }
    if !matches!(state, State::New) {
        let check: String = tx
            .query_row("PRAGMA quick_check", [], |row| row.get(0))
            .map_err(verification)?;
        if check != "ok" {
            return Err(incomplete(format!(
                "ToolRecord integrity check failed: {check}"
            )));
        }
        if tx
            .prepare("PRAGMA foreign_key_check")
            .and_then(|mut s| s.exists([]))
            .map_err(verification)?
        {
            return Err(incomplete("ToolRecord store has broken foreign keys."));
        }
    }
    tx.commit().map_err(verification)
}
