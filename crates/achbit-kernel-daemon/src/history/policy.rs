use super::*;

pub(crate) fn can_share(catalog: &Path, session_id: &str) -> std::result::Result<bool, String> {
    let db = crate::conversation_catalog::catalog_connection(catalog)?;
    db.query_row(
        "SELECT EXISTS(SELECT 1 FROM session_catalog c JOIN history_preferences p ON p.singleton=1
           LEFT JOIN history_disabled_sessions d USING(session_id)
           LEFT JOIN session_family_cleanup x USING(session_id)
           WHERE c.session_id=?1 AND p.enabled=1 AND d.session_id IS NULL AND x.session_id IS NULL)",
        [session_id], |r|r.get(0)).map_err(|error|error.to_string())
}

pub(super) fn visible(db: &Connection, target: &str) -> Result<()> {
    live(db, target, true)
}

// Managed agents and direct Session clients need not have a desktop catalog
// row. Preserve their own and descendant-resource reads, still blocking deletion.
fn live(db: &Connection, target: &str, catalog_required: bool) -> Result<()> {
    let ok: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM session_events e
          LEFT JOIN directory.session_catalog s ON s.session_id=e.session_id
          LEFT JOIN directory.session_family_cleanup x ON x.session_id=e.session_id
          WHERE e.session_id=?1 AND e.sequence=1 AND x.session_id IS NULL
            AND e.event_type='session.created' AND (NOT ?2 OR s.session_id IS NOT NULL))",
        params![target, catalog_required],
        |r| r.get(0),
    )?;
    if !ok {
        return Err(denied());
    }
    Ok(())
}

pub(super) fn configure(db: &Connection, q: &Value) -> Result<()> {
    let enabled = q["enabled"]
        .as_bool()
        .ok_or_else(|| invalid("enabled must be a boolean."))?;
    let tx = rusqlite::Transaction::new_unchecked(db, rusqlite::TransactionBehavior::Immediate)?;
    if q.get("sessionId").is_some() {
        let target = id(q, "sessionId")?;
        visible(&tx, target)?;
        if enabled {
            tx.execute(
                "DELETE FROM directory.history_disabled_sessions WHERE session_id=?1",
                [target],
            )?;
        } else {
            tx.execute(
                "INSERT OR IGNORE INTO directory.history_disabled_sessions(session_id) VALUES(?1)",
                [target],
            )?;
        }
    } else {
        tx.execute(
            "UPDATE directory.history_preferences SET enabled=?1 WHERE singleton=1",
            [enabled],
        )?;
    }
    tx.commit()?;
    Ok(())
}

pub(super) fn indexing(db: &Connection) -> Result<bool> {
    Ok(db.query_row(
        "SELECT EXISTS(SELECT 1 FROM history_cursor WHERE through_sequence<latest)",
        [],
        |r| r.get(0),
    )?)
}
pub(super) fn settings(db: &Connection) -> Result<Value> {
    let enabled: bool = db.query_row(
        "SELECT enabled FROM directory.history_preferences WHERE singleton=1",
        [],
        |r| r.get(0),
    )?;
    let disabled = db
        .prepare("SELECT session_id FROM directory.history_disabled_sessions ORDER BY session_id")?
        .query_map([], |r| r.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    if !ready(db)? {
        return Ok(
            json!({"enabled":enabled,"disabledSessionIds":disabled,"indexing":true,"indexedMessages":0}),
        );
    }
    let count: i64 = db.query_row("SELECT count(*) FROM history_locations", [], |r| r.get(0))?;
    Ok(
        json!({"enabled":enabled,"disabledSessionIds":disabled,"indexing":indexing(db)?,"indexedMessages":count}),
    )
}

/// The same predicate is used before choosing a result, on each subsequent
/// page, and again when reading a previously discovered message by ID.
/// A branch already holds its prefix. Exclude ancestors and cousins so a
/// sibling that inherited a *later* cutoff cannot reveal the missing suffix.
pub(super) const ELIGIBLE:&str = "
    EXISTS(
      SELECT 1 FROM directory.session_catalog caller
      JOIN session_events own ON own.session_id=caller.session_id AND own.sequence=1
      LEFT JOIN directory.session_branches b ON b.session_id=caller.session_id
      LEFT JOIN directory.session_branches t ON t.session_id=target.session_id
      WHERE caller.session_id=:caller
        AND own.event_type='session.created' AND json_extract(own.payload_json,'$.agentContext') IS NULL
        AND target.project_id IS caller.project_id
        AND (SELECT enabled FROM directory.history_preferences WHERE singleton=1)=1
        AND NOT EXISTS(SELECT 1 FROM directory.history_disabled_sessions WHERE session_id IN (:caller,target.session_id))
        AND NOT EXISTS(SELECT 1 FROM directory.session_family_cleanup WHERE session_id IN (:caller,target.session_id))
        AND NOT EXISTS(
          SELECT 1 FROM json_each(b.lineage_json) a
          WHERE json_extract(a.value,'$.sessionId')=target.session_id
             OR json_extract(a.value,'$.sessionId') IN (SELECT json_extract(value,'$.sessionId') FROM json_each(t.lineage_json))
        )
    )";

pub(super) fn discoverable(db: &Connection, caller: &str, target: &str) -> Result<bool> {
    let sql=format!(
        "SELECT EXISTS(SELECT 1 FROM directory.session_catalog target JOIN session_events e
         ON e.session_id=target.session_id AND e.sequence=1 WHERE target.session_id=:target
         AND e.event_type='session.created' AND json_extract(e.payload_json,'$.agentContext') IS NULL
         AND ({ELIGIBLE}))");
    Ok(db.query_row(
        &sql,
        rusqlite::named_params! {":target":target,":caller":caller},
        |r| r.get(0),
    )?)
}

// These aliases are chosen by the SQL caller, never taken from a history request.
// Each caller binds ?1 to the session. Find its first acceptance once so legacy
// prefixes do not scan the entire preceding journal for every user message.
pub(super) fn accepted_input_sql(m: &'static str) -> String {
    format!("CASE WHEN {m}.sequence>(SELECT min(sequence) FROM session_events
            WHERE session_id=?1 AND event_type='input.accepted')
        THEN (SELECT json_extract(a.payload_json,'$.messageId')=json_extract({m}.payload_json,'$.messageId')
                 AND json_extract(a.payload_json,'$.text')=json_extract({m}.payload_json,'$.content')
            FROM session_events a WHERE a.session_id={m}.session_id AND a.sequence<{m}.sequence
            AND a.event_type='input.accepted' ORDER BY a.sequence DESC LIMIT 1)
        END")
}

// A conflicting start must not hide an assignment under the same run ID.
pub(super) fn user_run_sql(m: &'static str) -> String {
    format!(
        "(EXISTS(SELECT 1 FROM session_events s WHERE s.session_id={m}.session_id
            AND s.run_id={m}.run_id AND s.event_type='run.started')
         AND NOT EXISTS(SELECT 1 FROM session_events s WHERE s.session_id={m}.session_id
            AND s.run_id={m}.run_id AND s.event_type='run.started'
            AND json_extract(s.payload_json,'$.runtimeSnapshot.projectAssignment') IS NOT NULL))"
    )
}

