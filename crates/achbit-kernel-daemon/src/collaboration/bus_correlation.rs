//! A successful idempotent command owns precisely the effects in its transaction.
use super::*;

pub(super) fn command(db: &Connection, p: &str, request: &str, after: i64, through: i64) -> R<()> {
    if through <= after {
        return Ok(());
    }
    db.execute("UPDATE collab_session_bus SET payload=json_set(payload,'$.payload.requestId',?) WHERE project=? AND audit_seq>? AND audit_seq<=? AND payload->>'$.payload.requestId' IS NULL",params![request,p,after,through])?;
    db.execute("INSERT OR IGNORE INTO collab_bus_keys(project,session,kind,value,seq) SELECT project,session,'object',payload->>'$.payload.requestId',seq FROM collab_session_bus WHERE project=? AND audit_seq>? AND audit_seq<=?",params![p,after,through])?;
    Ok(())
}

pub(super) fn upgrade(db: &Connection) -> R<()> {
    const MIGRATION: &str = "conversation-command-links-v2";
    if db.query_row(
        "SELECT EXISTS(SELECT 1 FROM collab_migrations WHERE id=?)",
        [MIGRATION],
        |r| r.get::<_, bool>(0),
    )? {
        return Ok(());
    }
    let tx = db.unchecked_transaction()?;
    if tx.execute(
        "INSERT OR IGNORE INTO collab_migrations(id) VALUES(?)",
        [MIGRATION],
    )? != 0
    {
        // An intermediate development schema appended transport identity to two business
        // records which compare equality on replay. Their producers never author requestId.
        tx.execute("UPDATE collab_events SET payload=json_remove(payload,'$.requestId')
            WHERE type IN ('source.received','member.model.updated') AND payload->>'$.requestId' IS NOT NULL
            AND EXISTS(SELECT 1 FROM collab_migrations WHERE id='conversation-command-links-v1')
            AND EXISTS(SELECT 1 FROM collab_receipts r WHERE r.project=collab_events.project AND r.request=collab_events.payload->>'$.requestId'
              AND r.body->>'$.action'=CASE collab_events.type WHEN 'source.received' THEN 'source.ingest' ELSE 'member.configureModel' END)",[])?;
        // A replayed command may have the same final task. Link historical requests
        // only when both original attempt identity and a unique matching receipt exist.
        let rows=json_rows(&tx,"WITH commands AS MATERIALIZED (SELECT project,request,body->>'$.action' action,body,response,response->>'$.id' task FROM collab_receipts
            WHERE body->>'$.action' IN ('task.create','task.review','task.retry') AND response->>'$.id' IS NOT NULL)
            SELECT json_object('project',e.project,'sequence',e.seq,'request',min(r.request))
            FROM collab_events e JOIN commands r ON r.project=e.project AND r.task=e.task
            WHERE (
                (e.type='task.created' AND r.action='task.create' AND r.response->>'$.attempts[0].id'=e.attempt) OR
                (e.type='attempt.reviewed' AND r.action='task.review' AND r.body->>'$.attemptId'=e.attempt AND r.body->>'$.decisionId'=e.payload->>'$.decisionId') OR
                (e.type='attempt.queued' AND r.action IN ('task.retry','task.review') AND r.response->>'$.attempts[#-1].id'=e.attempt
                AND e.payload->>'$.previousAttemptId' IS NOT NULL AND coalesce(r.body->>'$.attemptId',r.response->>'$.attempts[#-2].id')=e.payload->>'$.previousAttemptId'))
            GROUP BY e.project,e.seq HAVING count(*)=1",[])?;
        for row in rows {
            let id = row["sequence"].as_i64().unwrap();
            command(
                &tx,
                req(&row, "project")?,
                req(&row, "request")?,
                id - 1,
                id,
            )?;
        }
    }
    tx.commit()?;
    Ok(())
}

/// Older file receipts already contain the vendor request and approval identifiers
/// in their source event. Reindex the compact projection at its original cursor.
pub(super) fn upgrade_file_receipts(db: &Connection) -> R<()> {
    const MIGRATION: &str = "file-write-bus-identities-v1";
    if db.query_row(
        "SELECT EXISTS(SELECT 1 FROM collab_migrations WHERE id=?)",
        [MIGRATION],
        |r| r.get::<_, bool>(0),
    )? {
        return Ok(());
    }
    let tx = db.unchecked_transaction()?;
    if tx.execute(
        "INSERT OR IGNORE INTO collab_migrations VALUES(?)",
        [MIGRATION],
    )? != 0
    {
        tx.execute("UPDATE collab_session_bus AS b SET payload=json_set(b.payload,'$.payload.approvalId',e.payload->>'$.approvalId',
            '$.payload.authority',e.payload->>'$.authority','$.payload.tags',json_array('file.write'),'$.tags',json_array('file.write'))
            FROM collab_events e WHERE e.project=b.project AND e.seq=b.audit_seq AND b.type=e.type AND e.type LIKE 'file.write.%'
            AND json_type(e.payload,'$.approvalId')='text'",[])?;
        tx.execute("INSERT OR IGNORE INTO collab_bus_keys(project,session,kind,value,seq)
          SELECT project,session,'object',payload->>'$.payload.approvalId',seq FROM collab_session_bus WHERE type LIKE 'file.write.%' AND json_type(payload,'$.payload.approvalId')='text'
          UNION ALL SELECT project,session,'tag','file.write',seq FROM collab_session_bus WHERE type LIKE 'file.write.%' AND json_type(payload,'$.payload.approvalId')='text'",[])?;
    }
    tx.commit()?;
    Ok(())
}
