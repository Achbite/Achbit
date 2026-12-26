//! Project-owned work, directed mail and the replayable Host collaboration journal.
use crate::{prelude::*, ApiResponse, HostState};
use axum::http::HeaderMap;
use rusqlite::{params, Connection, OptionalExtension, Params, Transaction, TransactionBehavior};
use std::{fmt, sync::OnceLock};
use tokio::sync::watch;

pub(crate) mod activity;
mod appointment;
mod attempt_mail;
mod bindings;
mod catalog_writer;
pub(crate) mod checkpoint_context;
mod classic;
mod direct;
pub(crate) mod direct_chat;
mod entities;
mod external_inbox;
mod retirement;
mod workflow;
pub(crate) use external_inbox::{offer_external_mail, resolve_external_mail, ExternalMailReceipt};
mod failure_reviewer_config;
mod file_approval;
mod gate;
pub(crate) mod journal_wake;
mod mail;
pub(crate) mod vendor_inputs;
pub(crate) use mail::{model_delivery, model_message};
mod member_requests;
mod model_config;
mod model_view;
mod native;
pub(crate) mod network;
#[cfg(feature = "debug-control")]
pub(crate) mod observation_bus;
mod opinion;
mod pairing;
mod reader_snapshot;
mod recovery;
mod registry_removal;
mod review;
pub(crate) use pairing::paired_command;
mod session_delete;
pub(crate) use session_delete::check_session_delete;
mod bus_correlation;
mod bus_migration;
mod bus_reader;
mod bus_recovery;
mod consult;
mod routing;
pub(crate) mod scope_domain;
mod scoped_view;
mod source;
mod supervision;
mod task_materials;
mod team;
mod team_bus;
mod team_delete;
mod templates;
mod terminal;
pub(crate) mod tool_parts;
pub(crate) use native::create_session;
pub(crate) use team_delete::purge as purge_owned_team;
pub(crate) mod vendor_routes;
mod work;
pub(crate) use mail::external_message;
pub(crate) use source::next_duty_delay;
#[cfg(test)]
pub(crate) use work::finish_external;
pub(crate) use work::{
    claimed_external, external_cancelled, finish_external_with_release, record_external_commands,
    recover_external, ExternalJob,
};

type R<T> = Result<T, Failure>;
#[derive(Debug)]
struct Failure(String);
impl fmt::Display for Failure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}
impl From<rusqlite::Error> for Failure {
    fn from(e: rusqlite::Error) -> Self {
        Self(e.to_string())
    }
}
impl From<serde_json::Error> for Failure {
    fn from(e: serde_json::Error) -> Self {
        Self(e.to_string())
    }
}
fn fail<T>(s: &str) -> R<T> {
    Err(Failure(s.to_owned()))
}
fn required_text<'a>(v: &'a Value, k: &str) -> R<&'a str> {
    v.get(k)
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| Failure(format!("Missing or invalid {k}")))
}
fn req<'a>(v: &'a Value, k: &str) -> R<&'a str> {
    let text = required_text(v, k)?;
    if text.len() > 65536 {
        return Err(Failure(format!("Missing or invalid {k}")));
    }
    Ok(text)
}
fn id<'a>(v: &'a Value, k: &str) -> R<&'a str> {
    let s = identity_field(v, k)?;
    let session_reference = matches!(
        k,
        "sessionId"
            | "ownerSessionId"
            | "scopeSessionId"
            | "proposedSessionId"
            | "recoverySessionId"
            | "runId"
            | "commandId"
            | "requestId"
            | "messageId"
    );
    let member_reference = matches!(
        k,
        "memberId"
            | "member"
            | "targetId"
            | "reviewerId"
            | "requestedBy"
            | "senderId"
            | "sender"
            | "from"
            | "owner"
    );
    if !session_reference && !member_reference && s.len() > 180 {
        return fail("Invalid identifier");
    }
    Ok(s)
}
fn identity_field<'a>(v: &'a Value, k: &str) -> R<&'a str> {
    let s = required_text(v, k)?;
    if !achbit_kernel_abi::valid_session_identity(s) || s.contains(['/', '\\']) {
        return fail("Invalid identifier");
    }
    Ok(s)
}
// A member can be derived from the complete identity of its owning Session.
fn member_id(member: &Value) -> R<&str> {
    identity_field(member, "id")
}
fn opt<'a>(v: &'a Value, k: &str) -> Option<&'a str> {
    v.get(k).and_then(Value::as_str).filter(|s| !s.is_empty())
}
fn strings(v: &Value, k: &str) -> R<Vec<String>> {
    let Some(a) = v.get(k) else {
        return Ok(Vec::new());
    };
    let list = a
        .as_array()
        .ok_or_else(|| Failure(format!("Invalid {k}")))?;
    if list.len() > 512 {
        return fail("Too many entries");
    }
    let mut r = Vec::new();
    let references = matches!(
        k,
        "contacts" | "dependsOn" | "recipientIds" | "supervisionChain" | "to"
    );
    for value in list {
        let s = value
            .as_str()
            .filter(|s| !s.is_empty() && (references || s.len() <= 180))
            .ok_or_else(|| Failure(format!("Invalid {k}")))?;
        if !r.iter().any(|v| v == s) {
            r.push(s.to_string());
        }
    }
    Ok(r)
}
fn bool_field(v: &Value, k: &str, default: bool) -> R<bool> {
    match v.get(k) {
        None => Ok(default),
        Some(x) => x.as_bool().ok_or_else(|| Failure(format!("Invalid {k}"))),
    }
}
fn read_json(db: &Connection, sql: &str, args: impl Params) -> R<Option<Value>> {
    let raw: Option<String> = db.query_row(sql, args, |r| r.get(0)).optional()?;
    Ok(raw.map(|x| serde_json::from_str(&x)).transpose()?)
}
fn json_rows(db: &Connection, sql: &str, args: impl Params) -> R<Vec<Value>> {
    let mut stmt = db.prepare(sql)?;
    let rows = stmt.query_map(args, |r| r.get::<_, String>(0))?;
    rows.map(|r| Ok(serde_json::from_str(&r?)?)).collect()
}
fn random_id(db: &Connection) -> R<String> {
    Ok(db.query_row("SELECT lower(hex(randomblob(16)))", [], |r| r.get(0))?)
}
fn seq(db: &Connection, p: &str) -> R<i64> {
    Ok(db.query_row(
        "SELECT coalesce(max(seq),0) FROM collab_events WHERE project=?1",
        [p],
        |r| r.get(0),
    )?)
}
fn append(
    db: &Connection,
    p: &str,
    kind: &str,
    member: Option<&str>,
    task: Option<&str>,
    attempt: Option<&str>,
    payload: &Value,
) -> R<i64> {
    let next = seq(db, p)? + 1;
    let stored = bus_reader::audit_payload(kind, payload);
    db.execute(
        "INSERT INTO collab_events VALUES(?,?,?,?,?,?,?,strftime('%Y-%m-%dT%H:%M:%fZ','now'))",
        params![p, next, kind, member, task, attempt, stored.to_string()],
    )?;
    bus_reader::store_message(db, p, next, kind, payload)?;
    team_bus::record(db, p, next, kind, member, task, attempt, payload)?;
    Ok(next)
}
fn project_exists(db: &Connection, p: &str) -> R<()> {
    if !db.query_row(
        "SELECT EXISTS(SELECT 1 FROM projects WHERE project_id=?)",
        [p],
        |r| r.get::<_, bool>(0),
    )? {
        return fail("Unknown project");
    }
    Ok(())
}
fn member(db: &Connection, p: &str, m: &str) -> R<Value> {
    let value = read_json(
        db,
        "SELECT data FROM collab_members WHERE project=? AND id=?",
        params![p, m],
    )?
    .ok_or_else(|| Failure("Unknown project member".into()))?;
    team::with_root(db, p, value)
}
pub(crate) fn verify_member_account(
    catalog: &std::path::Path,
    registration_value: &Value,
    v: &Value,
) -> Result<(), String> {
    verify_member_account_in_catalog(catalog, registration_value, v).map_err(|e| e.to_string())
}

