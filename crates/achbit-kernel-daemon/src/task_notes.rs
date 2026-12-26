//! Optional, source-linked notes. This never participates in prompt assembly.
#[cfg(test)]
mod tests;
use crate::conversation_catalog::catalog_connection;
use crate::prelude::*;
use crate::{ApiResponse, AppState, HostState, ReadyState, ResolvedLlmProfile};
use rusqlite::{params, Connection, OptionalExtension};
use sha2::{Digest, Sha256};
use std::path::Path;

pub(crate) const SCHEMA: &str = include_str!("../../../contracts/agent-runtime/task-notes.sql");

#[derive(Clone, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Selection {
    profile_id: String,
    model: String,
    connection_id: String,
    route: String,
}

fn selection(id: &str, profile: &ResolvedLlmProfile) -> Selection {
    let route = json!([
        profile.connection.adapter_id,
        profile.connection.base_url,
        profile.base_url,
        profile.account_id,
        profile.connection.credential_ref,
        profile.kind
    ]);
    Selection {
        profile_id: id.to_owned(),
        model: profile.model.clone(),
        connection_id: profile.connection.id.clone(),
        route: format!("{:x}", Sha256::digest(route.to_string().as_bytes())),
    }
}

#[derive(Deserialize)]
#[serde(
    tag = "action",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub(crate) enum Action {
    Status {
        before: Option<NoteCursor>,
    },
    Configure {
        enabled: bool,
        selection: Option<Selection>,
    },
    Forget {
        session_id: String,
        run_id: String,
    },
}

fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}

fn catalog(state: &HostState) -> PathBuf {
    state
        .gui
        .lock()
        .expect("gui state")
        .paths
        .catalog_store_path
        .clone()
}
fn sources(path: &Path) -> Result<Connection, String> {
    let db = catalog_connection(path)?;
    let journal = path.with_file_name("session.sqlite3");
    if !journal.is_file() {
        return Err("session_store_unavailable".into());
    }
    db.execute(
        "ATTACH DATABASE ?1 AS journal",
        [journal.to_string_lossy().as_ref()],
    )
    .map_err(err)?;
    Ok(db)
}

// Revisions retain the original journal. Never return a note whose source was replaced,
// even before the asynchronous indexer or the next maintenance pass runs.
const VALID: &str =
    "EXISTS(SELECT 1 FROM journal.history_locations h WHERE h.session_id=n.session_id
  AND h.sequence=n.first_seq AND h.message_id=n.message_id AND h.run_id=n.run_id)
  AND NOT EXISTS(SELECT 1 FROM journal.session_events e WHERE e.session_id=n.session_id
  AND e.sequence>n.last_seq AND e.event_type='conversation.revised'
  AND json_extract(e.payload_json,'$.fromSequence')<=n.last_seq
  AND json_extract(e.payload_json,'$.throughSequence')>=n.first_seq)
  AND NOT EXISTS(SELECT 1 FROM session_family_cleanup WHERE session_id=n.session_id)
  AND NOT EXISTS(SELECT 1 FROM history_disabled_sessions WHERE session_id=n.session_id)
  AND (SELECT enabled FROM history_preferences WHERE singleton=1)=1";

pub(crate) fn lookup(path: &Path, session_id: &str, run_id: &str) -> Option<String> {
    if !crate::history::can_share(path, session_id).ok()? {
        return None;
    }
    sources(path).ok()?.query_row(&format!("SELECT body FROM task_notes n WHERE session_id=?1 AND run_id=?2 AND body IS NOT NULL AND {VALID}"),
        params![session_id,run_id],|r|r.get(0)).ok()
}

