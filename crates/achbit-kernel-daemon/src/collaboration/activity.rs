//! Public execution history belongs to a bound attempt or native Session run.
use super::*;

pub(crate) fn bind_history(
    catalog: &FsPath,
    journal: &FsPath,
    job: &ExternalJob,
    source: &Value,
) -> Result<(), String> {
    transaction(catalog, journal, |db| {
        let changed = db.execute(
            "UPDATE collab_attempts SET data=json_set(data,'$.historySource',json(?1))
             WHERE project=?2 AND task=?3 AND id=?4 AND status='running'
               AND EXISTS(SELECT 1 FROM collab_tasks t WHERE t.project=?2 AND t.id=?3 AND t.member=?5)
               AND (json_type(data,'$.historySource') IS NULL OR
                 (json_extract(data,'$.historySource.driver')=json_extract(?1,'$.driver') AND
                   (json_extract(data,'$.historySource.reason')='pending' OR
                    (json_extract(data,'$.historySource.sessionId') IS json_extract(?1,'$.sessionId') AND
                     (json_type(data,'$.historySource.turnId') IS NULL OR
                      json_extract(data,'$.historySource.turnId') IS json_extract(?1,'$.turnId'))))))",
            params![source.to_string(), job.project_id, job.task_id, job.attempt_id, job.member_id],
        )?;
        if changed != 1 {
            return fail("External history binding is inactive or belongs to another session");
        }
        vendor_routes::bind(db,job,source)?;
        Ok(())
    }).map_err(|e| e.to_string())
}

pub(crate) fn followup_turn(
    catalog: &FsPath,
    journal: &FsPath,
    job: &ExternalJob,
    session: &str,
    previous: &str,
    next: &str,
) -> Result<(), String> {
    transaction(catalog, journal, |db| {
        let changed = db.execute("UPDATE collab_attempts SET data=json_insert(
            json_insert(data,'$.historySource.followupTurnIds',json('[]')),'$.historySource.followupTurnIds[#]',?1)
            WHERE project=?2 AND task=?3 AND id=?4 AND status='running' AND data->>'$.historySource.driver'='codex'
            AND data->>'$.historySource.sessionId'=?5 AND coalesce(data->>'$.historySource.followupTurnIds[#-1]', data->>'$.historySource.turnId')=?6
            AND data->>'$.historySource.turnId'!=?1 AND NOT EXISTS(SELECT 1 FROM json_each(data,'$.historySource.followupTurnIds') WHERE value=?1)",
            params![next,job.project_id,job.task_id,job.attempt_id,session,previous])?;
        if changed!=1 { return fail("Codex follow-up does not belong to the active member turn"); }
        Ok(())
    }).map_err(|e|e.to_string())
}

#[cfg(windows)]
pub(crate) fn record_windows_member_backend(
    catalog: &FsPath,
    journal: &FsPath,
    job: &ExternalJob,
) -> Result<(), String> {
    let receipt = json!({
        "kind":"achbit-windows-lpac","transport":job.transport,
        "workspaceAccess":"readOnly","networkAccess":job.network_access
    });
    record_backend(catalog, journal, job, &receipt)
}
pub(crate) fn record_backend(
    catalog: &FsPath,
    journal: &FsPath,
    job: &ExternalJob,
    receipt: &Value,
) -> Result<(), String> {
    transaction(catalog, journal, |db| {
        let changed = db.execute(
            "UPDATE collab_attempts SET data=json_set(data,'$.executionBackend',json(?1))
             WHERE project=?2 AND task=?3 AND id=?4 AND status='running'
               AND EXISTS(SELECT 1 FROM collab_tasks t WHERE t.project=?2 AND t.id=?3 AND t.member=?5)
               AND (json_type(data,'$.executionBackend') IS NULL
                    OR json_extract(data,'$.executionBackend')=json(?1))",
            params![receipt.to_string(),job.project_id,job.task_id,job.attempt_id,job.member_id],
        )?;
        if changed != 1 {
            return fail("External backend receipt belongs to a different or inactive attempt");
        }
        Ok(())
    }).map_err(|error| error.to_string())
}

#[cfg(test)]
pub(crate) fn record_external(
    catalog: &FsPath,
    journal: &FsPath,
    job: &ExternalJob,
    activity: Vec<Value>,
) -> Result<(), String> {
    record_frame(catalog, journal, job, activity, Vec::new())
}
pub(crate) fn record_frame(
    catalog: &FsPath,
    journal: &FsPath,
    job: &ExternalJob,
    activity: Vec<Value>,
    parts: Vec<tool_parts::ToolPart>,
) -> Result<(), String> {
    transaction(catalog, journal, |db| {
        let active: bool = db.query_row(
            "SELECT EXISTS(SELECT 1 FROM collab_attempts a JOIN collab_tasks t ON t.project=a.project AND t.id=a.task
             WHERE a.project=? AND a.task=? AND a.id=? AND t.member=? AND a.status='running')",
            params![job.project_id, job.task_id, job.attempt_id, job.member_id], |r| r.get(0))?;
        if !active {
            return fail("External activity belongs to an inactive attempt");
        }
        write(db, &job.project_id, &job.attempt_id, &activity)?;
        tool_parts::write(db, &job.project_id, &job.attempt_id, &parts)
    }).map_err(|e| e.to_string())
}

