use self::commands::{
    validate_collaboration_role, validate_command, validate_feedback, validate_reasoning_override,
    validate_reply, validate_session_mode,
};
pub(crate) use self::commands::{
    validate_model_settings, validate_permission_patches, validate_subagent_settings,
};
use self::context_validation::{
    validate_context_items, validate_context_messages, validate_context_model_view,
    validate_context_partitions, validate_context_tools, validate_output_audience,
    validate_provider_turn_output_blocks, validate_truncated_call_inputs,
};
use self::event_validation::validate_new_event;
use self::event_writes::insert_event;
pub(crate) use self::plan_validation::validate_plan_operations;
use self::plan_validation::{
    validate_display_text, validate_focus_text, validate_plan_authorities, validate_plan_steps,
    validate_todo_items,
};
use self::runtime_snapshot::{
    validate_provider_runtime_snapshot, validate_run_runtime_snapshot, validate_runtime_identity,
};
pub(crate) use self::session_inputs::validate_agent_context;
use self::session_inputs::{
    validate_agent_capabilities, validate_filesystem_references, validate_plugin_selection_list,
    validate_skill_references, validate_team_key, validate_workspace_bindings,
};
mod authorizations;
mod commands;
pub(crate) mod context_storage;
mod context_validation;
mod event_validation;
mod event_writes;
mod journal_reads;
mod plan_validation;
mod run_history;
pub(crate) use run_history::{ManagedJobIdentity, RunCleanupFacts, UnconfirmedResource};
mod runtime_snapshot;
mod session_inputs;
mod workspace_queries;
use crate::local_agent_permissions::KernelPermissionModel;
use achbit_kernel_abi::{valid_logical_path, valid_media_type, valid_plugin_uri};
use rusqlite::{params, Connection, OptionalExtension, Transaction, TransactionBehavior};
use serde_json::{json, Map, Value};
use std::path::Path;
use std::sync::{Arc, Mutex, RwLock};
pub(crate) use workspace_queries::SelectedFile;

pub(crate) mod branch;
#[cfg(feature = "debug-control")]
mod debug_input;
mod permission_replay;
mod reading_facts;
mod shell_output;
mod transcript;
pub(crate) use reading_facts::{ReadingFactsEncoder, READING_FACTS_V1};

const SESSION_STORE_SCHEMA: &str = include_str!("../../../contracts/agent-runtime/session.sql");
// Keep the SQLite expression identical at index creation and indexed recovery reads.
const INDEXED_EVENT_TYPE: &str = "CASE WHEN json_valid(payload_json) THEN event_type ELSE '' END";
// A stop may commit without appending an event. Index just those receipts so
// opening a pending approval never parses the Session's earlier message bodies.
const ACCEPTED_STOP: &str =
    "json_extract(command_json,'$.type')='run.cancel' AND json_extract(reply_json,'$.status')='accepted'";
const EVENT_VERSION: &str = "achbit.session-event.v5";
const COMMAND_VERSION: &str = "achbit.command.v3";
const REPLY_VERSION: &str = "achbit.command-reply.v3";

#[derive(Debug, Clone)]
pub(crate) struct LocalAgentStoreError {
    pub(crate) code: &'static str,
    pub(crate) message: String,
}

impl LocalAgentStoreError {
    pub(crate) fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }
}

#[derive(Clone)]
pub(crate) struct LocalAgentJournal {
    path: Arc<Path>,
    connection_id: Arc<str>,
    context_snapshots: Arc<context_storage::SnapshotCache>,
    pub(crate) reader: SessionCatalogReader,
    permissions: Arc<RwLock<KernelPermissionModel>>,
}

/// Catalog reads need creation facts, but never an unrecovered permission model.
#[derive(Clone)]
pub(crate) struct SessionCatalogReader(Arc<Mutex<Connection>>);

impl SessionCatalogReader {
    pub(crate) fn open(path: &Path) -> Result<Self, LocalAgentStoreError> {
        Ok(Self(Arc::new(Mutex::new(open_session_store(path)?))))
    }

