//! Device-local management. No storage maintenance runs on the send path.
//! Control-plane reads and mutations are scoped to the attached Host.
mod archives;
mod cache;
pub(crate) use cache::register_caches;
mod databases;
mod inventory;
mod listing;
#[cfg(target_os = "macos")]
mod macos_receipts;
#[cfg(target_os = "macos")]
pub(crate) use macos_receipts::upgrade_private_roots;
mod ownership;
mod statistics;
pub(crate) use ownership::{pending_workdir, prepare_root, verify_private_root, ReviewedRoots};

use crate::conversation_catalog::catalog_connection;
use crate::prelude::*;
use crate::{ApiResponse, AppState, ReadyState};
use rusqlite::{params, Connection, OpenFlags, OptionalExtension};
use std::collections::HashSet;

pub(crate) const SCHEMA: &str =
    include_str!("../../../contracts/agent-runtime/storage-management.sql");
type StorageResult<T> = Result<T, String>;

fn error(e: impl std::fmt::Display) -> String {
    e.to_string()
}
fn readonly(path: &FsPath) -> StorageResult<Connection> {
    let conn =
        Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY).map_err(error)?;
    conn.busy_timeout(Duration::from_secs(3)).map_err(error)?;
    Ok(conn)
}

pub(crate) fn archived_ids(path: &FsPath) -> StorageResult<HashSet<String>> {
    let db = readonly(path)?;
    let mut q = db
        .prepare("SELECT session_id FROM session_archives")
        .map_err(error)?;
    let rows = q.query_map([], |row| row.get(0)).map_err(error)?;
    rows.collect::<Result<_, _>>().map_err(error)
}

struct Storage {
    catalog: PathBuf,
    journal: PathBuf,
    usage: PathBuf,
    tools: PathBuf,
    dirs: achbit_host_connection::UserDirectories,
    state: AppState,
}

impl Storage {
    fn open(state: AppState) -> StorageResult<Self> {
        let gui = state.gui.lock().map_err(error)?;
        if let Some(error) = &gui.conversation_catalog_error {
            return Err(error.clone());
        }
        let paths = &gui.paths;
        Ok(Self {
            catalog: paths.catalog_store_path.clone(),
            journal: paths.session_store_path.clone(),
            usage: paths.usage_store_path.clone(),
            tools: paths.tool_record_store_path.clone(),
            dirs: paths.directories.clone(),
            state: state.clone(),
        })
    }
}