// Called inside the same transaction that checks the active attempt or accepts
// the evidence transition. An upgraded, partially executed attempt follows its
// last archived activity number without changing any older records.
pub(super) fn write(db: &Connection, project: &str, attempt: &str, facts: &[Value]) -> R<()> {
    if facts.is_empty() {
        return Ok(());
    }
    let mut seq: i64 = db.query_row(
        "SELECT coalesce((SELECT max(seq) FROM collab_execution_activity WHERE project=?1 AND attempt=?2), max(
              coalesce((SELECT max(seq) FROM collab_attempt_activity WHERE project=?1 AND attempt=?2), 0),
              coalesce((SELECT max(seq) FROM collab_events WHERE project=?1 AND attempt=?2
                AND type GLOB 'evidence.*' AND json_type(payload,'$.executionHistory') IS NULL), 0)))",
        params![project,attempt], |row|row.get(0))?;
    let mut insert = db.prepare(
        "INSERT INTO collab_execution_activity(project,attempt,seq,data,at)
        VALUES(?,?,?,?,strftime('%Y-%m-%dT%H:%M:%fZ','now'))",
    )?;
    for fact in facts {
        seq += 1;
        insert.execute(params![project, attempt, seq, fact.to_string()])?;
    }
    Ok(())
}

fn page(mut descending: Vec<Value>) -> (Vec<Value>, Option<i64>) {
    let more = descending.len() > 100;
    descending.truncate(100);
    descending.reverse();
    let before = if more {
        descending[0]["sequence"].as_i64()
    } else {
        None
    };
    (descending, before)
}

// Use the existing journal for native members, including attempts completed before
// this reader existed. Select only public fields, never command inputs, tool output,
// raw reasoning or provider replay.
pub(super) fn read(
    db: &Connection,
    project: &str,
    attempt: &Value,
    before: i64,
) -> R<(Vec<Value>, Option<i64>)> {
    if attempt["registration"]["kind"] != "native" {
        let rows = json_rows(db,
            "SELECT data FROM (
               SELECT seq,json_set(data,'$.sequence',seq,'$.createdAt',at) AS data FROM collab_execution_activity WHERE project=?1 AND attempt=?2
               UNION ALL SELECT a.seq,json_set(a.data,'$.sequence',a.seq,'$.createdAt',e.at) AS data FROM collab_attempt_activity a
               JOIN collab_events e ON e.project=a.project AND e.seq=a.seq WHERE a.project=?1 AND a.attempt=?2
               UNION ALL
               SELECT seq,json_object('sequence',seq,'createdAt',at,'kind','tool','label','evidence.read',
                 'itemId','evidence:'||json_extract(payload,'$.approvalId'),'state',CASE
                   WHEN type='evidence.requested' THEN 'requested' WHEN type='evidence.started' THEN 'running'
                   ELSE json_extract(payload,'$.status') END)
               FROM collab_events WHERE project=?1 AND attempt=?2 AND type GLOB 'evidence.*'
                 AND json_type(payload,'$.approvalId')='text' AND json_type(payload,'$.executionHistory') IS NULL
                 AND (type IN ('evidence.requested','evidence.started') OR json_extract(payload,'$.status') IN ('completed','denied','failed','expired','cancelled'))
             ) WHERE seq<?3 ORDER BY seq DESC LIMIT 101",
            params![project,id(attempt,"id")?,before])?;
        return Ok(page(rows));
    }
    let Some((session, run)) = opt(attempt, "sessionId").zip(opt(attempt, "runId")) else {
        return Ok((Vec::new(), None));
    };
    if !source::has_journal(db)? {
        return Ok((Vec::new(), None));
    }
    let mut statement = db.prepare(include_str!("native_activity.sql"))?;
    let mut rows = statement.query(params![project, session, run, before, id(attempt, "id")?])?;
    let mut activity = Vec::new();
    while let Some(r) = rows.next()? {
        let mut record = json!({"sequence":r.get::<_,i64>(0)?,"createdAt":r.get::<_,String>(1)?,
            "kind":r.get::<_,String>(2)?,"state":r.get::<_,String>(3)?});
        for (index, key) in [
            (4, "itemId"),
            (5, "label"),
            (6, "text"),
            (7, "role"),
            (8, "source"),
        ] {
            if let Some(value) = r.get::<_, Option<String>>(index)? {
                record[key] = json!(value);
            }
        }
        activity.push(record);
    }
    Ok(page(activity))
}