    fn lock(&self) -> Result<std::sync::MutexGuard<'_, Connection>, LocalAgentStoreError> {
        self.0.lock().map_err(|_| {
            LocalAgentStoreError::new("session_store_lock_failed", "Session store lock poisoned.")
        })
    }

    /// Resource field projection only. Membership, grants and edited visibility
    /// are reduced by Session using the same rules as its full projection.
    pub(crate) fn read_resources(
        &self,
        session_id: &str,
        record_ids: &[String],
    ) -> Result<Value, LocalAgentStoreError> {
        validate_id("sessionId", session_id)?;
        let record_ids = serde_json::to_string(record_ids).map_err(|error| {
            LocalAgentStoreError::new("session_resource_query_invalid", error.to_string())
        })?;
        let connection = self.lock()?;
        let revision: i64 = connection
            .query_row(
                "SELECT (SELECT COALESCE(MAX(sequence),0) FROM session_events WHERE session_id=?1)
                 FROM sessions WHERE session_id=?1",
                [session_id],
                |row| row.get(0),
            )
            .optional()
            .map_err(sql_error("session_read_failed"))?
            .ok_or_else(|| LocalAgentStoreError::new("session_not_found", "Session not found."))?;
        // Never materialize model context or unrelated tool outputs. Requested
        // records and artifact sources stay intact for Session's shared decoder.
        let mut statement = connection.prepare(
            "SELECT sequence,event_type,run_id,call_id,
             CASE
               WHEN event_type='session.created' THEN json_object('workspaceBindings',json_extract(payload_json,'$.workspaceBindings'))
               WHEN event_type='session.workspaces.updated' THEN json_object('baseBindings',json_extract(payload_json,'$.baseBindings'),
                 'workspaceBindings',json_extract(payload_json,'$.workspaceBindings'))
               WHEN event_type='session.directory-index.attached' THEN json_object('workspaceBinding',json_extract(payload_json,'$.workspaceBinding'))
               WHEN event_type='session.directory-index.detached' THEN json_object('workspaceId',json_extract(payload_json,'$.workspaceId'))
               WHEN event_type='message.committed' THEN json_object('filesystemReferences',coalesce(json_extract(payload_json,'$.filesystemReferences'),json('[]')))
               WHEN event_type='approval.requested' THEN json_object('approvalId',json_extract(payload_json,'$.approvalId'),
                 'preview',json_patch(json_object('summary',json_extract(payload_json,'$.preview.summary')),
                   CASE WHEN json_type(payload_json,'$.preview.authorizationContext') IS NULL THEN '{}'
                   ELSE json_object('authorizationContext',json_extract(payload_json,'$.preview.authorizationContext')) END))
               WHEN event_type='approval.resolved' THEN json_patch(json_object('approvalId',json_extract(payload_json,'$.approvalId'),
                 'decision',json_extract(payload_json,'$.decision'),'authorityId',json_extract(payload_json,'$.authorityId')),
                   CASE WHEN json_type(payload_json,'$.authorizationScope') IS NULL THEN '{}'
                   ELSE json_object('authorizationScope',json_extract(payload_json,'$.authorizationScope')) END)
               WHEN event_type='approval.revoked' THEN json_object('authorityId',json_extract(payload_json,'$.authorityId'))
               WHEN event_type='conversation.revised' THEN json_object('fromSequence',json_extract(payload_json,'$.fromSequence'),
                 'throughSequence',json_extract(payload_json,'$.throughSequence'))
               WHEN event_type='tool.completed' THEN
                 CASE WHEN json_type(payload_json,'$.record.output.artifacts') IS NOT NULL
                   OR json_extract(payload_json,'$.record.recordId') IN (SELECT value FROM json_each(?2)) THEN payload_json ELSE '{}' END
               WHEN event_type='process.updated' THEN json_object('job',json_object('callId',json_extract(payload_json,'$.job.callId')))
               ELSE '{}'
             END
             FROM session_events WHERE session_id=?1 AND sequence<=?3 AND
               (event_type IN ('session.created','session.workspaces.updated','session.directory-index.attached','session.directory-index.detached',
                 'message.committed','approval.requested','approval.resolved','approval.revoked','run.settled','conversation.revised',
                 'tool.completed','tool.input-rejected','tool.not-executed')
                OR (json_array_length(?2)>0 AND event_type='process.updated')) ORDER BY sequence",
        ).map_err(sql_error("session_resource_read_prepare_failed"))?;
        let rows = statement
            .query_map(params![session_id, record_ids, revision], |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, Option<String>>(2)?,
                    row.get::<_, Option<String>>(3)?,
                    row.get::<_, String>(4)?,
                ))
            })
            .map_err(sql_error("session_resource_read_failed"))?;
        let mut events = Vec::new();
        for row in rows {
            let (sequence, kind, run_id, call_id, payload) =
                row.map_err(sql_error("session_resource_read_failed"))?;
            let mut event = json!({"sessionId":session_id,"sequence":sequence,"type":kind});
            event["payload"] = decode_json(&payload, "session_event_corrupt")?;
            if let Some(run_id) = run_id {
                event["runId"] = json!(run_id);
            }
            if let Some(call_id) = call_id {
                event["callId"] = json!(call_id);
            }
            events.push(event);
        }
        let mut result = json!({"sessionId":session_id,"revision":revision});
        result["events"] = Value::Array(events);
        Ok(result)
    }

    pub(crate) fn read_agent_lifecycle(
        &self,
        session_id: &str,
    ) -> Result<Value, LocalAgentStoreError> {
        validate_id("sessionId", session_id)?;
        let connection = self.lock()?;
        // Positive, unique sequences make count == tip a complete gap check. Keep
        // this check on the primary key index, without fetching conversation bodies.
        let (revision, count): (i64, i64) = connection
            .query_row(
                "SELECT (SELECT COALESCE(MAX(sequence),0) FROM session_events WHERE session_id=?1),
                        (SELECT COUNT(*) FROM session_events WHERE session_id=?1)
                 FROM sessions WHERE session_id=?1",
                params![session_id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()
            .map_err(sql_error("session_read_failed"))?
            .ok_or_else(|| LocalAgentStoreError::new("session_not_found", "Session not found."))?;
        if revision != count {
            return Err(LocalAgentStoreError::new(
                "session_event_sequence_gap",
                "Session journal contains a gap.",
            ));
        }
        // Extract before materialization: runtime snapshots, messages, tool results
        // and task request/result bodies are never decoded or returned by this read path.
        let mut statement = connection.prepare(
            "SELECT sequence, event_type, run_id, call_id,
             CASE
               WHEN event_type='session.created' THEN
                 CASE WHEN json_type(payload_json, '$.agentContext') IS NULL THEN '{}'
                 ELSE json_object('agentContext', json_extract(payload_json, '$.agentContext')) END
               WHEN event_type='agent.task.created' THEN json_remove(payload_json, '$.text')
               WHEN event_type='agent.task.completed' THEN json_object('taskId', json_extract(payload_json, '$.taskId'),
                 'result', json_object('outcome', json_extract(payload_json, '$.result.outcome')))
               ELSE payload_json
             END
             FROM session_events WHERE session_id=?1 AND sequence<=?2
             AND event_type IN ('session.created','agent.task.created','agent.task.started','agent.task.completed','agent.closed')
             ORDER BY sequence ASC",
        ).map_err(sql_error("session_agent_lifecycle_read_prepare_failed"))?;
        let rows = statement
            .query_map(params![session_id, revision], |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, Option<String>>(2)?,
                    row.get::<_, Option<String>>(3)?,
                    row.get::<_, String>(4)?,
                ))
            })
            .map_err(sql_error("session_agent_lifecycle_read_failed"))?;
        let mut events = Vec::new();
        for row in rows {
            let (sequence, event_type, run_id, call_id, payload) =
                row.map_err(sql_error("session_agent_lifecycle_read_failed"))?;
            let mut event = json!({"sessionId":session_id, "sequence":sequence,
                "type":event_type, "payload":decode_json(&payload, "session_event_corrupt")?});
            if let Some(run_id) = run_id {
                event["runId"] = json!(run_id);
            }
            if let Some(call_id) = call_id {
                event["callId"] = json!(call_id);
            }
            events.push(event);
        }
        Ok(json!({"sessionId":session_id, "revision":revision, "events":events}))
    }

    pub(crate) fn is_descendant_session(
        &self,
        parent: &str,
        target: &str,
    ) -> Result<bool, LocalAgentStoreError> {
        let connection = self.lock()?;
        let mut current = target.to_owned();
        let mut visited = std::collections::HashSet::new();
        while let Some(context) = read_agent_context(&connection, &current)? {
            if !visited.insert(current) {
                return Err(LocalAgentStoreError::new(
                    "agent_lineage_cycle",
                    "Cycle in agent parent relationships.",
                ));
            }
            current = context["parentSessionId"]
                .as_str()
                .expect("validated agent context")
                .to_owned();
            if current == parent {
                return Ok(true);
            }
        }
        Ok(false)
    }

    pub(crate) fn visible_sessions(
        &self,
        ids: &[&str],
    ) -> Result<Vec<String>, LocalAgentStoreError> {
        let (visible, missing) = self.catalog_candidates(ids)?;
        if !missing.is_empty() {
            return Err(missing_creation_fact());
        }
        Ok(visible)
    }

    // A catalog snapshot can outlive a journal row. The Host must verify each
    // missing row against deletion evidence before it can return the listing.
    pub(crate) fn catalog_candidates(
        &self,
        ids: &[&str],
    ) -> Result<(Vec<String>, Vec<String>), LocalAgentStoreError> {
        let connection = self.lock()?;
        let requested = serde_json::to_string(ids).map_err(|e| {
            LocalAgentStoreError::new("session_creation_read_failed", e.to_string())
        })?;
        let mut statement = connection
            .prepare(
                "SELECT requested.value, (SELECT payload_json FROM session_events
             WHERE session_id=requested.value AND event_type='session.created')
             FROM json_each(?1) AS requested ORDER BY requested.key",
            )
            .map_err(sql_error("session_creation_read_failed"))?;
        let mut rows = statement
            .query([requested])
            .map_err(sql_error("session_creation_read_failed"))?;
        let mut missing = Vec::new();
        let mut visible = Vec::new();
        while let Some(row) = rows
            .next()
            .map_err(sql_error("session_creation_read_failed"))?
        {
            let id: String = row
                .get(0)
                .map_err(sql_error("session_creation_read_failed"))?;
            validate_id("sessionId", &id)?;
            let payload = row
                .get::<_, Option<String>>(1)
                .map_err(sql_error("session_creation_read_failed"))?;
            if payload.is_none() {
                missing.push(id);
            } else if creation_agent_context(&id, payload)?.is_none() {
                visible.push(id);
            }
        }
        Ok((visible, missing))
    }
}