// Initial messages precede their run. An adopted addition names its running turn.
// NULL means an older journal has no comparable acceptance record. Only the
// explicit branch copy accepts this fallback when importing a legacy prefix.
pub(crate) fn user_request_sql(m: &'static str) -> String {
    let accepted = accepted_input_sql(m);
    let started = user_run_sql(m);
    format!("CASE {accepted}
        WHEN 0 THEN 0
        WHEN 1 THEN CASE WHEN {m}.run_id IS NOT NULL THEN {started}
            ELSE coalesce((SELECT s.run_id IS NOT NULL
                     AND json_extract(s.payload_json,'$.inputMessageId')=json_extract({m}.payload_json,'$.messageId')
                     AND json_extract(s.payload_json,'$.runtimeSnapshot.projectAssignment') IS NULL
                FROM session_events s WHERE s.session_id={m}.session_id AND s.sequence>{m}.sequence
                AND s.event_type='run.started' ORDER BY s.sequence LIMIT 1),0)
            END
        END")
}

fn named_by_user(db: &Connection, caller: &str, target: &str) -> Result<bool> {
    // Never trust model-supplied grants, quoted tool results, stale revisions,
    // branch prefixes, or apparent user messages from an assignment.
    static NAMED: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(
        r#"(?:^|[^a-zA-Z0-9_:./-])(session:[a-zA-Z0-9_:@./-]+)|\bsessionId\s*=\s*"([^"\r\n]+)""#
    ).expect("session syntax")
    });
    let request = user_request_sql("m");
    let mut statement=db.prepare(&format!(
        "SELECT json_extract(m.payload_json,'$.content') FROM session_events m
         WHERE m.session_id=?1 AND m.event_type='message.committed'
           AND json_extract(m.payload_json,'$.role')='user'
           AND json_extract(m.payload_json,'$.branchOrigin') IS NULL
           AND json_extract(m.payload_json,'$.assignmentTaskId') IS NULL
           AND instr(json_extract(m.payload_json,'$.content'),?2)>0
           AND EXISTS(SELECT 1 FROM session_events c WHERE c.session_id=m.session_id AND c.sequence=1
                     AND json_extract(c.payload_json,'$.agentContext') IS NULL)
           AND ({request})
           AND NOT EXISTS(SELECT 1 FROM session_events r WHERE r.session_id=m.session_id AND r.event_type='conversation.revised'
               AND m.sequence BETWEEN json_extract(r.payload_json,'$.fromSequence') AND json_extract(r.payload_json,'$.throughSequence'))
           AND NOT EXISTS(SELECT 1 FROM session_events s WHERE s.session_id=m.session_id AND s.event_type='run.started'
               AND json_extract(s.payload_json,'$.runtimeSnapshot.projectAssignment') IS NOT NULL
               AND (s.run_id=m.run_id OR json_extract(s.payload_json,'$.inputMessageId')=json_extract(m.payload_json,'$.messageId')))
         ORDER BY m.sequence DESC"))?;
    let mut messages = statement.query(params![caller, target])?;
    while let Some(row) = messages.next()? {
        let text: String = row.get(0)?;
        if NAMED.captures_iter(&text).any(|m| {
            m.get(2).is_some_and(|v| v.as_str() == target)
                || m.get(1)
                    .is_some_and(|v| v.as_str().trim_end_matches(['.', ':']) == target)
        }) {
            return Ok(true);
        }
    }
    Ok(false)
}

pub(super) fn authorize(
    db: &Connection,
    caller: &str,
    target: &str,
    managed: bool,
    view: &str,
) -> Result<()> {
    if caller == target {
        return live(db, caller, false);
    }
    // The existing resources reader separately enforces descendant ownership.
    if view == "resources" {
        live(db, caller, false)?;
        return live(db, target, false);
    }
    if managed {
        return Err(denied());
    }
    visible(db, caller)?;
    visible(db, target)?;
    if matches!(
        view,
        "summary" | "messages" | "tools" | "plans" | "around" | "run" | "failures"
    ) && discoverable(db, caller, target)?
    {
        return Ok(());
    }
    if named_by_user(db, caller, target)? {
        return Ok(());
    }
    Err(denied())
}