fn verify_member_account_in_catalog(
    catalog: &std::path::Path,
    registration_value: &Value,
    v: &Value,
) -> R<()> {
    let db = Connection::open_with_flags(catalog, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    let tx = db.unchecked_transaction()?;
    let scope = id(v, "scopeSessionId")?;
    let project = id(v, "projectId")?;
    let member_id = id(v, "memberId")?;
    if scope_domain::placement(&tx, scope)?
        .as_deref()
        .unwrap_or(scope)
        != project
    {
        return fail("external_account_outside_conversation");
    }
    let domain = scope_domain::runtime_domain(&tx, scope, None)?
        .ok_or_else(|| Failure("external_account_outside_conversation".into()))?;
    if team::owner_session(&tx, &domain, member_id)?.as_deref() != Some(scope) {
        return fail("external_account_outside_conversation");
    }
    let m = member(&tx, &domain, member_id)?;
    let reg = registration(&tx, id(v, "id")?)?;
    if m["registrationId"] != reg["id"]
        || m["enabled"] != true
        || m["lifecycle"].as_str().is_some_and(|x| x != "active")
        || reg["enabled"] != true
        || reg != *registration_value
        || id(v, "instanceId")? != reg["instanceId"].as_str().unwrap_or("legacy")
    {
        return fail("external_account_registration_mismatch");
    }
    if tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM session_family_cleanup WHERE session_id=?)",
        [scope],
        |r| r.get::<_, bool>(0),
    )? {
        return fail("external_account_scope_deleting");
    }
    Ok(())
}