fn open_session_store(path: &Path) -> Result<Connection, LocalAgentStoreError> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|error| {
            LocalAgentStoreError::new(
                "session_store_directory_failed",
                format!("Cannot create session store directory: {error}"),
            )
        })?;
    }
    let existed = path.exists();
    let connection = Connection::open(path).map_err(sql_open_error)?;
    connection
        .busy_timeout(std::time::Duration::from_secs(5))
        .map_err(sql_error("session_store_busy_timeout_failed"))?;
    connection
        .execute_batch("PRAGMA foreign_keys = ON; PRAGMA synchronous = FULL;")
        .map_err(sql_error("session_store_pragma_failed"))?;
    if !existed || sqlite_is_empty(&connection)? {
        connection
            .execute_batch(SESSION_STORE_SCHEMA)
            .map_err(sql_error("session_store_schema_create_failed"))?;
        // A fresh database has no historical rows to scan. Expose the empty
        // projection before the first UI request. Existing stores migrate off-thread.
        crate::history::create_empty(&connection)
            .map_err(sql_error("history_schema_create_failed"))?;
    }
    context_storage::register(&connection).map_err(sql_error("session_context_decoder_failed"))?;
    verify_session_store(&connection)?;
    Ok(connection)
}

fn read_agent_context(
    connection: &Connection,
    session_id: &str,
) -> Result<Option<Value>, LocalAgentStoreError> {
    validate_id("sessionId", session_id)?;
    let encoded = connection.query_row(
            "SELECT payload_json FROM session_events WHERE session_id=?1 AND event_type='session.created'",
            [session_id], |row| row.get::<_, String>(0),
        ).optional().map_err(sql_error("session_creation_read_failed"))?;
    creation_agent_context(session_id, encoded)
}

// Only the audience link is needed to filter a message. Do not copy the
// provider transcript or large tool inputs into the sparse history response.
fn message_audience(payload: &str) -> serde_json::Result<Option<Box<serde_json::value::RawValue>>> {
    #[derive(serde::Deserialize, serde::Serialize)]
    #[serde(rename_all = "camelCase")]
    struct Audience {
        provider_request_id: Option<String>,
        output_audience: Option<String>,
    }
    let fact: Audience = serde_json::from_str(payload)?;
    if fact.output_audience.as_deref() != Some("internal") {
        return Ok(None);
    }
    serde_json::value::to_raw_value(&fact).map(Some)
}

pub(crate) fn missing_creation_fact() -> LocalAgentStoreError {
    LocalAgentStoreError::new("session_not_found", "Missing session creation record.")
}

fn creation_agent_context(
    session_id: &str,
    encoded: Option<String>,
) -> Result<Option<Value>, LocalAgentStoreError> {
    let encoded = encoded.ok_or_else(missing_creation_fact)?;
    let payload = decode_json(&encoded, "session_creation_corrupt")?;
    let context = payload.get("agentContext").cloned();
    if let Some(context) = context.as_ref() {
        validate_agent_context(context, session_id)?;
    }
    Ok(context)
}