async fn background(
    state: AppState,
    operation: impl FnOnce(Storage) -> StorageResult<Value> + Send + 'static,
) -> Json<ApiResponse> {
    match tokio::task::spawn_blocking(move || operation(Storage::open(state)?)).await {
        Ok(Ok(result)) => ApiResponse::ok(result),
        Ok(Err(message)) => ApiResponse::error("storage_management_failed", message),
        Err(e) => ApiResponse::error("storage_management_failed", e.to_string()),
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Overview {
    #[serde(default)]
    light: bool,
}

pub(crate) async fn overview(
    ReadyState(state): ReadyState,
    Query(input): Query<Overview>,
) -> Json<ApiResponse> {
    background(state, move |storage| {
        if input.light {
            return statistics::light_overview(
                &readonly(&storage.catalog)?,
                &readonly(&storage.journal)?,
            );
        }
        let _scan = ActiveScan::claim(&storage.catalog)?;
        let mut db = catalog_connection(&storage.catalog)?;
        let inventory = inventory::scan(&storage, &db)?;
        let mut result = statistics::refresh(&storage, &mut db, &inventory)?;
        result["storage"] = serde_json::to_value(inventory).map_err(error)?;
        result["storage"]["databases"] = databases::overview(&storage);
        result["scannedAt"] = json!(crate::now_text());
        Ok(result)
    })
    .await
}

// Only one filesystem walk or cache rotation can run per configured Host.
struct ActiveScan(PathBuf);
impl ActiveScan {
    fn running() -> &'static Mutex<HashSet<PathBuf>> {
        static ACTIVE: std::sync::OnceLock<Mutex<HashSet<PathBuf>>> = std::sync::OnceLock::new();
        ACTIVE.get_or_init(Default::default)
    }
    fn claim(catalog: &FsPath) -> StorageResult<Self> {
        if !Self::running()
            .lock()
            .map_err(error)?
            .insert(catalog.to_owned())
        {
            return Err("storage_scan_in_progress".into());
        }
        Ok(Self(catalog.to_owned()))
    }
}
impl Drop for ActiveScan {
    fn drop(&mut self) {
        if let Ok(mut running) = Self::running().lock() {
            running.remove(&self.0);
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct ArchiveChange {
    session_id: String,
    archived: bool,
}

fn session_eligible(db: &Connection, id: &str) -> StorageResult<bool> {
    db.query_row(
        "SELECT EXISTS(SELECT 1 FROM session_catalog c WHERE c.session_id=?1
        AND NOT EXISTS(SELECT 1 FROM session_family_cleanup f WHERE f.session_id=c.session_id))",
        [id],
        |r| r.get(0),
    )
    .map_err(error)
}

fn set_archived(db: &Connection, id: &str, archived: bool) -> StorageResult<()> {
    if !session_eligible(db, id)? {
        return Err("storage_session_unavailable".into());
    }
    if archived {
        db.execute(
            "INSERT OR IGNORE INTO session_archives VALUES(?,?)",
            params![id, crate::now_text()],
        )
        .map_err(error)?;
    } else {
        db.execute("DELETE FROM session_archives WHERE session_id=?", [id])
            .map_err(error)?;
    }
    Ok(())
}

pub(crate) async fn archive(
    ReadyState(state): ReadyState,
    Json(change): Json<ArchiveChange>,
) -> Json<ApiResponse> {
    background(state, move |storage| {
        let id = change.session_id.as_str();
        if crate::conversation_api::sidebar_member_sessions(&storage.catalog)?.contains(id)
            || storage
                .state
                .catalog_reader
                .visible_sessions(&[id])
                .map_err(|e| e.message)?
                .is_empty()
        {
            return Err("storage_session_unavailable".into());
        }
        if change.archived {
            let db = readonly(&storage.catalog)?;
            let journal = readonly(&storage.journal)?;
            statistics::light(&db, &journal)?;
            if listing::family_active(&db, &journal, id)? {
                return Err("storage_session_active".into());
            }
        }
        let mut db = catalog_connection(&storage.catalog)?;
        let tx = db
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .map_err(error)?;
        set_archived(&tx, id, change.archived)?;
        tx.commit().map_err(error)?;
        storage
            .state
            .gui
            .lock()
            .map_err(error)?
            .conversation_catalog
            .changes
            .send_replace(());
        Ok(json!({"sessionId":id,"archived":change.archived}))
    })
    .await
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct List {
    filter: Filter,
    session_id: Option<String>,
    #[serde(default)]
    after: Option<(i64, String)>,
    #[serde(default)]
    query: String,
    #[serde(default)]
    sort: Sort,
    inactive_days: Option<u32>,
    #[serde(default)]
    light: bool,
}
#[derive(Deserialize, PartialEq, Default)]
#[serde(rename_all = "camelCase")]
enum Filter {
    #[default]
    All,
    Archived,
    Old,
    Pending,
    Inactive,
}
#[derive(Deserialize, Clone, Copy, Default)]
#[serde(rename_all = "camelCase")]
enum Sort {
    #[default]
    Recent,
    Oldest,
    Largest,
    Smallest,
}

pub(crate) async fn sessions(
    ReadyState(state): ReadyState,
    Json(input): Json<List>,
) -> Json<ApiResponse> {
    background(state, move |storage| {
        if input.query.len() > 512 {
            return Err("storage_query_too_long".into());
        }
        statistics::page(
            &readonly(&storage.catalog)?,
            &readonly(&storage.journal)?,
            input,
        )
    })
    .await
}

pub(crate) fn verify_inactive(
    catalog: &Connection,
    journal: &FsPath,
    root: &str,
    family: &HashSet<String>,
    preview: &str,
) -> StorageResult<ReviewedRoots> {
    listing::verify(catalog, &readonly(journal)?, root, family, preview)
}

pub(crate) fn valid_inactive_preview(value: &str) -> bool {
    listing::preview_days(value).is_ok()
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct CacheChange {
    preview: String,
}

pub(crate) async fn clear_cache(
    ReadyState(state): ReadyState,
    Json(input): Json<CacheChange>,
) -> Json<ApiResponse> {
    background(state, move |storage| {
        let _scan = ActiveScan::claim(&storage.catalog)?;
        cache::clear(&storage, &input.preview)
    })
    .await
}

fn ensure_idle(storage: &Storage) -> StorageResult<()> {
    if storage
        .state
        .local_agent
        .kernel
        .has_active_work()
        .map_err(|e| e.message)?
    {
        return Err("storage_session_active".into());
    }
    let db = readonly(&storage.journal)?;
    let active:bool=db.query_row("SELECT EXISTS(SELECT 1 FROM sessions s WHERE (
        SELECT event_type FROM session_events e WHERE e.session_id=s.session_id
        AND e.event_type IN ('run.started','run.settled') ORDER BY sequence DESC LIMIT 1)='run.started')",[],|r|r.get(0)).map_err(error)?;
    if active {
        return Err("storage_session_active".into());
    }
    Ok(())
}

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "camelCase", deny_unknown_fields)]
pub(crate) enum Maintenance {
    InspectArchives,
    Compress {
        #[serde(rename = "sessionId")]
        session_id: String,
        preview: String,
    },
    Reclaim {
        database: databases::Database,
        preview: String,
    },
}

pub(crate) async fn maintain(
    ReadyState(state): ReadyState,
    Json(input): Json<Maintenance>,
) -> Json<ApiResponse> {
    background(state, move |storage| {
        let _scan = ActiveScan::claim(&storage.catalog)?;
        match input {
            Maintenance::InspectArchives => archives::inspect(&storage),
            Maintenance::Compress {
                session_id,
                preview,
            } => archives::compress(&storage, &session_id, &preview),
            Maintenance::Reclaim { database, preview } => {
                databases::reclaim(&storage, database, &preview)
            }
        }
    })
    .await
}

#[cfg(test)]
mod tests;