fn registration(db: &Connection, key: &str) -> R<Value> {
    let entry = read_json(db, "SELECT data FROM collab_registry WHERE id=?", [key])?
        .ok_or_else(|| Failure("Unknown registration".into()))?;
    if entry["pendingRemoval"] == true {
        return fail("Registration cleanup is pending");
    }
    Ok(entry)
}
fn enabled_member(db: &Connection, p: &str, m: &str) -> R<Value> {
    let ent = member(db, p, m)?;
    if ent["enabled"] != true || registration(db, id(&ent, "registrationId")?)?["enabled"] != true {
        return fail("Member or registration disabled");
    }
    if let Some(s) = opt(&ent, "sessionId") {
        verify_session(db, p, s)?;
    }
    Ok(ent)
}
fn verify_session(db: &Connection, p: &str, s: &str) -> R<()> {
    if !db.query_row(
        "SELECT EXISTS(SELECT 1 FROM collab_session_identity WHERE project_id=?1 AND session_id=?2
            AND NOT EXISTS (SELECT 1 FROM direct_chat_sessions WHERE session_id=?2))",
        params![p, s],
        |r| r.get::<_, bool>(0),
    )? {
        return fail("Session does not belong to this project");
    }
    Ok(())
}
fn actor(db: &Connection, p: &str, s: &str) -> R<Value> {
    verify_session(db, p, s)?;
    let x: String = db
        .query_row(
            "SELECT id FROM collab_members WHERE project=? AND session=?",
            params![p, s],
            |r| r.get(0),
        )
        .optional()?
        .ok_or_else(|| Failure("Session has no project mandate".into()))?;
    enabled_member(db, p, &x)
}
fn attach_journal(conn: &Connection, s: &FsPath) -> R<()> {
    // Session Service owns this database. Do not create an empty journal during startup.
    if s.is_file() {
        let mut uri = reqwest::Url::from_file_path(s)
            .map_err(|_| Failure("Invalid Session journal path".into()))?;
        uri.set_query(Some("mode=ro"));
        conn.execute("ATTACH DATABASE ?1 AS journal", [uri.as_str()])?;
        crate::local_agent_store::context_storage::register(conn)?;
    }
    Ok(())
}
pub(crate) fn install_schema(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute_batch(direct_chat::SCHEMA)?;
    conn.execute_batch(vendor_routes::SCHEMA)?;
    conn.execute_batch(scope_domain::SCHEMA)?;
    conn.execute_batch(include_str!(
        "../../../contracts/agent-runtime/collaboration.sql"
    ))
}