#[derive(Debug)]
struct ValidatedNewEvent<'a>(&'a Value);

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct RunLifecycleCursor {
    pub(crate) session_id: String,
    pub(crate) after: u64,
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct JournalEvent<Payload> {
    schema_version: &'static str,
    event_id: String,
    session_id: String,
    sequence: i64,
    occurred_at: String,
    #[serde(rename = "type")]
    event_type: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    run_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    call_id: Option<String>,
    payload: Payload,
}

#[derive(serde::Serialize)]
pub(crate) struct JournalEventPublication {
    pub(crate) value: Vec<JournalEvent<Box<serde_json::value::RawValue>>>,
    pub(crate) permissions: Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) revision: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RunProviderRuntime {
    pub(crate) provider_runtime_ref: String,
    pub(crate) profile_id: String,
    pub(crate) reasoning_effort_override: Option<String>,
    pub(crate) context_window_tokens: u64,
    pub(crate) max_output_tokens: u32,
    pub(crate) api_surface: String,
    pub(crate) hosted_web_search: String,
    pub(crate) web_search_owner: String,
    pub(crate) file_input_media_types: Vec<String>,
}

// SQLite visits rows in journal order during the one-time replay index build. On cold
// macOS volumes, a bounded sequential I/O hint lets the OS read ahead of JSON validation.
#[cfg(target_os = "macos")]
fn advise_replay_index_scan(path: &Path) -> std::io::Result<()> {
    let file = std::fs::File::open(path)?;
    let length = file.metadata()?.len().min(256 * 1024 * 1024);
    rustix::fs::fcntl_rdadvise(&file, 0, length)?;
    Ok(())
}

impl LocalAgentJournal {
    #[cfg(test)]
    pub(crate) fn open(path: &Path) -> Result<Self, LocalAgentStoreError> {
        Self::open_with_catalog(path, None)
    }

    pub(crate) fn open_with_catalog(
        path: &Path,
        catalog: Option<&SessionCatalogReader>,
    ) -> Result<Self, LocalAgentStoreError> {
        let connection = open_session_store(path)?;
        // Index the kind together with JSON validity. Old stores build this once on the
        // execution thread; SQLite maintains it with each journal append afterwards.
        let (has_replay_index, has_lookup_indexes): (bool, bool) = connection
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_schema
                    WHERE type='index' AND name='session_events_permission_replay'),
                    (SELECT count(*)=2 FROM sqlite_schema WHERE type='index'
                     AND name IN ('session_context_request','session_accepted_stop'))",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .map_err(sql_error("session_store_index_create_failed"))?;
        if !has_replay_index {
            // A long transcript uses this independent connection. Finish its transaction
            // before taking SQLite's exclusive schema lock during an upgrade.
            let _catalog_guard = catalog.map(SessionCatalogReader::lock).transpose()?;
            #[cfg(target_os = "macos")]
            let _ = advise_replay_index_scan(path); // Advisory only. SQLite owns validation and errors.
            connection.execute_batch(&format!(
                "CREATE INDEX IF NOT EXISTS session_events_permission_replay ON session_events({INDEXED_EVENT_TYPE});"
            )).map_err(sql_error("session_store_index_create_failed"))?;
        }
        let mut permissions = KernelPermissionModel::default();
        {
            let observed_types = encode_json(
                &json!(KernelPermissionModel::observed_event_types().collect::<Vec<_>>()),
                "permission_model_restore_failed",
            )?;
            // Do not allocate/decode historical model contexts and tool outputs
            // merely to discard them. The live model owns the event selection;
            // rowid retains cross-session causality. Keep corrupt JSON in the
            // result so the original decoder still reports startup failures.
            let mut statement = connection.prepare(&format!(
                "SELECT session_id,event_type,payload_json,run_id,call_id,sequence FROM session_events
                 WHERE rowid IN (
                     SELECT rowid FROM session_events
                     WHERE ({INDEXED_EVENT_TYPE}) IN (SELECT value FROM json_each(?1) UNION ALL SELECT '')
                 )
                 ORDER BY rowid",
            )).map_err(sql_error("permission_model_restore_failed"))?;
            let rows = statement
                .query_map([observed_types], |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, String>(2)?,
                        row.get::<_, Option<String>>(3)?,
                        row.get::<_, Option<String>>(4)?,
                        row.get::<_, i64>(5)?,
                    ))
                })
                .map_err(sql_error("permission_model_restore_failed"))?;
            for row in rows {
                let (session, kind, payload, run, call, sequence) =
                    row.map_err(sql_error("permission_model_restore_failed"))?;
                let mut event = json!({"sessionId":session,"type":kind,
                    "runId":run,"callId":call,"sequence":sequence});
                event["payload"] = if kind == "provider.turn.settled" {
                    permission_replay::provider_fact(&payload)?
                } else {
                    decode_json(&payload, "permission_model_restore_failed")?
                };
                if KernelPermissionModel::observes(&event) {
                    permissions.restore(&event)?;
                }
            }
        }
        if !has_lookup_indexes {
            // Replay must report corrupt JSON before json_extract runs during index creation.
            let _catalog_guard = catalog.map(SessionCatalogReader::lock).transpose()?;
            connection.execute_batch(&format!(
                "CREATE INDEX IF NOT EXISTS session_context_request
                   ON session_events(session_id,run_id,json_extract(payload_json,'$.providerRequestId'),sequence)
                   WHERE event_type='context.composed';
                 CREATE INDEX IF NOT EXISTS session_accepted_stop
                   ON session_commands(session_id,json_extract(command_json,'$.runId'))
                   WHERE {ACCEPTED_STOP};"
            )).map_err(sql_error("session_store_index_create_failed"))?;
        }
        // Replay validates and applies every fact in order. Derived grant lookups
        // first become visible when this fully recovered Journal is returned.
        permissions.finish_restore();
        Ok(Self {
            connection_id: random_id("journal")?.into(),
            context_snapshots: Arc::default(),
            path: path.into(),
            reader: SessionCatalogReader(Arc::new(Mutex::new(connection))),
            permissions: Arc::new(RwLock::new(permissions)),
        })
    }

    #[cfg(test)]
    pub(crate) fn create_session(
        &self,
        session_id: &str,
        display_title: &str,
        workspace_bindings: &Value,
        profile_id: Option<&str>,
        agent_context: Option<&Value>,
    ) -> Result<Value, LocalAgentStoreError> {
        self.create_session_with_recipe(
            session_id,
            display_title,
            workspace_bindings,
            profile_id,
            agent_context,
            None,
            None,
        )
    }

    #[cfg(test)]
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn create_session_with_recipe(
        &self,
        session_id: &str,
        display_title: &str,
        workspace_bindings: &Value,
        profile_id: Option<&str>,
        agent_context: Option<&Value>,
        recipe: Option<&Value>,
        subagent_settings: Option<&Value>,
    ) -> Result<Value, LocalAgentStoreError> {
        self.create_session_with_branch(
            session_id,
            display_title,
            workspace_bindings,
            profile_id,
            agent_context,
            recipe,
            subagent_settings,
            None,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn create_session_with_branch(
        &self,
        session_id: &str,
        display_title: &str,
        workspace_bindings: &Value,
        profile_id: Option<&str>,
        agent_context: Option<&Value>,
        recipe: Option<&Value>,
        subagent_settings: Option<&Value>,
        branch: Option<&branch::BranchSource>,
    ) -> Result<Value, LocalAgentStoreError> {
        if let Some(settings) = subagent_settings {
            validate_subagent_settings(settings)?;
        }
        if let Some(recipe) = recipe {
            crate::local_agent_recipe::AgentRecipe::decode(recipe)
                .map_err(|error| LocalAgentStoreError::new("agent_recipe_invalid", error))?;
        }
        validate_id("sessionId", session_id)?;
        validate_display_title(display_title)?;
        if let Some(profile_id) = profile_id {
            validate_id("profileId", profile_id)?;
        }
        if let Some(context) = agent_context {
            validate_agent_context(context, session_id)?;
        }
        let bindings = validate_workspace_bindings(workspace_bindings)?;
        let mut connection = self.lock()?;
        let transaction = connection
            .transaction()
            .map_err(sql_error("session_create_transaction_failed"))?;
        transaction
            .execute(
                "INSERT INTO sessions(session_id, display_title, initial_profile_id, created_at)
                 VALUES (?1, ?2, ?3, ?4)",
                params![session_id, display_title, profile_id, crate::now_text()],
            )
            .map_err(sql_error("session_create_failed"))?;
        for (position, binding) in bindings.iter().enumerate() {
            transaction
                .execute(
                    "INSERT INTO session_workspace_bindings(
                         session_id, position, workspace_id, display_name
                     ) VALUES (?1, ?2, ?3, ?4)",
                    params![
                        session_id,
                        position as i64,
                        binding["workspaceId"].as_str(),
                        binding["displayName"].as_str(),
                    ],
                )
                .map_err(sql_error("session_binding_create_failed"))?;
        }
        let event = json!({
            "type": "session.created",
            "sessionId": session_id,
            "payload": {
                "displayTitle": display_title,
                "workspaceBindings": bindings,
                "profileId": profile_id,
                "agentContext": agent_context,
                "recipe": recipe,
                "subagentSettings": subagent_settings,
            }
        });
        let event = strip_null_object_fields(event);
        let committed = insert_event(
            &transaction,
            &self.context_snapshots,
            validate_new_event(&event, true)?,
        )?;
        if let Some(origin) = branch {
            if agent_context.is_some() {
                return Err(LocalAgentStoreError::new(
                    "branch_invalid",
                    "Cannot branch into a worker.",
                ));
            }
            origin.copy_messages(&transaction, session_id)?;
        }
        self.commit_with_permissions(
            transaction,
            std::slice::from_ref(&committed),
            "session_create_commit_failed",
        )?;
        Ok(committed)
    }

    pub(crate) fn agent_recipe(
        &self,
        session_id: &str,
    ) -> Result<crate::local_agent_recipe::AgentRecipe, LocalAgentStoreError> {
        let connection = self.lock()?;
        let encoded = connection.query_row(
            "SELECT payload_json FROM session_events WHERE session_id=?1 AND event_type='session.created'",
            [session_id], |row| row.get::<_, String>(0),
        ).optional().map_err(sql_error("session_creation_read_failed"))?
            .ok_or_else(|| LocalAgentStoreError::new("session_not_found", "Session creation fact is missing"))?;
        let payload = decode_json(&encoded, "session_creation_corrupt")?;
        crate::local_agent_recipe::AgentRecipe::decode(payload.get("recipe").unwrap_or(&json!({})))
            .map_err(|error| LocalAgentStoreError::new("agent_recipe_invalid", error))
    }

    pub(crate) fn has_archive(&self, id: &str) -> Result<bool, LocalAgentStoreError> {
        self.lock()?
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM sessions WHERE session_id=?1)",
                [id],
                |row| row.get(0),
            )
            .map_err(sql_error("session_archive_read_failed"))
    }

    pub(crate) fn agent_context(
        &self,
        session_id: &str,
    ) -> Result<Option<Value>, LocalAgentStoreError> {
        read_agent_context(&*self.lock()?, session_id)
    }

    /// Read the selected Session's facts, not Host defaults. A recorded run has its
    /// own frozen value; an older run without that field can only see earlier facts.
    pub(crate) fn subagent_settings_for_run(
        &self,
        session_id: &str,
        run_id: &str,
    ) -> Result<Option<Value>, LocalAgentStoreError> {
        let connection = self.lock()?;
        let encoded: Option<String> = connection.query_row(
            "WITH started AS (
               SELECT sequence, json_extract(payload_json,'$.runtimeSnapshot.subagentSettings') AS frozen
               FROM session_events WHERE session_id=?1 AND run_id=?2 AND event_type='run.started'
               ORDER BY sequence DESC LIMIT 1
             ), cutoff AS (SELECT COALESCE((SELECT sequence FROM started), ?3) AS seq)
             SELECT COALESCE(
               (SELECT frozen FROM started),
               (SELECT json_extract(payload_json, CASE event_type WHEN 'session.created' THEN '$.subagentSettings' ELSE '$.settings' END)
                FROM session_events WHERE session_id=?1 AND sequence < (SELECT seq FROM cutoff)
                  AND event_type IN ('session.created','session.subagent-settings.updated') ORDER BY sequence DESC LIMIT 1),
               (SELECT json_extract(payload_json,'$.runtimeSnapshot.subagentSettings') FROM session_events
                WHERE session_id=?1 AND sequence < (SELECT seq FROM cutoff) AND event_type='run.started'
                  AND json_type(payload_json,'$.runtimeSnapshot.subagentSettings') IS NOT NULL ORDER BY sequence DESC LIMIT 1)
             )",
            params![session_id, run_id, i64::MAX], |row| row.get(0),
        ).map_err(sql_error("session_subagent_settings_read_failed"))?;
        encoded
            .map(|text| {
                let value = decode_json(&text, "session_subagent_settings_corrupt")?;
                validate_subagent_settings(&value)?;
                Ok(value)
            })
            .transpose()
    }

    pub(crate) fn run_restricts_execution(
        &self,
        session: &str,
        run: &str,
    ) -> Result<bool, LocalAgentStoreError> {
        Ok(self
            .permission_model()?
            .run_restricts_execution(session, run))
    }

    pub(crate) fn collaboration_role_for_run(
        &self,
        session_id: &str,
        run_id: &str,
    ) -> Result<String, LocalAgentStoreError> {
        let connection = self.lock()?;
        // Even a legacy run whose snapshot has no role keeps its original standard role.
        let role: Option<String> = connection.query_row(
            "SELECT role FROM (
                SELECT 0 AS priority, sequence, COALESCE(json_extract(payload_json,'$.runtimeSnapshot.collaborationRole'),'standard') AS role
                FROM session_events WHERE session_id=?1 AND run_id=?2 AND event_type='run.started'
                UNION ALL
                SELECT 1, sequence, json_extract(payload_json,'$.role') FROM session_events
                WHERE session_id=?1 AND event_type='session.collaboration.updated'
             ) ORDER BY priority, sequence DESC LIMIT 1",
            params![session_id,run_id], |row| row.get(0),
        ).optional().map_err(sql_error("session_role_read_failed"))?;
        Ok(role.unwrap_or_else(|| "standard".into()))
    }

    /// A started run retains its selection after a later Session mode command.
    pub(crate) fn mode_for_run(
        &self,
        session_id: &str,
        run_id: &str,
    ) -> Result<String, LocalAgentStoreError> {
        let connection = self.lock()?;
        let started: Option<String> = connection.query_row(
            "SELECT payload_json FROM session_events WHERE session_id=?1 AND run_id=?2 AND event_type='run.started' ORDER BY sequence DESC LIMIT 1",
            params![session_id, run_id], |row| row.get(0),
        ).optional().map_err(sql_error("session_mode_read_failed"))?;
        if let Some(encoded) = started {
            let payload = decode_json(&encoded, "session_mode_corrupt")?;
            return match payload.pointer("/runtimeSnapshot/mode") {
                Some(mode) => validate_session_mode(mode).map(String::from),
                None => Ok("full".into()),
            };
        }
        let selected: Option<String> = connection.query_row(
            "SELECT payload_json FROM session_events WHERE session_id=?1 AND event_type='session.mode.updated' ORDER BY sequence DESC LIMIT 1",
            [session_id], |row| row.get(0),
        ).optional().map_err(sql_error("session_mode_read_failed"))?;
        match selected {
            Some(encoded) => {
                validate_session_mode(&decode_json(&encoded, "session_mode_corrupt")?["mode"])
                    .map(String::from)
            }
            None => Ok("full".into()),
        }
    }

    pub(crate) fn append(&self, event: &Value) -> Result<Value, LocalAgentStoreError> {
        let mut committed = self.append_batch(std::slice::from_ref(event))?;
        Ok(committed.remove(0))
    }

    pub(crate) fn append_batch(
        &self,
        events: &[Value],
    ) -> Result<Vec<Value>, LocalAgentStoreError> {
        if events.is_empty() {
            return Err(LocalAgentStoreError::new(
                "session_event_batch_empty",
                "Session event batch cannot be empty.",
            ));
        }
        let validated_events = events
            .iter()
            .map(|event| validate_new_event(event, false))
            .collect::<Result<Vec<_>, _>>()?;
        let session_id = required_string(&events[0], "sessionId")?;
        if events
            .iter()
            .any(|event| event.get("sessionId").and_then(Value::as_str) != Some(session_id))
        {
            return Err(LocalAgentStoreError::new(
                "session_event_batch_identity_mismatch",
                "All events in an atomic batch must belong to the same session.",
            ));
        }
        let mut connection = self.lock()?;
        // Both journal writes validate existing facts before inserting. Reserve the
        // writer first, so a concurrent index batch cannot deadlock a read upgrade.
        let transaction = connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(sql_error("session_event_transaction_failed"))?;
        let mut committed = Vec::with_capacity(events.len());
        for event in validated_events {
            committed.push(insert_event(&transaction, &self.context_snapshots, event)?);
        }
        self.commit_with_permissions(transaction, &committed, "session_event_commit_failed")?;
        Ok(committed)
    }

    pub(crate) fn first_input_command_id(
        &self,
        session_id: &str,
    ) -> Result<Option<String>, LocalAgentStoreError> {
        validate_id("sessionId", session_id)?;
        self.lock()?
            .query_row(
                "SELECT json_extract(payload_json, '$.commandId') FROM session_events
             WHERE session_id=?1 AND event_type='input.accepted' ORDER BY sequence LIMIT 1",
                params![session_id],
                |row| row.get(0),
            )
            .optional()
            .map_err(sql_error("session_read_failed"))
    }

    /// Project journal fields only. Agent relationship semantics belong to Session.
    pub(crate) fn read_command(
        &self,
        session_id: &str,
        command_id: &str,
    ) -> Result<Option<Value>, LocalAgentStoreError> {
        validate_id("sessionId", session_id)?;
        validate_id("commandId", command_id)?;
        let connection = self.lock()?;
        connection
            .query_row(
                "SELECT command_json, reply_json FROM session_commands
                 WHERE session_id=?1 AND command_id=?2",
                params![session_id, command_id],
                |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
            )
            .optional()
            .map_err(sql_error("session_command_read_failed"))?
            .map(|(command, reply)| {
                Ok(json!({
                    "command": decode_json(&command, "session_command_corrupt")?,
                    "reply": decode_json(&reply, "session_command_reply_corrupt")?,
                }))
            })
            .transpose()
    }

    #[cfg(test)]
    pub(crate) fn commit_command(&self, input: &Value) -> Result<Value, LocalAgentStoreError> {
        Ok(self.commit_command_with_events(input)?["reply"].clone())
    }

    pub(crate) fn commit_command_with_events(
        &self,
        input: &Value,
    ) -> Result<Value, LocalAgentStoreError> {
        let object = exact_object(input, &["command", "events", "reply"], &[])?;
        let command = object.get("command").expect("required command");
        let events = object
            .get("events")
            .and_then(Value::as_array)
            .ok_or_else(|| {
                LocalAgentStoreError::new("session_command_invalid", "events must be an array.")
            })?;
        let reply = object.get("reply").expect("required reply");
        validate_command(command)?;
        validate_reply(reply)?;
        let session_id = required_string(command, "sessionId")?;
        let command_id = required_string(command, "commandId")?;
        if required_string(reply, "sessionId")? != session_id
            || required_string(reply, "commandId")? != command_id
            || events
                .iter()
                .any(|event| event.get("sessionId").and_then(Value::as_str) != Some(session_id))
        {
            return Err(LocalAgentStoreError::new(
                "session_command_identity_mismatch",
                "Command, event and reply identities differ.",
            ));
        }
        let mut connection = self.lock()?;
        let transaction = connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(sql_error("session_command_transaction_failed"))?;
        let existing: Option<String> = transaction
            .query_row(
                "SELECT command_json FROM session_commands WHERE session_id=?1 AND command_id=?2",
                params![session_id, command_id],
                |row| row.get(0),
            )
            .optional()
            .map_err(sql_error("session_command_read_failed"))?;
        if existing.is_some() {
            return Err(LocalAgentStoreError::new(
                "session_command_already_recorded",
                "commandId already committed.",
            ));
        }
        let mut committed = Vec::with_capacity(events.len());
        for event in events {
            committed.push(insert_event(
                &transaction,
                &self.context_snapshots,
                validate_new_event(event, false)?,
            )?);
        }
        let revision: i64 = transaction
            .query_row(
                "SELECT COALESCE(MAX(sequence), 0) FROM session_events WHERE session_id=?1",
                params![session_id],
                |row| row.get(0),
            )
            .map_err(sql_error("session_command_revision_failed"))?;
        let mut admitted = reply.clone();
        admitted["revision"] = json!(revision);
        transaction
            .execute(
                "INSERT INTO session_commands(
                     session_id, command_id, command_json, reply_json,
                     committed_revision, committed_at
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![
                    session_id,
                    command_id,
                    encode_json(command, "session_command_encode_failed")?,
                    encode_json(&admitted, "session_command_reply_encode_failed")?,
                    revision,
                    crate::now_text(),
                ],
            )
            .map_err(sql_error("session_command_append_failed"))?;
        self.commit_with_permissions(transaction, &committed, "session_command_commit_failed")?;
        Ok(json!({"reply": admitted, "events": committed}))
    }

    pub(crate) fn run_provider_runtime(
        &self,
        session_id: &str,
        run_id: &str,
        purpose: &str,
    ) -> Result<RunProviderRuntime, LocalAgentStoreError> {
        validate_id("sessionId", session_id)?;
        validate_id("runId", run_id)?;
        let connection = self.lock()?;
        run_provider_runtime_from_connection(&connection, session_id, run_id, purpose)
    }

    pub(crate) fn run_is_settled(
        &self,
        session_id: &str,
        run_id: &str,
    ) -> Result<bool, LocalAgentStoreError> {
        validate_id("sessionId", session_id)?;
        validate_id("runId", run_id)?;
        Ok(self
            .permission_model()?
            .authorities
            .settled(session_id, run_id))
    }

    fn lock(&self) -> Result<std::sync::MutexGuard<'_, Connection>, LocalAgentStoreError> {
        self.reader.lock()
    }
}

