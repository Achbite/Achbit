//! Local, disposable user-input index. Discovery is explicit via session.read.
//! The caller is bound at preparation; tool arguments cannot choose its identity.
mod index;
mod policy;
mod read;
mod search;
#[cfg(test)]
mod tests;

use crate::session_service::SessionServiceError;
use crate::{ApiResponse, HostState};
use axum::{extract::State, Json};
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

pub(crate) use index::{create_empty, ready};
pub(crate) use policy::{can_share, user_request_sql};
pub(crate) use read::PUBLIC_MESSAGE_SQL;
type Result<T> = std::result::Result<T, SessionServiceError>;

impl From<rusqlite::Error> for SessionServiceError {
    fn from(e: rusqlite::Error) -> Self {
        Self::new("history_store_failed", e.to_string())
    }
}

fn invalid(message: &str) -> SessionServiceError {
    SessionServiceError::new("history_query_invalid", message)
}
fn preparing() -> SessionServiceError {
    SessionServiceError::new(
        "history_index_preparing",
        "The local history index is being prepared. Try again shortly.",
    )
}
fn denied() -> SessionServiceError {
    SessionServiceError::new(
        "history_access_denied",
        "This history is outside the current scope or unavailable.",
    )
}
fn id<'a>(query: &'a Value, key: &str) -> Result<&'a str> {
    query[key]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| invalid(&format!("{key} is required.")))
}

#[derive(Clone)]
pub(crate) struct History {
    catalog: PathBuf,
    session: PathBuf,
    attachments: PathBuf,
}

impl History {
    pub(crate) fn new(paths: &crate::state::HostPaths) -> Self {
        Self {
            catalog: paths.catalog_store_path.clone(),
            session: paths.session_store_path.clone(),
            attachments: paths.attachment_store_root.clone(),
        }
    }

    fn db(&self) -> Result<Connection> {
        let db = Connection::open_with_flags(
            &self.session,
            rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE,
        )?;
        db.busy_timeout(std::time::Duration::from_secs(5))?;
        db.execute_batch("PRAGMA foreign_keys=ON")?;
        let path = self
            .catalog
            .to_str()
            .ok_or_else(|| invalid("Invalid catalog path."))?;
        db.execute("ATTACH DATABASE ?1 AS directory", [path])?;
        Ok(db)
    }

    fn desktop(&self, query: Value) -> Result<Value> {
        let db = self.db()?;
        match id(&query, "action")? {
            "search" => self.search(&db, None, &query),
            "settings" => policy::settings(&db),
            "configure" => {
                policy::configure(&db, &query)?;
                policy::settings(&db)
            }
            "rebuild" => {
                if !ready(&db)? {
                    return Err(preparing());
                }
                index::rebuild(&db)?;
                policy::settings(&db)
            }
            // Desktop and CLI can also read a bounded run or a selected message by ID.
            "around" | "run" | "failures" => {
                let target = id(&query, "sessionId")?;
                policy::visible(&db, target)?;
                let result = self.slice(&db, target, &query, id(&query, "action")?)?;
                policy::visible(&db, target)?;
                Ok(result)
            }
            _ => Err(invalid("Unknown history action.")),
        }
    }

    pub(crate) fn tool(
        &self,
        caller: &str,
        managed: bool,
        query: Value,
        original: impl FnOnce(Value) -> Result<Value>,
    ) -> Result<Value> {
        let view = query["view"].as_str().unwrap_or("summary");
        let db = self.db()?;
        if view == "search" {
            if managed || query.get("sessionId").is_some() || query.get("throughSequence").is_some()
            {
                return Err(denied());
            }
            return self.search(&db, Some(caller), &query);
        }
        let target = id(&query, "sessionId")?.to_owned();
        let authorize = || policy::authorize(&db, caller, &target, managed, view);
        authorize()?;
        let result = if matches!(view, "around" | "run" | "failures") {
            self.slice(&db, &target, &query, view)?
        } else {
            original(query.clone())?
        };
        // Re-check after a potentially long Session query. Never hold a SQLite
        // transaction across Session RPC, including approval and handoff reads.
        authorize()?;
        Ok(result)
    }
}

pub(crate) async fn api(
    State(host): State<HostState>,
    Json(query): Json<Value>,
) -> Json<ApiResponse> {
    let history = {
        let gui = host.gui.lock().expect("gui state lock");
        if let Some(error) = &gui.conversation_catalog_error {
            return ApiResponse::error("conversation_catalog_unavailable", error);
        }
        History::new(&gui.paths)
    };
    match tokio::task::spawn_blocking(move || history.desktop(query)).await {
        Ok(Ok(result)) => ApiResponse::ok(result),
        Ok(Err(error)) => ApiResponse::error(error.code, error.message),
        Err(error) => ApiResponse::error("history_job_failed", error.to_string()),
    }
}

/// Only one worker per Host. Replaying a cold catalog never blocks the GUI's
/// initial read or waits on a model. The SQLite cursor survives interruption.
pub(crate) fn start(host: &HostState) -> tokio::task::JoinHandle<()> {
    let history = History::new(&host.gui.lock().expect("gui state lock").paths);
    let host = std::sync::Arc::downgrade(&host.gui);
    tokio::spawn(async move {
        let mut initialized = false;
        let mut after = String::new();
        while host.strong_count() > 0 {
            let source = history.clone();
            let batch = tokio::task::spawn_blocking(move || {
                let result = source.db().and_then(|db| {
                    if !initialized {
                        index::initialize(&db)?;
                    }
                    source.next_batch(&db, &mut after)
                });
                (after, result)
            })
            .await;
            let result;
            (after, result) = match batch {
                Ok(batch) => batch,
                Err(error) => {
                    eprintln!("History worker failed: {error}");
                    return;
                }
            };
            let delay = match result {
                Ok(more) => {
                    initialized = true;
                    if more {
                        25
                    } else {
                        1500
                    }
                }
                Err(error) => {
                    eprintln!(
                        "History maintenance deferred: {}: {}",
                        error.code, error.message
                    );
                    5000
                }
            };
            tokio::time::sleep(std::time::Duration::from_millis(delay)).await;
        }
    })
}