fn connection(c: &FsPath, s: &FsPath) -> R<Connection> {
    let conn = crate::conversation_catalog::catalog_connection(c).map_err(Failure)?;
    install_schema(&conn)?;
    attach_journal(&conn, s)?;
    entities::seed(&conn)?;
    bus_migration::upgrade(&conn)?;
    bus_recovery::upgrade(&conn)?;
    bus_correlation::upgrade(&conn)?;
    bus_correlation::upgrade_file_receipts(&conn)?;
    scope_domain::backfill(&conn)?;
    Ok(conn)
}
fn transaction<T>(c: &FsPath, s: &FsPath, f: impl FnOnce(&Transaction<'_>) -> R<T>) -> R<T> {
    // Coordinate only this Host's competing writers, before bootstrap can reserve SQLite.
    // Read-only snapshots and other catalogs do not acquire this guard.
    let lane = catalog_writer::lane(c)?;
    let turn = lane.lock();
    let mut conn = connection(c, s)?;
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let before = conn_changes(&tx);
    let value = f(&tx)?;
    let changed = conn_changes(&tx) > before;
    if changed {
        session_delete::check_fenced_work(&tx, s)?;
    }
    let subscriptions = if changed || journal_wake::needs_refresh(s) {
        Some(journal_wake::Update::capture(&tx)?)
    } else {
        None
    };
    tx.commit()?;
    drop(turn);
    let added = subscriptions.is_some_and(|update| update.publish(c, s));
    if changed || added {
        notify_changes();
    }
    Ok(value)
}
fn conn_changes(db: &Connection) -> u64 {
    db.total_changes()
}
static CHANGES: OnceLock<watch::Sender<u64>> = OnceLock::new();
fn changes() -> &'static watch::Sender<u64> {
    CHANGES.get_or_init(|| watch::channel(0).0)
}
pub(crate) fn subscribe_changes() -> watch::Receiver<u64> {
    changes().subscribe()
}
pub(crate) fn journal_committed(path: &FsPath, events: &[Value]) {
    if journal_wake::observes(path, events) {
        notify_changes();
    }
}
pub(crate) fn notify_changes() {
    changes().send_modify(|x| *x = x.wrapping_add(1));
}
pub(crate) async fn user_command(
    State(state): State<HostState>,
    Json(v): Json<Value>,
) -> Json<ApiResponse> {
    transport(state, v, false).await
}
pub(crate) async fn session_command(
    State(state): State<HostState>,
    headers: HeaderMap,
    Json(v): Json<Value>,
) -> Json<ApiResponse> {
    if let Err(e) = crate::local_agent_api::require_session_service(&state, &headers) {
        return e;
    }
    transport(state, v, true).await
}
// Resolve an existing native or paired actor to the owning conversation before
// its attempt freezes the workspace. This read does not grant dispatch authority.
fn prepare_routed_workdir(
    gui: &mut crate::GuiState,
    sql: &str,
    bindings: impl rusqlite::Params,
) -> Result<(), String> {
    let db = Connection::open_with_flags(
        &gui.paths.catalog_store_path,
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .map_err(|e| e.to_string())?;
    let owner = db
        .query_row(sql, bindings, |r| r.get::<_, Option<String>>(0))
        .optional()
        .map_err(|e| e.to_string())?
        .flatten();
    if let Some(s) = owner {
        crate::conversation_api::prepare_dispatch_default(gui, &s, None).map_err(|e| e.message)?;
    }
    Ok(())
}
async fn transport(state: HostState, v: Value, internal: bool) -> Json<ApiResponse> {
    let (paths, settings_path, data_dir) = match state.gui.lock() {
        Ok(gui) => (
            (
                gui.paths.catalog_store_path.clone(),
                gui.paths.session_store_path.clone(),
            ),
            gui.paths.settings_path.clone(),
            gui.paths.directories.data_dir.clone(),
        ),
        Err(_) => return ApiResponse::error("collaboration_store", "Host catalog lock failed"),
    };
    let action = opt(&v, "action").unwrap_or("").to_owned();
    if action.starts_with("direct.") {
        if internal {
            return ApiResponse::error(
                "collaboration_command_rejected",
                "Direct conversations require the user endpoint",
            );
        }
        if let Err(e) = state.execution.admit_read() {
            return ApiResponse::error("host_stopping", e.message);
        }
        return direct_chat::handle(state.execution.direct_chats.clone(), paths, v).await;
    }
    if matches!(
        action.as_str(),
        "task.create" | "task.retry" | "team.activate" | "coordinator.bind"
    ) {
        let mut gui = match state.gui.lock() {
            Ok(guard) => guard,
            Err(_) => return ApiResponse::error("collaboration_store", "Host catalog lock failed"),
        };
        let prepared = if !internal {
            match (opt(&v, "scopeSessionId"), opt(&v, "projectId")) {
                (Some(s), Some(p)) => {
                    crate::conversation_api::prepare_dispatch_default(&mut gui, s, Some(p))
                        .map_err(|e| e.message)
                }
                _ => Ok(()),
            }
        } else if action == "coordinator.bind" {
            match opt(&v, "sessionId") {
                Some(s) => crate::conversation_api::prepare_dispatch_default(&mut gui, s, None)
                    .map_err(|e| e.message),
                None => Ok(()),
            }
        } else {
            prepare_routed_workdir(&mut gui,"SELECT coalesce((SELECT t.data->>'$.ownerSessionId' FROM collab_attempts a JOIN collab_tasks t ON t.project=a.project AND t.id=a.task WHERE a.session=?1 AND a.run=?2 AND a.status='running'),(SELECT session FROM collab_scope_domains WHERE session=?1))",params![opt(&v,"sessionId"),opt(&v,"runId")])
        };
        if let Err(message) = prepared {
            return ApiResponse::error("collaboration_workdir", message);
        }
    }
    let _registration_operation = if !internal
        && (matches!(action.as_str(), "registry.remove" | "registry.probe")
            || action.starts_with("registry.account."))
    {
        let key = match id(&v, "id") {
            Ok(key) => key,
            Err(e) => return ApiResponse::error("collaboration_command_rejected", e.to_string()),
        };
        match registry_removal::operation(&data_dir, key).await {
            Ok(lock) => Some(lock),
            Err(e) => return ApiResponse::error("collaboration_store", e.to_string()),
        }
    } else {
        None
    };
    let wait_ms = if matches!(
        action.as_str(),
        "project.snapshot"
            | "events.read"
            | "message.wait"
            | "native.next"
            | "evidence.nextReview"
            | "attempt.read"
    ) {
        v["waitMs"].as_u64().unwrap_or(0).min(25_000)
    } else {
        0
    };
    let deadline = tokio::time::Instant::now() + Duration::from_millis(wait_ms);
    let mut wake = subscribe_changes();
    let mut attempt_history_poll = (wait_ms > 0
        && !internal
        && action == "attempt.read"
        && v.get("beforeCommunicationSequence").is_none()
        && opt(&v, "scopeSessionId").is_some()
        && opt(&v, "afterActivityCursor").is_some())
    .then(|| crate::external_agent::history::AttemptHistoryPoll::new(deadline));
    loop {
        let ((c, s), mut cmd) = (paths.clone(), v.clone());
        if internal && action == "native.next" {
            let limit = match state.gui.lock() {
                Ok(gui) => gui.user_settings["agent.subagents.maxConcurrent"].as_i64(),
                Err(_) => {
                    return ApiResponse::error("collaboration_store", "Host catalog lock failed")
                }
            };
            let Some(limit) = limit.filter(|n| *n > 0) else {
                return ApiResponse::error(
                    "collaboration_capacity",
                    "Invalid Agent concurrency setting",
                );
            };
            cmd["maxConcurrent"] = json!(limit);
        }
        let model_options = if matches!(
            action.as_str(),
            "native.next"
                | "template.save"
                | "template.apply"
                | "member.save"
                | "member.createForSession"
                | "team.setClassic"
                | "registry.save"
                | "task.create"
        ) || internal
            && matches!(action.as_str(), "member.configureModel" | "project.context")
        {
            let gui = match state.gui.lock() {
                Ok(gui) => gui,
                Err(_) => {
                    return ApiResponse::error("collaboration_store", "Host catalog lock failed")
                }
            };
            Some(
                if matches!(action.as_str(), "member.configureModel" | "project.context") {
                    crate::local_agent_api::available_agent_models(&gui)
                } else {
                    // Never prepare provider connections or read credentials to poll the work queue.
                    gui.llm_profiles.usable().map(|settings| settings["profiles"].as_array()
                    .into_iter().flatten().filter(|p| crate::llm_profile_value_is_enabled(p))
                    .map(|p| json!({"profileId":p["id"],"name":p["name"],"model":p["model"]})).collect())
                },
            )
        } else {
            None
        };
        let settings = settings_path.clone();
        let registry_data =
            (!internal && action.starts_with("registry.")).then(|| data_dir.clone());
        let check_network = action.starts_with("evidence.") || action == "project.snapshot";
        match tokio::task::spawn_blocking(move || {
            if let Some(query) = reader_snapshot::Query::user(req(&cmd, "action")?, internal) {
                return query.snapshot(&c, &s, &cmd);
            }
            transaction(&c, &s, |db| {
                if let Some(data) = &registry_data {
                    entities::retire_external_seeds(db, data)?;
                }
                if check_network && network::global_denies(&settings)? {
                    network::deny_pending(db)?;
                }
                if let Some(options) = model_options.as_ref().filter(|_| cmd["action"] == "member.configureModel") {
                    return configure_model(db, &cmd, options.as_deref().map_err(String::as_str));
                }
                let profiles = model_options.as_ref().map_or(Ok(&[][..]), |options| options.as_deref().map_err(String::as_str));
                let mut result = dispatch_with_profiles(db, &cmd, internal, profiles)?;
                if cmd["action"] == "project.context" && result["availableExecutors"].is_array() {
                    if let Some(Ok(profiles)) = &model_options {
                        result["availableNativeProfiles"] = json!(profiles.iter().map(|m| json!({
                            "profileId":m["profileId"],"name":m["name"],"model":m["model"],"reasoningEfforts":m["reasoningEfforts"]
                        })).collect::<Vec<_>>());
                    }
                }
                if let Some(data) = &registry_data {
                    if cmd["action"] == "registry.remove" && result["status"] == "pending" {
                        registry_removal::check_directories(db, data, &cmd)?;
                    }
                }
                Ok(result)
            })
        })
        .await
        {
            Ok(Ok(mut result)) => {
                // Retirement is durable and rejects future private logins. Drain any already
                // pending login before acknowledging even a retirement that waits for a task.
                if action == "member.retire" {
                    if let (Some(scope),Some(member)) = (opt(&v,"scopeSessionId"),opt(&result,"memberId")) {
                        if let Err(message)=crate::external_agent::release_retiring_member_account(&paths.0,scope,member).await {
                            return ApiResponse::error("external_agent_account",message);
                        }
                    }
                }
                if action == "registry.remove" && result["status"] == "pending" {
                    let (Some(storage_key), Some(kind)) =
                        (result["storageKey"].as_str(), result["kind"].as_str())
                    else {
                        return ApiResponse::error(
                            "collaboration_store",
                            "Missing registration cleanup identity",
                        );
                    };
                    if let Err(message) =
                        crate::external_agent::release_registration_account(&data_dir, storage_key)
                            .await
                    {
                        return ApiResponse::error("external_agent_account", message);
                    }
                    let (c, s) = paths.clone();
                    let (data, command) = (data_dir.clone(), v.clone());
                    let (storage_key, kind) = (storage_key.to_owned(), kind.to_owned());
                    return match tokio::task::spawn_blocking(move || {
                        crate::external_agent::clear_registration_credentials(
                            &data,
                            &storage_key,
                            &kind,
                        )
                        .map_err(Failure)?;
                        registry_removal::finish(&c, &s, &data, &command)
                    })
                    .await
                    {
                        Ok(Ok(())) => ApiResponse::ok(json!({"status":"removed","references":[]})),
                        Ok(Err(e)) => ApiResponse::error("collaboration_cleanup", e.to_string()),
                        Err(e) => ApiResponse::error("collaboration_store", e.to_string()),
                    };
                }
                if action == "pairing.issue" {
                    result["address"] = json!(crate::host_process_identity().address);
                }
                if matches!(action.as_str(), "registry.list" | "registry.resolve") {
                    let expose = |entry: &mut Value| {
                        entry["directChatAvailable"] = json!(direct_chat::available(entry));
                        entry["vendorExecutionAvailable"] = json!(cfg!(target_os="macos") && matches!(entry["kind"].as_str(),Some("pi"|"dsh"|"codex")));
                        if entry["executionMode"] == "vendor" { return; }
                        if entry["kind"] != "native" {
                            if let Ok(key) = crate::external_agent::registration_storage_key(entry)
                            {
                                entry["accountHome"] = json!(
                                    crate::external_agent::account_home_path(&data_dir, &key)
                                        .to_string_lossy()
                                );
                            }
                        }
                    };
                    if let Some(registrations) = result["registrations"].as_array_mut() {
                        registrations.iter_mut().for_each(expose);
                    } else {
                        expose(&mut result);
                    }
                }
                if let Some(op) = action.strip_prefix("registry.account.") {
                    if result["executionMode"] == "vendor" {
                        return ApiResponse::error("vendor_managed_account","Use this CLI’s own account settings");
                    }
                    return match crate::external_agent::account_command(
                        &paths.0, &data_dir, &result, op, &v,
                    )
                    .await
                    {
                        Ok(account) => ApiResponse::ok(account),
                        Err(message) => ApiResponse::error("external_agent_account", message),
                    };
                }
                if action == "registry.probe" {
                    return probe_and_save(&state, &paths, result).await;
                }
                if !internal
                    && v.get("scopeSessionId").is_some()
                    && matches!(action.as_str(), "attempt.read" | "attempt.tool.read")
                {
                    if let Err(message) =
                        crate::external_agent::history::enrich(
                            &paths.0, &v, &mut result, attempt_history_poll.as_mut(),
                        ).await
                    {
                        return ApiResponse::error("external_agent_history", message);
                    }
                }
                let empty = match action.as_str() {
                    "attempt.read" if !internal => opt(&v, "afterActivityCursor")
                        .is_some_and(|c| Some(c) == opt(&result, "activityCursor")),
                    "native.next" => result["job"].is_null() && result["cancel"].is_null(),
                    "project.snapshot" => opt(&v, "afterRevision")
                        .is_some_and(|rev| opt(&result, "snapshotRevision") == Some(rev)),
                    "events.read" => result["events"].as_array().is_some_and(Vec::is_empty),
                    "evidence.nextReview" => result["request"].is_null(),
                    "message.wait" => result["deliveries"].as_array().is_some_and(Vec::is_empty),
                    _ => false,
                };
                let now = tokio::time::Instant::now();
                if wait_ms == 0 || !empty || now >= deadline {
                    return ApiResponse::ok(result);
                }
                let refresh_at = attempt_history_poll
                    .as_ref()
                    .and_then(|poll| poll.refresh_at())
                    .map_or(deadline, |refresh| refresh.min(deadline));
                match tokio::time::timeout_at(refresh_at, wake.changed()).await {
                    Ok(Ok(())) => {}
                    Err(_) if refresh_at < deadline => {}
                    _ => return ApiResponse::ok(result),
                }
            }
            Ok(Err(e)) => {
                return ApiResponse::error("collaboration_command_rejected", e.to_string())
            }
            Err(e) => return ApiResponse::error("collaboration_store", e.to_string()),
        }
    }
}
fn repeat(
    db: &Connection,
    p: &str,
    who: &str,
    v: &Value,
    f: impl FnOnce() -> R<Value>,
) -> R<Value> {
    let request = id(v, "requestId")?;
    let scoped;
    let who = if who.starts_with('@') && v.get("scopeSessionId").is_some() {
        scoped = format!("{who}\u{1f}{}", id(v, "scopeSessionId")?);
        &scoped
    } else {
        who
    };
    // Preserve the scoped command envelope for cleanup. Its digest compares the
    // exact authored input on retries without storing a second copy of the letter.
    let encoded = v.to_string();
    let mut stored = v.clone();
    if v["action"] == "message.send" && v.get("text").is_some() {
        use sha2::{Digest, Sha256};
        stored.as_object_mut().unwrap().insert(
            "text".into(),
            json!({"sha256":format!("{:x}",Sha256::digest(encoded.as_bytes()))}),
        );
    }
    let compact = stored.to_string();
    if let Some((body, resp)) = db
        .query_row(
            "SELECT body,response FROM collab_receipts WHERE project=? AND actor=? AND request=?",
            params![p, who, request],
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
        )
        .optional()?
    {
        if body != encoded && body != compact {
            return fail("Request ID was already used for different input");
        }
        return Ok(serde_json::from_str(&resp)?);
    }
    let before = seq(db, p)?;
    let result = f()?;
    bus_correlation::command(db, p, request, before, seq(db, p)?)?;
    db.execute(
        "INSERT INTO collab_receipts VALUES(?,?,?,?,?)",
        params![p, who, request, compact, result.to_string()],
    )?;
    Ok(result)
}
fn configure_model(db: &Connection, v: &Value, models: Result<&[Value], &str>) -> R<Value> {
    let project = id(v, "projectId")?;
    let owner = actor(db, project, id(v, "sessionId")?)?;
    repeat(db, project, member_id(&owner)?, v, || {
        model_config::configure(db, project, v, &owner, models)
    })
}

fn dispatch_with_profiles(
    db: &Connection,
    v: &Value,
    internal: bool,
    profiles: model_config::Profiles<'_>,
) -> R<Value> {
    scope_domain::command(db, v, internal, |cmd| {
        dispatch_storage(db, cmd, internal, profiles)
    })
}
fn dispatch_storage(
    db: &Connection,
    v: &Value,
    internal: bool,
    profiles: model_config::Profiles<'_>,
) -> R<Value> {
    let action = req(v, "action")?;
    if matches!(
        action,
        "template.list" | "template.save" | "template.delete"
    ) {
        if internal {
            return fail("Template management requires Host user authorization");
        }
        if action == "template.list" {
            return Ok(json!({"templates":templates::list(db)?}));
        }
        if action == "template.delete" {
            return templates::delete(db, v);
        }
        return templates::save(db, v, profiles);
    }
    if action.starts_with("registry.") {
        if internal {
            return fail("Registration management requires Host user authorization");
        }
        if action == "registry.save" && v["entity"]["kind"] == "native" {
            let mut cmd = v.clone();
            model_config::normalize(&mut cmd["entity"], profiles)?;
            return entities::registry_action(db, action, &cmd);
        }
        return entities::registry_action(db, action, v);
    }
    match action {
        "evidence.nextReview" if internal => {
            let next = network::next_review(db)?;
            if !next["request"].is_null() {
                return Ok(next);
            }
            return file_approval::next_review(db);
        }
        "evidence.reviewed" if internal && id(v, "approvalId")?.starts_with("file-") => {
            return file_approval::decide(db, v, true)
        }
        "vendor.input.respond" if !internal => {
            return repeat(db, id(v, "projectId")?, "@user", v, || {
                vendor_inputs::respond(db, v)
            })
        }
        "file.decide" if !internal => {
            return repeat(db, id(v, "projectId")?, "@user", v, || {
                file_approval::decide(db, v, false)
            })
        }
        "evidence.reviewed" if internal => return network::decide(db, v, true),
        "evidence.decide" if !internal => return network::decide(db, v, false),
        _ => {}
    }
    if internal && action == "native.next" {
        return native::next(db, v["maxConcurrent"].as_i64().unwrap_or(4), profiles);
    }
    if internal && action == "native.parkRecovered" {
        return recovery::park(db, v);
    }
    if internal && action == "native.recover" {
        return native::recover(db);
    }
    if action == "project.context" && internal {
        return entities::context(db, id(v, "sessionId")?, opt(v, "runId"));
    }
    if let Some(query) = reader_snapshot::Query::user(action, internal) {
        return query.read(db, v);
    }
    let p = id(v, "projectId")?;
    project_exists(db, p)?;
    if internal && matches!(action, "native.bind" | "native.fail") {
        return native::command(db, p, action, v);
    }
    if !internal && action == "team.activate" {
        let s = id(v, "scopeSessionId")?;
        if !supervision::configured_planner(db, s)? {
            return fail("Enable collaboration before activating this conversation team");
        }
        return entities::coordinator(db, p, s, None);
    }
    if internal && action == "coordinator.bind" {
        let s = id(v, "sessionId")?;
        source::require_planner(db, s, id(v, "runId")?)?;
        return entities::coordinator(db, p, s, Some(id(v, "runId")?));
    }
    if internal && action == "member.bind" {
        return entities::bind(db, p, v);
    }
    if internal
        && matches!(
            action,
            "task.create" | "task.retry" | "task.cancel" | "task.review" | "task.opinion"
        )
        && db.query_row(
            "SELECT EXISTS(SELECT 1 FROM collab_attempts WHERE project=? AND session=? AND run=?
         AND json_extract(data,'$.dutyReadOnly') IS 1)",
            params![p, id(v, "sessionId")?, opt(v, "runId")],
            |row| row.get::<_, bool>(0),
        )?
    {
        return fail("Read-only duty cannot manage project work");
    }
    let from = if internal {
        Some(actor(db, p, id(v, "sessionId")?)?)
    } else {
        None
    };
    if let Some(actor) = &from {
        if actor["plannerMandate"] == true {
            source::require_planner(
                db,
                id(v, "sessionId")?,
                opt(v, "callerRunId").unwrap_or(required_text(v, "runId")?),
            )?;
        }
    }
    source::catchup(db, p)?;
    let who = from.as_ref().and_then(|m| opt(m, "id"));
    match action {
        "pairing.issue" | "pairing.revoke" if !internal => pairing::manage(db, p, v),
        "template.apply" if !internal => {
            repeat(db, p, "@user", v, || templates::apply(db, p, v, profiles))
        }
        "source.ingest" if !internal => repeat(db, p, "@source", v, || {
            let root = team::command_root(db, p, v)?;
            let mut payload = json!({"source":id(v,"source")?,"sourceId":id(v,"sourceId")?,"text":req(v,"text")?,"tags":strings(v,"tags")?});
            if let Some(s) = opt(v, "scopeSessionId") {
                payload["scopeSessionId"] = json!(s);
            }
            if let Some((seq,body))=db.query_row(
                "SELECT seq,payload FROM collab_events WHERE project=? AND type='source.received'
                 AND json_extract(payload,'$.source')=? AND json_extract(payload,'$.sourceId')=?
                 AND json_extract(payload,'$.scopeSessionId') IS ?",
                params![p,id(v,"source")?,id(v,"sourceId")?,opt(v,"scopeSessionId")],|row|Ok((row.get::<_,i64>(0)?,row.get::<_,String>(1)?))
            ).optional()?{
                if body!=payload.to_string(){return fail("Source fact identity already used for different content");}
                return Ok(json!({"sequence":team_bus::delivery_seq(db,p,seq)?}));
            }
            let sequence = append(
                db,
                p,
                "source.received",
                root.as_deref(),
                None,
                None,
                &payload,
            )?;
            Ok(json!({"sequence":team_bus::delivery_seq(db,p,sequence)?}))
        }),
        "team.setFailureReviewer" => repeat(db, p, who.unwrap_or("@user"), v, || {
            failure_reviewer_config::configure(db, p, v, from.as_ref())
        }),
        "team.setClassic" if !internal => {
            repeat(db, p, "@user", v, || classic::configure(db, p, v, profiles))
        }
        "team.setCustomizationPolicy" if !internal => {
            repeat(db, p, "@user", v, || appointment::policy(db, p, v))
        }
        "member.connectForSession" if internal => {
            let owner = from.as_ref().unwrap();
            repeat(db, p, member_id(owner)?, v, || {
                appointment::connect(db, p, v, owner)
            })
        }
        "member.createForSession" if internal => {
            let owner = from.as_ref().unwrap();
            repeat(db, p, member_id(owner)?, v, || {
                let mut cmd = v.clone();
                if cmd.get("registrationId").is_some() {
                    model_config::normalize_member(db, &mut cmd, profiles)?;
                }
                appointment::create(db, p, &cmd, owner)
            })
            .map(model_view::member)
        }
        "member.retire" if !internal => repeat(db, p, "@user", v, || retirement::command(db, p, v)),
        "reviewRoute.save" if !internal => gate::save(db, p, v),
        "project.snapshot" if !internal && v.get("scopeSessionId").is_some() => {
            scoped_view::snapshot(db, p, id(v, "scopeSessionId")?)
        }
        "project.snapshot" if !internal => entities::snapshot(db, p),
        "events.read" if !internal && v.get("scopeSessionId").is_some() => team_bus::page(
            db,
            p,
            id(v, "scopeSessionId")?,
            v["afterSequence"].as_i64().unwrap_or(0),
            v["beforeSequence"].as_i64(),
            256,
        ),
        "events.read" if !internal => {
            source::event_page(db, p, v["afterSequence"].as_i64().unwrap_or(0))
        }
        "member.save" if !internal => {
            let mut cmd = v.clone();
            model_config::normalize_member(db, &mut cmd["entity"], profiles)?;
            entities::project_action(db, p, action, &cmd)
        }
        "rule.save" | "rule.preview" if !internal => entities::project_action(db, p, action, v),
        "task.opinion" if internal => {
            let owner = from
                .as_ref()
                .ok_or_else(|| Failure("Opinion requester is not a project member".into()))?;
            repeat(db, p, member_id(owner)?, v, || {
                opinion::request(db, p, v, owner)
            })
        }
        "project.accept" if internal => {
            let owner = from.as_ref().unwrap();
            repeat(db, p, member_id(owner)?, v, || {
                review::accept_request(db, p, v, owner)
            })
        }
        "task.review" => repeat(db, p, who.unwrap_or("@user"), v, || {
            let mut task = work::review(db, p, v, from.as_ref())?;
            if let Some(actor) = &from {
                if let Some(status) = review::order_status(db, p, v, actor, &task)? {
                    task["orderAcceptance"] = status;
                }
            }
            Ok(task)
        }),
        "task.create" | "task.retry" | "task.cancel" => {
            repeat(db, p, who.unwrap_or("@user"), v, || {
                if action != "task.create" {
                    return work::task_action(db, p, action, v, from.as_ref());
                }
                let task = work::create_task(db, p, v, from.as_ref(), Some(profiles))?;
                let origin = if !internal {
                    let mut origin = json!({"taskId":task["id"]});
                    if v.get("scopeSessionId").is_some() {
                        let session = id(v, "scopeSessionId")?;
                        verify_session(db, p, session)?;
                        origin["sessionId"] = json!(session);
                    }
                    Some(origin)
                } else if let (Some(s), Some(r)) = (opt(v, "sessionId"), opt(v, "runId")) {
                    review::session_request(db, p, s, r)?
                } else {
                    None
                };
                let task = review::link_request(db, p, task, origin)?;
                let task = workflow::dispatch(db, p, task, from.as_ref(), v)?;
                opinion::configure_delivery(db, p, v, task)
            })
        }
        "task.claim" | "task.settle" | "task.bind" if internal => {
            work::task_action(db, p, action, v, from.as_ref())
        }
        "attempt.tool.read" if !internal => tool_parts::read(db, p, v),
        "attempt.read" => work::attempt_read(db, p, v, from.as_ref()),
        "message.send" | "message.recv" | "message.ack" | "message.wait" | "message.await"
            if internal =>
        {
            mail::command(db, p, who.unwrap(), action, v)
        }
        _ => fail("Unsupported or unauthorized project collaboration action"),
    }
}
async fn probe_and_save(
    state: &HostState,
    paths: &(PathBuf, PathBuf),
    entry: Value,
) -> Json<ApiResponse> {
    let result = if entry["kind"] == "native" {
        state.execution.admit(false).map(|_|json!({"kind":"native","executable":"","available":true,"protocol":"session","details":{}})).map_err(|error|error.message)
    } else if entry["transport"] == "antigravity-headless" {
        crate::external_agent::probe_oneshot(entry["executable"].as_str().unwrap_or("")).map(
            |mut v| {
                v["protocol"] = json!("antigravity-headless");
                v
            },
        )
    } else {
        crate::external_agent::probe(
            entry["kind"].as_str().unwrap_or(""),
            entry["executable"].as_str().unwrap_or(""),
            entry["executionMode"] == "vendor",
        )
        .await
    };
    let (catalog, journal) = paths.clone();
    let saved = result.clone();
    let persisted = tokio::task::spawn_blocking(move || {
        transaction(&catalog, &journal, |db| save_probe(db, &entry, &saved))
    })
    .await;
    match persisted {
        Ok(Ok(())) => match result {
            Ok(data) => ApiResponse::ok(data),
            Err(reason) => ApiResponse::error("collaboration_probe_failed", reason),
        },
        Ok(Err(error)) => ApiResponse::error("collaboration_probe_stale", error.to_string()),
        Err(error) => ApiResponse::error("collaboration_store", error.to_string()),
    }
}

fn save_probe(db: &Connection, entry: &Value, result: &Result<Value, String>) -> R<()> {
    let key = id(entry, "id")?;
    let mut current = registration(db, key)?;
    if current["revision"] != entry["revision"] {
        return fail("Registration changed during probe");
    }
    let at: String = db.query_row("SELECT strftime('%Y-%m-%dT%H:%M:%fZ','now')", [], |row| {
        row.get(0)
    })?;
    let mut receipt = json!({"revision":entry["revision"],"verifiedAt":at});
    match result {
        Ok(details) => {
            receipt["status"] = json!("verified");
            receipt["details"] = details.clone();
        }
        Err(reason) => {
            receipt["status"] = json!("failed");
            receipt["reason"] = json!(reason);
        }
    }
    current["probe"] = receipt;
    db.execute(
        "UPDATE collab_registry SET data=? WHERE id=?",
        params![current.to_string(), key],
    )?;
    Ok(())
}
#[cfg(test)]
pub(crate) mod tests;