fn retain_authorities(authorities: &mut Vec<Value>, model: &KernelPermissionModel) {
    authorities.retain(|authority| {
        !model.revoked(
            authority["sessionId"].as_str().unwrap_or(""),
            authority["authorityId"].as_str().unwrap_or(""),
        )
    });
}
fn delegated_authorities(
    model: &KernelPermissionModel,
    session_id: &str,
    run_id: &str,
) -> Result<Vec<Value>, LocalAgentStoreError> {
    let mut authorities = model.authorities.delegated(session_id, run_id)?;
    retain_authorities(&mut authorities, model);
    Ok(authorities)
}

/// Explicit Session deletion is the sole lifecycle operation that removes
/// retained Kernel records. Both databases use rollback journals, so the
/// Session archive and its ToolRecords are removed in one SQLite transaction
/// spanning the attached owner databases.
pub(crate) fn delete_session_archive(
    session_store_path: &Path,
    tool_record_store_path: &Path,
    session_id: &str,
    resources: &[UnconfirmedResource],
) -> Result<usize, LocalAgentStoreError> {
    validate_id("sessionId", session_id)?;
    if session_store_path == tool_record_store_path {
        return Err(LocalAgentStoreError::new(
            "session_archive_store_identity_invalid",
            "Session store and tool record store require different paths.",
        ));
    }
    let tool_store_path = tool_record_store_path.to_str().ok_or_else(|| {
        LocalAgentStoreError::new(
            "session_archive_store_path_invalid",
            "Tool record store path is not valid UTF-8.",
        )
    })?;
    let mut connection = Connection::open(session_store_path).map_err(sql_open_error)?;
    connection
        .busy_timeout(std::time::Duration::from_secs(5))
        .map_err(sql_error("session_archive_busy_timeout_failed"))?;
    connection
        .execute_batch("PRAGMA foreign_keys = ON; PRAGMA synchronous = FULL;")
        .map_err(sql_error("session_archive_pragma_failed"))?;
    connection
        .execute(
            "ATTACH DATABASE ?1 AS tool_archive",
            params![tool_store_path],
        )
        .map_err(sql_error("session_archive_tool_store_attach_failed"))?;
    let tool_table_present: bool = connection
        .query_row(
            "SELECT EXISTS(
                 SELECT 1 FROM tool_archive.sqlite_schema
                 WHERE type='table' AND name='tool_records'
             )",
            [],
            |row| row.get(0),
        )
        .map_err(sql_error("session_archive_tool_store_verify_failed"))?;
    if !tool_table_present {
        return Err(LocalAgentStoreError::new(
            "session_archive_tool_store_incomplete",
            "Tool record store lacks the tool_records table.",
        ));
    }

    let transaction = connection
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(sql_error("session_archive_delete_transaction_failed"))?;
    for resource in resources {
        resource.preserve(&transaction, session_id)?;
    }
    let tool_record_count = transaction
        .execute(
            "DELETE FROM tool_archive.tool_records WHERE session_id=?1",
            params![session_id],
        )
        .map_err(sql_error("session_archive_tool_records_delete_failed"))?;
    let session_count = transaction
        .execute(
            "DELETE FROM main.sessions WHERE session_id=?1",
            params![session_id],
        )
        .map_err(sql_error("session_delete_failed"))?;
    if session_count == 0 {
        return Err(LocalAgentStoreError::new(
            "session_not_found",
            "Session not found.",
        ));
    }
    transaction
        .commit()
        .map_err(sql_error("session_archive_delete_commit_failed"))?;
    Ok(tool_record_count)
}

