//! Only the catalog loader may complete an interrupted first initialization.
use super::*;
use rusqlite::{OpenFlags, OptionalExtension, TransactionBehavior};

enum State {
    Empty,
    MissingTable(String),
    MissingIndex,
    Ready,
}

fn inspect(db: &Connection) -> Result<State, String> {
    let version: u32 = db
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .map_err(|e| format!("Failed to read catalog store version: {e}"))?;
    if version == 0
        && db
            .query_row("SELECT NOT EXISTS(SELECT 1 FROM sqlite_schema)", [], |r| {
                r.get::<_, bool>(0)
            })
            .map_err(|e| format!("Catalog store inspection failed: {e}"))?
    {
        return Ok(State::Empty);
    }
    if version != CATALOG_VERSION {
        return Err(format!(
            "Unsupported catalog schema {version}. Expected {CATALOG_VERSION}."
        ));
    }
    let missing = db
        .query_row(
            "WITH required(pos,kind,name) AS (VALUES
            (1,'table','workspaces'),(2,'table','projects'),
            (3,'table','project_workspace_bindings'),(4,'table','session_catalog'),
            (5,'index','session_catalog_project_idx'))
         SELECT kind,name FROM required AS r
         WHERE NOT EXISTS (SELECT 1 FROM sqlite_schema AS s WHERE s.type=r.kind AND s.name=r.name)
         ORDER BY pos LIMIT 1",
            [],
            |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
        )
        .optional()
        .map_err(|e| format!("Catalog store validation failed: {e}"))?;
    Ok(match missing {
        Some((kind, name)) if kind == "table" => State::MissingTable(name),
        Some(_) => State::MissingIndex,
        None => State::Ready,
    })
}

pub(super) fn verify(db: &Connection) -> Result<(), String> {
    match inspect(db)? {
        State::Ready => Ok(()),
        State::MissingTable(name) => Err(format!("Missing catalog store table {name}.")),
        State::MissingIndex => {
            Err("Missing catalog store index session_catalog_project_idx.".into())
        }
        State::Empty => Err("Catalog store is not initialized.".into()),
    }
}

pub(super) fn initialize(db: &mut Connection, path: &FsPath) -> Result<(), String> {
    // A concurrent initializer can commit between the version and schema queries.
    // Release the read snapshot before changing journal mode or taking the writer lock.
    let initial = {
        let snapshot = db.transaction().map_err(|e| e.to_string())?;
        let state = inspect(&snapshot)?;
        snapshot.commit().map_err(|e| e.to_string())?;
        state
    };
    match initial {
        State::Ready => return Ok(()),
        State::Empty => db
            .execute_batch("PRAGMA journal_mode=DELETE;")
            .map_err(|e| e.to_string())?,
        _ => {}
    }

    // Recheck the evidence under the writer lock. Another Host may have finished first.
    let tx = db
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|e| e.to_string())?;
    let state = inspect(&tx)?;
    match &state {
        State::Ready => return Ok(()),
        State::Empty => {}
        State::MissingTable(name) => {
            if !interrupted_initialization(&tx, path).map_err(|e| {
                format!("Missing catalog store table {name}. Recovery check failed: {e}")
            })? {
                return Err(format!("Missing catalog store table {name}. Cannot confirm an interrupted initialization."));
            }
        }
        State::MissingIndex => {
            if !core_tables_match(&tx).map_err(|e| e.to_string())? {
                return Err("Missing catalog index and incompatible core tables.".into());
            }
        }
    }
    tx.execute_batch(CATALOG_SCHEMA)
        .map_err(|e| format!("Failed to create catalog store: {e}"))?;
    verify(&tx)?;
    if !matches!(state, State::Empty) {
        let check: String = tx
            .query_row("PRAGMA quick_check", [], |r| r.get(0))
            .map_err(|e| e.to_string())?;
        if check != "ok" {
            return Err(format!("Catalog store integrity check failed: {check}"));
        }
        if tx
            .prepare("PRAGMA foreign_key_check")
            .and_then(|mut stmt| stmt.exists([]))
            .map_err(|e| e.to_string())?
        {
            return Err("Catalog store contains broken foreign keys.".into());
        }
    }
    tx.commit()
        .map_err(|e| format!("Failed to commit catalog store: {e}"))
}

#[derive(PartialEq)]
struct Definition {
    kind: String,
    name: String,
    sql: String,
}

fn definitions(db: &Connection) -> rusqlite::Result<Vec<Definition>> {
    let mut stmt =
        db.prepare("SELECT type,name,sql FROM sqlite_schema WHERE sql IS NOT NULL ORDER BY rowid")?;
    let rows = stmt.query_map([], |r| {
        Ok(Definition {
            kind: r.get(0)?,
            name: r.get(1)?,
            sql: r.get(2)?,
        })
    })?;
    rows.collect()
}

fn reference_schema() -> rusqlite::Result<Connection> {
    let reference = Connection::open_in_memory()?;
    reference.execute_batch(CATALOG_SCHEMA)?;
    Ok(reference)
}

fn core_tables_match(db: &Connection) -> rusqlite::Result<bool> {
    let actual = definitions(db)?;
    let expected = definitions(&reference_schema()?)?;
    Ok(expected
        .iter()
        .filter(|item| item.kind == "table")
        .all(|item| actual.contains(item)))
}

fn interrupted_initialization(db: &Connection, path: &FsPath) -> rusqlite::Result<bool> {
    let reference = reference_schema()?;
    let core = definitions(&reference)?;
    let actual = definitions(db)?;
    let prefix = core.iter().zip(&actual).take_while(|(a, b)| a == b).count();
    if prefix == 0 {
        return Ok(false);
    }
    // Older Hosts could attempt collaboration bootstrap after catalog loading failed.
    if actual.len() > prefix {
        crate::collaboration::install_schema(&reference)?;
        if !definitions(&reference)?[core.len()..].starts_with(&actual[prefix..]) {
            return Ok(false);
        }
    }
    // Only names matched to the bundled DDL reach this query. Never replay SQL from disk.
    for item in actual.iter().filter(|item| item.kind == "table") {
        let sql = format!("SELECT 1 FROM main.\"{}\" LIMIT 1", item.name);
        if db.prepare(&sql)?.exists([])? {
            return Ok(false);
        }
    }
    let journal = path.with_file_name("session.sqlite3");
    if journal.try_exists().unwrap_or(true) {
        let sessions = Connection::open_with_flags(journal, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        if sessions.prepare("SELECT 1 FROM sessions UNION ALL SELECT 1 FROM session_workspace_bindings
            UNION ALL SELECT 1 FROM session_events UNION ALL SELECT 1 FROM session_commands LIMIT 1")?.exists([])? {
            return Ok(false);
        }
    }
    Ok(true)
}