// Count distinct user-initiated main runs, not physical request retries, auxiliary calls or branch copies.
fn popular(db: &Connection, path: &Path) -> Result<HashMap<(String, String, String), i64>, String> {
    let file = path.with_file_name("provider-usage.sqlite3");
    if !file.is_file() {
        return Ok(HashMap::new());
    }
    db.execute(
        "ATTACH DATABASE ?1 AS usage",
        [file.to_string_lossy().as_ref()],
    )
    .map_err(err)?;
    let mut stmt = db
        .prepare(
            "SELECT json_extract(u.record,'$.profileId'),u.connection_id,u.model,
      count(DISTINCT json_array(u.session_id,json_extract(u.record,'$.runId')))
      FROM usage.provider_usage u JOIN session_catalog s ON u.session_id=s.session_id
      WHERE u.started_at BETWEEN ?1 AND ?2 AND json_extract(u.record,'$.purpose')='agent'
      AND json_type(u.record,'$.profileId')='text'
      AND (SELECT enabled FROM history_preferences WHERE singleton=1)=1
      AND NOT EXISTS(SELECT 1 FROM history_disabled_sessions WHERE session_id=u.session_id)
      AND NOT EXISTS(SELECT 1 FROM session_family_cleanup WHERE session_id=u.session_id)
      AND EXISTS(SELECT 1 FROM journal.history_locations h WHERE h.session_id=u.session_id
        AND h.run_id=json_extract(u.record,'$.runId'))
      GROUP BY 1,2,3",
        )
        .map_err(err)?;
    let now = i64::try_from(crate::model_auth::now_ms()).map_err(err)?;
    let since = now.saturating_sub(30 * 86_400_000);
    let rows = stmt
        .query_map([since, now], |r| {
            Ok(((r.get(0)?, r.get(1)?, r.get(2)?), r.get(3)?))
        })
        .map_err(err)?;
    rows.collect::<rusqlite::Result<_>>().map_err(err)
}