fn required_positive_revision(value: &Value, field: &str) -> Result<u64, LocalAgentStoreError> {
    let revision = required_u64(value, field)?;
    if revision == 0 {
        return Err(LocalAgentStoreError::new(
            "session_event_invalid",
            format!("{field} must be a positive integer."),
        ));
    }
    Ok(revision)
}

fn run_provider_runtime_from_connection(
    connection: &Connection,
    session_id: &str,
    run_id: &str,
    purpose: &str,
) -> Result<RunProviderRuntime, LocalAgentStoreError> {
    let mut statement = connection
        .prepare(
            "SELECT payload_json FROM session_events
             WHERE session_id=?1 AND run_id=?2 AND event_type='run.started'
             ORDER BY sequence ASC",
        )
        .map_err(sql_error("session_run_runtime_snapshot_read_failed"))?;
    let mut rows = statement
        .query(params![session_id, run_id])
        .map_err(sql_error("session_run_runtime_snapshot_read_failed"))?;
    let encoded = rows
        .next()
        .map_err(sql_error("session_run_runtime_snapshot_read_failed"))?
        .ok_or_else(|| {
            LocalAgentStoreError::new(
                "session_run_runtime_snapshot_missing",
                "run.started lacks a frozen provider runtime snapshot.",
            )
        })?
        .get::<_, String>(0)
        .map_err(sql_error("session_run_runtime_snapshot_read_failed"))?;
    if rows
        .next()
        .map_err(sql_error("session_run_runtime_snapshot_read_failed"))?
        .is_some()
    {
        return Err(LocalAgentStoreError::new(
            "session_run_runtime_snapshot_ambiguous",
            "Multiple run.started runtime snapshots for one run.",
        ));
    }
    let payload = decode_json(&encoded, "session_run_runtime_snapshot_corrupt")?;
    let runtime_snapshot = payload.get("runtimeSnapshot").ok_or_else(|| {
        LocalAgentStoreError::new(
            "session_run_runtime_snapshot_corrupt",
            "run.started lacks runtimeSnapshot.",
        )
    })?;
    let provider = validate_run_runtime_snapshot(runtime_snapshot)?;
    if purpose == "approvalReview" {
        if let Some(error) = runtime_snapshot.get("approvalReviewerError") {
            return Err(LocalAgentStoreError::new(
                "approval_reviewer_prepare_failed",
                required_string(error, "message")?,
            ));
        }
        if let Some(reviewer) = runtime_snapshot.get("approvalReviewer") {
            return validate_provider_runtime_snapshot(reviewer);
        }
    }
    Ok(provider)
}

fn validate_local_agent_error(value: &Value) -> Result<(), LocalAgentStoreError> {
    exact_object(value, &["code", "message"], &["diagnostics"])?;
    if value
        .get("diagnostics")
        .is_some_and(|value| !crate::provider_transport::valid_diagnostics(value))
    {
        return Err(LocalAgentStoreError::new(
            "error_diagnostics_invalid",
            "Invalid error diagnostic fields.",
        ));
    }
    let code = required_string(value, "code")?;
    let message = required_string(value, "message")?;
    if code.trim() != code || message.trim().is_empty() || message.contains('\0') {
        return Err(LocalAgentStoreError::new(
            "session_event_invalid",
            "Invalid LocalAgentError code or message.",
        ));
    }
    Ok(())
}

fn validate_input_rejection_error(error: &Value) -> Result<(), LocalAgentStoreError> {
    exact_object(error, &["code", "message", "issues"], &[])?;
    required_string(error, "code")?;
    required_string(error, "message")?;
    let issues = error["issues"]
        .as_array()
        .filter(|issues| !issues.is_empty())
        .ok_or_else(|| {
            LocalAgentStoreError::new(
                "tool_rejection_invalid",
                "Rejected tool arguments require field diagnostics.",
            )
        })?;
    for issue in issues {
        exact_object(issue, &["path", "rule", "message"], &["expected"])?;
        for field in ["path", "rule", "message"] {
            required_string(issue, field)?;
        }
    }
    Ok(())
}

fn validate_run_settlement(value: &Value) -> Result<(), LocalAgentStoreError> {
    match required_string(value, "outcome")? {
        "completed" => {
            exact_object(value, &["outcome", "finalMessageId"], &[])?;
            validate_id("finalMessageId", required_string(value, "finalMessageId")?)?;
        }
        "failed" | "indeterminate" => {
            exact_object(value, &["outcome", "error"], &[])?;
            validate_local_agent_error(value.get("error").expect("validated error"))?;
        }
        "cancelled" => {
            exact_object(value, &["outcome"], &["reassess"])?;
            if value.get("reassess").is_some_and(|flag| flag != true) {
                return Err(LocalAgentStoreError::new(
                    "session_event_invalid",
                    "When present, reassess must be true.",
                ));
            }
        }
        _ => {
            return Err(LocalAgentStoreError::new(
                "session_event_invalid",
                "Invalid run settlement outcome.",
            ))
        }
    }
    Ok(())
}

fn validate_unique_ids(value: &Value, field: &str) -> Result<(), LocalAgentStoreError> {
    let values = value.get(field).and_then(Value::as_array).ok_or_else(|| {
        LocalAgentStoreError::new(
            "session_event_invalid",
            format!("{field} must be an array."),
        )
    })?;
    let mut seen = std::collections::HashSet::with_capacity(values.len());
    for candidate in values {
        let identity = candidate.as_str().ok_or_else(|| {
            LocalAgentStoreError::new(
                "session_event_invalid",
                format!("{field} must contain only IDs."),
            )
        })?;
        validate_runtime_identity(field, identity)?;
        if !seen.insert(identity) {
            return Err(LocalAgentStoreError::new(
                "session_event_invalid",
                format!("Duplicate entries in {field}."),
            ));
        }
    }
    Ok(())
}

fn exact_object<'a>(
    value: &'a Value,
    required: &[&str],
    optional: &[&str],
) -> Result<&'a Map<String, Value>, LocalAgentStoreError> {
    let object = value.as_object().ok_or_else(|| {
        LocalAgentStoreError::new(
            "local_agent_message_invalid",
            "Message must be a JSON object.",
        )
    })?;
    if required.iter().any(|key| !object.contains_key(*key))
        || object
            .keys()
            .any(|key| !required.contains(&key.as_str()) && !optional.contains(&key.as_str()))
    {
        return Err(LocalAgentStoreError::new(
            "local_agent_message_shape_invalid",
            "Missing or undeclared message fields.",
        ));
    }
    Ok(object)
}

fn strip_null_object_fields(mut value: Value) -> Value {
    if let Some(object) = value.as_object_mut() {
        object.retain(|_, value| !value.is_null());
        if let Some(payload) = object.get_mut("payload").and_then(Value::as_object_mut) {
            payload.retain(|_, value| !value.is_null());
        }
    }
    value
}

// Event admission checks event kinds separately from the journal field check.
fn verify_session_store(connection: &Connection) -> Result<(), LocalAgentStoreError> {
    // Probe the fields actually consumed by the journal. Neither SQL formatting,
    // additional columns nor a historical user_version imply incompatibility.
    for (table, columns) in [
        (
            "sessions",
            "session_id,display_title,initial_profile_id,created_at",
        ),
        (
            "session_workspace_bindings",
            "session_id,position,workspace_id,display_name",
        ),
        (
            "session_events",
            "session_id,sequence,event_id,event_type,run_id,call_id,payload_json,occurred_at",
        ),
        (
            "session_commands",
            "session_id,command_id,command_json,reply_json,committed_revision,committed_at",
        ),
    ] {
        connection
            .prepare(&format!("SELECT {columns} FROM {table} LIMIT 0"))
            .map_err(|error| {
                LocalAgentStoreError::new(
                    "session_store_schema_incomplete",
                    format!("Session store cannot read required fields of {table}: {error}"),
                )
            })?;
    }
    Ok(())
}