fn resolve(state: &HostState, choice: &Selection) -> Result<ResolvedLlmProfile, String> {
    let gui = state.gui.lock().expect("gui state");
    let profile = crate::resolve_llm_profile(&gui, Some(&choice.profile_id))
        .map_err(|_| "task_note_model_unavailable")?;
    if selection(&choice.profile_id, &profile) != *choice {
        return Err("task_note_route_changed".into());
    }
    Ok(profile)
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct NoteCursor {
    epoch: i64,
    created_at: i64,
    session_id: String,
    run_id: String,
}

fn forget_note(db: &Connection, session: &str, run: &str) -> Result<(), String> {
    // Keep the dismissal so maintenance never pays to recreate this note.
    db.execute(
        "UPDATE task_notes SET body=NULL WHERE session_id=?1 AND run_id=?2",
        params![session, run],
    )
    .map_err(err)?;
    Ok(())
}

fn note_page(
    db: &Connection,
    epoch: i64,
    before: Option<&NoteCursor>,
) -> Result<(Vec<Value>, Option<NoteCursor>), String> {
    const PAGE_SIZE: usize = 100;
    // A permission change invalidates every previously loaded page.
    let before = before.filter(|key| key.epoch == epoch);
    // The last visible key still works if that exact note is forgotten between requests.
    let earlier = if before.is_some() {
        "AND (created_at,session_id,run_id)<(?1,?2,?3)"
    } else {
        ""
    };
    let mut stmt = db
        .prepare(&format!(
            "SELECT created_at,session_id,run_id,message_id,model,body FROM task_notes n
         WHERE body IS NOT NULL {earlier} AND {VALID}
         ORDER BY created_at DESC,session_id DESC,run_id DESC LIMIT {}",
            PAGE_SIZE + 1
        ))
        .map_err(err)?;
    let mut rows = match before {
        Some(key) => stmt.query(params![key.created_at, key.session_id, key.run_id]),
        None => stmt.query([]),
    }
    .map_err(err)?;
    let mut notes = Vec::new();
    let mut last = None;
    while let Some(row) = rows.next().map_err(err)? {
        if notes.len() == PAGE_SIZE {
            return Ok((notes, last));
        }
        let key = NoteCursor {
            epoch,
            created_at: row.get(0).map_err(err)?,
            session_id: row.get(1).map_err(err)?,
            run_id: row.get(2).map_err(err)?,
        };
        notes.push(json!({"createdAt":key.created_at,"sessionId":key.session_id,"runId":key.run_id,
            "messageId":row.get::<_,String>(3).map_err(err)?, "model":row.get::<_,String>(4).map_err(err)?,
            "body":row.get::<_,String>(5).map_err(err)?}));
        last = Some(key);
    }
    Ok((notes, None))
}

fn manage(state: &HostState, action: Action) -> Result<Value, String> {
    let path = catalog(state);
    let db = sources(&path)?;
    let before = match action {
        Action::Status { before } => before,
        Action::Configure {
            enabled,
            selection: choice,
        } => {
            if enabled {
                resolve(state, choice.as_ref().ok_or("task_note_select_model")?)?;
                if !db
                    .query_row(
                        "SELECT enabled FROM history_preferences WHERE singleton=1",
                        [],
                        |r| r.get::<_, bool>(0),
                    )
                    .map_err(err)?
                {
                    return Err("history_disabled".into());
                }
            }
            db.execute("UPDATE task_note_policy SET enabled=?1,selection=CASE WHEN ?1 THEN ?2 ELSE selection END,
              epoch=epoch+1,paused=NULL WHERE singleton=1",params![enabled,choice.map(|item|json!(item).to_string())]).map_err(err)?;
            None
        }
        Action::Forget { session_id, run_id } => {
            forget_note(&db, &session_id, &run_id)?;
            None
        }
    };
    // Read permissions and notes from one catalog snapshot.
    let snapshot = db.unchecked_transaction().map_err(err)?;
    let (enabled, stored, paused, epoch): (bool, Option<String>, Option<String>, i64) = snapshot
        .query_row(
            "SELECT enabled,selection,paused,epoch FROM task_note_policy WHERE singleton=1",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .map_err(err)?;
    let selected = stored
        .map(|v| serde_json::from_str::<Selection>(&v))
        .transpose()
        .map_err(err)?;
    if !projection_ready(&snapshot)? {
        return Ok(
            json!({"epoch":epoch,"enabled":enabled,"selection":selected,"choices":[],"paused":paused,
            "notes":[],"initializing":true}),
        );
    }
    let (notes, next_cursor) = note_page(&snapshot, epoch, before.as_ref())?;
    snapshot.commit().map_err(err)?;
    // Only refresh the model picker on a first page. Ranking rereads a month
    // of usage and is independent of which older summaries are visible.
    if before.is_some_and(|key| key.epoch == epoch) {
        return Ok(json!({"epoch":epoch,"notes":notes,"nextCursor":next_cursor}));
    }
    let ranked = popular(&db, &path)?;
    let mut choices = Vec::new();
    {
        let gui = state.gui.lock().expect("gui state");
        if let Ok(config) = gui.llm_profiles.usable() {
            for p in config["profiles"].as_array().into_iter().flatten() {
                let Some(id) = p["id"].as_str() else {
                    continue;
                };
                let Ok(profile) = crate::resolve_llm_profile(&gui, Some(id)) else {
                    continue;
                };
                let item = selection(id, &profile);
                let count = ranked
                    .get(&(id.into(), item.connection_id.clone(), item.model.clone()))
                    .copied()
                    .unwrap_or_default();
                choices.push((count,config["defaultProfileId"]==id,json!({"selection":item,"connection":profile.connection.name,"name":p["name"],"runs":count})));
            }
        }
    }
    choices.sort_by_key(|(count, default, _)| std::cmp::Reverse((*count, *default)));
    let paused = paused.or_else(|| {
        selected
            .as_ref()
            .filter(|_| enabled)
            .and_then(|s| resolve(state, s).err())
    });
    Ok(
        json!({"epoch":epoch,"enabled":enabled,"selection":selected,"choices":choices.into_iter().map(|(_,_,v)|v).collect::<Vec<_>>(),"paused":paused,"notes":notes,"nextCursor":next_cursor}),
    )
}

pub(crate) async fn control(
    ReadyState(state): ReadyState,
    Json(action): Json<Action>,
) -> Json<ApiResponse> {
    match tokio::task::spawn_blocking(move || manage(&state, action)).await {
        Ok(Ok(value)) => ApiResponse::ok(value),
        Ok(Err(message)) => ApiResponse::error("task_notes_failed", message),
        Err(error) => ApiResponse::error("task_notes_failed", error.to_string()),
    }
}

struct Source {
    epoch: i64,
    choice: Selection,
    session: String,
    run: String,
    message: String,
    first: i64,
    last: i64,
    text: String,
}
fn projection_ready(db: &Connection) -> Result<bool, String> {
    db.query_row(
        "SELECT EXISTS(SELECT 1 FROM journal.sqlite_schema WHERE name='history_locations')",
        [],
        |r| r.get(0),
    )
    .map_err(err)
}

// Keep partial or unfinished conversations out of selection. A historical
// run without a settlement is not evidence that the entire Host is busy.
const READY_SESSIONS: &str = "SELECT session_id FROM journal.history_cursor
    WHERE through_sequence=latest AND session_id NOT IN
        (SELECT session_id FROM journal.history_runs WHERE outcome IS NULL)";

// Authorization can outlive the selection window. Recheck the same settlement
// before dispatch, accepting both epoch milliseconds and ISO timestamps.
const RECENT_SETTLEMENT: &str = "z.event_type='run.settled'
    AND (CASE WHEN length(z.occurred_at)=13 AND z.occurred_at NOT GLOB '*[^0-9]*'
      THEN julianday(CAST(z.occurred_at AS REAL)/1000.0,'unixepoch') ELSE julianday(z.occurred_at) END)
      BETWEEN julianday('now','-30 days') AND julianday('now','-1 minute')";

const EXCERPT_CHARS: i64 = 2400;
// Match Rust's Unicode whitespace check in SQLite. The default trim only
// handles spaces, so a blank prefix could repeatedly win the newest slot.
const WHITESPACE: &str = concat!(
    "\t\n\u{b}\u{c}\r \u{85}\u{a0}\u{1680}",
    "\u{2000}\u{2001}\u{2002}\u{2003}\u{2004}\u{2005}\u{2006}\u{2007}\u{2008}\u{2009}\u{200a}",
    "\u{2028}\u{2029}\u{202f}\u{205f}\u{3000}"
);

fn next_source(path: &Path) -> Result<Option<Source>, String> {
    let db = catalog_connection(path)?;
    let Some((epoch, json)) = db
        .query_row(
            "SELECT epoch,selection FROM task_note_policy WHERE enabled=1 AND paused IS NULL AND
        (SELECT enabled FROM history_preferences WHERE singleton=1)=1",
            [],
            |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)),
        )
        .optional()
        .map_err(err)?
    else {
        return Ok(None);
    };
    let choice = serde_json::from_str::<Selection>(&json).map_err(err)?;
    let db = sources(path)?;
    if !projection_ready(&db)? {
        return Ok(None);
    }
    // A dirty index is transient; only discard a previously generated note on a confirmed revision.
    db.execute("DELETE FROM task_notes AS n WHERE EXISTS(SELECT 1 FROM journal.session_events e
      WHERE e.session_id=n.session_id AND e.sequence>n.last_seq AND e.event_type='conversation.revised'
      AND json_extract(e.payload_json,'$.fromSequence')<=n.last_seq
      AND json_extract(e.payload_json,'$.throughSequence')>=n.first_seq)",[]).map_err(err)?;
    let sql=format!("SELECT h.session_id,h.run_id,h.message_id,h.sequence,z.sequence
      FROM journal.history_locations h JOIN session_catalog s ON s.session_id=h.session_id
      JOIN journal.session_events z ON z.session_id=h.session_id AND z.run_id=h.run_id AND {RECENT_SETTLEMENT}
      WHERE h.run_id IS NOT NULL AND h.session_id IN ({READY_SESSIONS})
        AND EXISTS(SELECT 1 FROM journal.session_events u WHERE u.session_id=h.session_id AND u.sequence=h.sequence
          AND json_type(u.payload_json,'$.branchOrigin') IS NULL AND length(trim(substr(json_extract(u.payload_json,'$.content'),1,?1),?2))>0)
        AND (json_extract(z.payload_json,'$.outcome')<>'completed'
          OR EXISTS(SELECT 1 FROM journal.history_runs r WHERE r.session_id=h.session_id AND r.run_id=h.run_id AND r.failed=1)
          OR EXISTS(SELECT 1 FROM journal.session_events t WHERE t.session_id=h.session_id AND t.run_id=h.run_id
              AND t.sequence BETWEEN h.sequence AND z.sequence AND t.event_type='tool.completed')
          OR EXISTS(SELECT 1 FROM journal.session_events a JOIN journal.session_events c ON c.session_id=a.session_id
              AND c.event_type='conversation.revised' AND c.sequence<a.sequence
              AND json_extract(c.payload_json,'$.commandId')=json_extract(a.payload_json,'$.commandId')
              -- history_locations links each non-branch message to its last
              -- accepted input. Seek once rather than replaying its prefix.
              WHERE a.session_id=h.session_id AND a.event_type='input.accepted'
              AND a.sequence=(SELECT max(i.sequence) FROM journal.session_events i
                  WHERE i.session_id=h.session_id AND i.event_type='input.accepted' AND i.sequence<h.sequence)
              AND json_extract(a.payload_json,'$.messageId')=h.message_id))
        AND NOT EXISTS(SELECT 1 FROM session_family_cleanup WHERE session_id=h.session_id)
        AND NOT EXISTS(SELECT 1 FROM history_disabled_sessions WHERE session_id=h.session_id)
        AND NOT EXISTS(SELECT 1 FROM task_notes n WHERE n.session_id=h.session_id AND n.run_id=h.run_id)
        AND NOT EXISTS(SELECT 1 FROM journal.session_events x WHERE x.session_id=h.session_id AND x.sequence>z.sequence AND x.event_type='conversation.revised'
          AND json_extract(x.payload_json,'$.fromSequence')<=z.sequence AND json_extract(x.payload_json,'$.throughSequence')>=h.sequence)
      ORDER BY z.occurred_at DESC,h.sequence LIMIT 1");
    let Some((session, run, message, first, last)) = db
        .query_row(&sql, params![EXCERPT_CHARS, WHITESPACE], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, i64>(3)?,
                r.get::<_, i64>(4)?,
            ))
        })
        .optional()
        .map_err(err)?
    else {
        return Ok(None);
    };
    if !crate::history::can_share(path, &session)? {
        return Ok(None);
    }
    // Include only visible excerpts and compact outcome metadata. Raw tool arguments,
    // execution output, internal provider messages and earlier notes stay out of this request.
    // The index already verified the opening request. A user message inside
    // the run must independently match the input accepted by this Session.
    let request = crate::history::user_request_sql("e");
    let public_message = crate::history::PUBLIC_MESSAGE_SQL;
    let mut stmt=db.prepare(&format!("SELECT e.event_type,substr(json_extract(e.payload_json,'$.role'),1,16),
      CASE e.event_type
        WHEN 'message.committed' THEN substr(json_extract(e.payload_json,'$.content'),1,?5)
        WHEN 'tool.completed' THEN json_array(json_extract(e.payload_json,'$.record.toolName'),
          json_extract(e.payload_json,'$.record.outcome'),json_extract(e.payload_json,'$.record.error.code'))
        ELSE coalesce(json_extract(e.payload_json,'$.outcome'),json_extract(e.payload_json,'$.error.code')) END
      FROM journal.session_events e WHERE e.session_id=?1 AND e.sequence BETWEEN ?2 AND ?3 AND (e.run_id=?4 OR e.sequence=?2)
      AND (e.event_type IN ('run.failure.recorded','run.runtime.release_failed','run.settled','tool.completed')
        OR (e.event_type='message.committed'
          AND (json_extract(e.payload_json,'$.role')='assistant'
            OR (json_extract(e.payload_json,'$.role')='user'
              AND json_type(e.payload_json,'$.branchOrigin') IS NULL
              AND ((e.sequence=?2 AND e.run_id IS NULL) OR ({request}))))
          AND {public_message}))
      ORDER BY e.sequence LIMIT 32")).map_err(err)?;
    let evidence = stmt
        .query_map(params![session, first, last, run, EXCERPT_CHARS], |r| {
            Ok(json!([
                r.get::<_, String>(0)?,
                r.get::<_, Option<String>>(1)?,
                r.get::<_, Option<String>>(2)?
            ]))
        })
        .map_err(err)?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(err)?;
    if !evidence
        .iter()
        .any(|v| v[1] == "user" && v[2].as_str().is_some_and(|v| !v.trim().is_empty()))
    {
        return Ok(None);
    }
    let text = json!(evidence).to_string().chars().take(12000).collect();
    Ok(Some(Source {
        epoch,
        choice,
        session,
        run,
        message,
        first,
        last,
        text,
    }))
}

// Require the same consent, source and policy again at both boundaries.
// New activity defers dispatch, but cannot discard an already-paid result.
fn source_validity(for_dispatch: bool) -> String {
    let dispatch_guard = if for_dispatch {
        format!(" AND n.session_id IN ({READY_SESSIONS})
          AND EXISTS(SELECT 1 FROM journal.session_events z WHERE z.session_id=n.session_id
            AND z.sequence=n.last_seq AND z.run_id=n.run_id AND {RECENT_SETTLEMENT})
          AND NOT EXISTS(SELECT 1 FROM task_notes t WHERE t.session_id=n.session_id AND t.run_id=n.run_id)")
    } else {
        String::new()
    };
    format!("SELECT EXISTS(SELECT 1 FROM (SELECT ?1 AS session_id,?2 AS message_id,?3 AS run_id,?4 AS first_seq,?5 AS last_seq) n
      JOIN task_note_policy p ON p.epoch=?6 AND p.enabled AND p.paused IS NULL
      JOIN session_catalog s ON s.session_id=n.session_id
      WHERE {VALID}{dispatch_guard})")
}

fn can_send(path: &Path, source: &Source) -> Result<bool, String> {
    sources(path)?
        .query_row(
            &source_validity(true),
            params![
                source.session,
                source.message,
                source.run,
                source.first,
                source.last,
                source.epoch
            ],
            |row| row.get(0),
        )
        .map_err(err)
}

fn commit(path: &Path, source: &Source, outcome: Result<&str, &str>) -> Result<bool, String> {
    let db = sources(path)?;
    let source_sql = source_validity(false);
    match outcome {
        Ok("") => Ok(false),
        Ok(text)=>db.execute(&format!("INSERT OR IGNORE INTO task_notes(session_id,message_id,run_id,first_seq,last_seq,created_at,model,body)
          SELECT ?1,?2,?3,?4,?5,?7,?8,?9 WHERE ({source_sql})"),
          params![source.session,source.message,source.run,source.first,source.last,source.epoch,i64::try_from(crate::model_auth::now_ms()).map_err(err)?,source.choice.model,text]).map(|n|n==1).map_err(err),
        Err(code)=>db.execute(&format!("UPDATE task_note_policy SET paused=?7 WHERE ({source_sql})"),
          params![source.session,source.message,source.run,source.first,source.last,source.epoch,code]).map(|n|n==1).map_err(err),
    }
}

async fn authorize(state: &AppState, source: &Source) -> Result<ResolvedLlmProfile, String> {
    let mut profile = resolve(state, &source.choice)?;
    crate::model_auth::authorize(state, &mut profile)
        .await
        .map_err(|_| "task_note_auth_failed")?;
    Ok(profile)
}

async fn summarize(
    state: &AppState,
    source: &Source,
    profile: ResolvedLlmProfile,
) -> Result<String, String> {
    resolve(state, &source.choice)?;
    let request_id = crate::new_runtime_ref("task-note")?;
    let mut usage = state.model_usage.begin(
        &profile,
        &json!({"purpose":"taskNote","requestId":request_id,
        "profileId":source.choice.profile_id,"sessionId":source.session,"runId":source.run}),
    )?;
    crate::llm_transport::generate_auxiliary_text(
        &state.local_agent.provider_transport.client,
        &profile,
        &source.session,
        &request_id,
        &source.text,
        &mut usage,
        true,
    )
    .await
    .map_err(|e| e.code.into())
}

// Older Session services report only ownership. Keep their stricter idle
// check when they cannot distinguish a passive wait from execution.
fn session_busy(activity: &Value) -> Result<bool, String> {
    let active = activity["active"]
        .as_bool()
        .ok_or("invalid Session activity")?;
    match activity.get("executing") {
        None => Ok(active),
        Some(value) => value
            .as_bool()
            .ok_or_else(|| "invalid Session execution state".into()),
    }
}

async fn busy(state: &AppState) -> Result<bool, String> {
    let session = state.session_service.clone();
    let activity = tokio::task::spawn_blocking(move || {
        session.request("activity", json!({"includeExecution":true}))
    })
    .await
    .map_err(err)?
    .map_err(|e| format!("{}: {}", e.code, e.message))?;
    if session_busy(&activity)? {
        return Ok(true);
    }
    // A managed tool can still be running while its Session waits for input.
    state
        .local_agent
        .kernel
        .has_active_work()
        .map_err(|e| format!("{}: {}", e.code, e.message))
}

async fn run_once(host: &HostState) -> Result<(), String> {
    let Ok(services) = host.execution.admit(false) else {
        return Ok(());
    };
    let path = catalog(host);
    let candidate_path = path.clone();
    let Some(source) = tokio::task::spawn_blocking(move || next_source(&candidate_path))
        .await
        .map_err(err)??
    else {
        return Ok(());
    };
    // Probe only for a genuinely eligible candidate. An unavailable activity
    // reading defers the minute without charging or pausing the policy.
    let state = AppState {
        host: host.clone(),
        session_service: services.session_service,
        local_agent: services.local_agent,
    };
    if busy(&state).await? {
        return Ok(());
    }
    let profile = match authorize(&state, &source).await {
        Ok(profile) => profile,
        Err(error) => return publish(path, source, Err(error)).await,
    };
    // Authorizing a model may have waited for a refresh. Probe activity again,
    // then validate the source and route just before sending the excerpts.
    if busy(&state).await? {
        return Ok(());
    }
    let (source, path, ready) = tokio::task::spawn_blocking(move || {
        let ready = can_send(&path, &source);
        (source, path, ready)
    })
    .await
    .map_err(err)?;
    if !ready? || host.execution.admit_read().is_err() {
        return Ok(());
    }
    let result = summarize(&state, &source, profile).await;
    publish(path, source, result).await
}

async fn publish(
    path: PathBuf,
    source: Source,
    result: Result<String, String>,
) -> Result<(), String> {
    tokio::task::spawn_blocking(move || {
        commit(&path, &source, result.as_deref().map_err(String::as_str))
    })
    .await
    .map_err(err)??;
    Ok(())
}

pub(crate) async fn worker(host: HostState) {
    loop {
        tokio::time::sleep(Duration::from_secs(60)).await;
        if let Err(error) = run_once(&host).await {
            eprintln!("[task-notes] maintenance deferred: {error}");
        }
    }
}