fn sqlite_is_empty(connection: &Connection) -> Result<bool, LocalAgentStoreError> {
    connection
        .query_row(
            "SELECT NOT EXISTS(SELECT 1 FROM sqlite_schema WHERE name NOT LIKE 'sqlite_%')",
            [],
            |row| row.get(0),
        )
        .map_err(sql_error("session_store_empty_check_failed"))
}

fn required_string<'a>(value: &'a Value, field: &str) -> Result<&'a str, LocalAgentStoreError> {
    value
        .get(field)
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| {
            LocalAgentStoreError::new(
                "local_agent_message_invalid",
                format!("{field} must be a nonempty string."),
            )
        })
}

fn required_u64(value: &Value, field: &str) -> Result<u64, LocalAgentStoreError> {
    value.get(field).and_then(Value::as_u64).ok_or_else(|| {
        LocalAgentStoreError::new(
            "local_agent_message_invalid",
            format!("{field} must be a nonnegative integer."),
        )
    })
}

fn validate_display_title(value: &str) -> Result<(), LocalAgentStoreError> {
    if value.is_empty() || value.chars().count() > 120 || value.chars().any(char::is_control) {
        return Err(LocalAgentStoreError::new(
            "local_agent_display_invalid",
            "Display name must contain 1 to 120 printable characters.",
        ));
    }
    Ok(())
}

fn validate_id(field: &str, value: &str) -> Result<(), LocalAgentStoreError> {
    let bounded_name = matches!(
        field,
        "canonicalName" | "wireName" | "windowLabel" | "toolName" | "toolPromptCanonicalName"
    );
    if !achbit_kernel_abi::valid_session_identity(value) || (bounded_name && value.len() > 128) {
        return Err(LocalAgentStoreError::new(
            "local_agent_identity_invalid",
            format!("Invalid identifier in {field}."),
        ));
    }
    Ok(())
}

fn random_id(prefix: &str) -> Result<String, LocalAgentStoreError> {
    let mut entropy = [0u8; 16];
    getrandom::fill(&mut entropy).map_err(|_| {
        LocalAgentStoreError::new(
            "local_agent_entropy_failed",
            "Cannot generate local event ID.",
        )
    })?;
    let mut value = String::with_capacity(prefix.len() + 1 + entropy.len() * 2);
    value.push_str(prefix);
    value.push(':');
    for byte in entropy {
        use std::fmt::Write as _;
        write!(&mut value, "{byte:02x}").expect("writing to String cannot fail");
    }
    Ok(value)
}

fn encode_json(value: &Value, code: &'static str) -> Result<String, LocalAgentStoreError> {
    serde_json::to_string(value)
        .map_err(|error| LocalAgentStoreError::new(code, format!("JSON encoding failed: {error}")))
}

fn decode_json(encoded: &str, code: &'static str) -> Result<Value, LocalAgentStoreError> {
    serde_json::from_str(encoded)
        .map_err(|error| LocalAgentStoreError::new(code, format!("JSON decoding failed: {error}")))
}

fn sql_open_error(error: rusqlite::Error) -> LocalAgentStoreError {
    LocalAgentStoreError::new(
        "session_store_open_failed",
        format!("Cannot open session store: {error}"),
    )
}

fn sql_error(code: &'static str) -> impl FnOnce(rusqlite::Error) -> LocalAgentStoreError {
    move |error| LocalAgentStoreError::new(code, error.to_string())
}

#[cfg(test)]
mod tests;

fn validate_session_timing(value: &Value, run: bool) -> Result<(), LocalAgentStoreError> {
    if run {
        exact_object(
            value,
            &["clockDomain", "acceptedAt", "coverage"],
            &[
                "startedAt",
                "firstResponseAt",
                "firstResponseKind",
                "firstResponseMs",
                "firstTextAt",
                "firstTextMs",
                "settledAt",
                "totalMs",
                "responseElapsedMs",
            ],
        )?;
        required_string(value, "acceptedAt")?;
        if !matches!(value["coverage"].as_str(), Some("complete" | "partial")) {
            return Err(LocalAgentStoreError::new(
                "run_timing_invalid",
                "Invalid timing coverage.",
            ));
        }
    } else {
        exact_object(
            value,
            &["clockDomain", "startedAt"],
            &[
                "completedAt",
                "durationMs",
                "firstContentAt",
                "firstContentMs",
                "firstContentKind",
                "firstTextAt",
                "firstTextMs",
                "textSegments",
            ],
        )?;
    }
    if let Some(segments) = value.get("textSegments") {
        let segments = segments.as_array().ok_or_else(|| {
            LocalAgentStoreError::new(
                "provider_timing_invalid",
                "Text segment timings must be an array.",
            )
        })?;
        for segment in segments {
            exact_object(
                segment,
                &["outputItemId", "startedAt", "characters"],
                &["outputIndex", "endedAt", "durationMs", "outcome"],
            )?;
            required_string(segment, "outputItemId")?;
            required_string(segment, "startedAt")?;
            if !segment["characters"].is_u64()
                || segment
                    .get("outputIndex")
                    .is_some_and(|value| !value.is_u64())
                || segment
                    .get("durationMs")
                    .is_some_and(|value| !value.as_f64().is_some_and(|n| n.is_finite() && n >= 0.0))
                || segment.get("outcome").is_some_and(|value| {
                    !matches!(value.as_str(), Some("completed" | "interrupted"))
                })
            {
                return Err(LocalAgentStoreError::new(
                    "provider_timing_invalid",
                    "Invalid text segment timing fields.",
                ));
            }
            if segment.get("endedAt").is_some() {
                required_string(segment, "endedAt")?;
            }
        }
    }
    required_string(value, "clockDomain")?;
    if !run || value.get("startedAt").is_some() {
        required_string(value, "startedAt")?;
    }
    for field in [
        "firstResponseAt",
        "firstTextAt",
        "settledAt",
        "completedAt",
        "firstContentAt",
    ] {
        if value.get(field).is_some() {
            required_string(value, field)?;
        }
    }
    for field in [
        "firstResponseMs",
        "firstTextMs",
        "totalMs",
        "responseElapsedMs",
        "durationMs",
        "firstContentMs",
    ] {
        if let Some(number) = value.get(field) {
            if !number.as_f64().is_some_and(|v| v.is_finite() && v >= 0.0) {
                return Err(LocalAgentStoreError::new(
                    "session_timing_invalid",
                    "Duration must be finite and nonnegative.",
                ));
            }
        }
    }
    if value.get("firstResponseKind").is_some()
        && !matches!(value["firstResponseKind"].as_str(), Some("text" | "tool"))
        || value.get("firstContentKind").is_some()
            && !matches!(
                value["firstContentKind"].as_str(),
                Some("text" | "tool" | "reasoning")
            )
    {
        return Err(LocalAgentStoreError::new(
            "session_timing_invalid",
            "Invalid timing response type.",
        ));
    }
    Ok(())
}
