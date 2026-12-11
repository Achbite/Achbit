//! A coordinator's introduction authorizes directed questions within one task.
//! A response is correlated to an actual question delivered to that responder.
use super::*;
use std::collections::BTreeMap;

pub(super) fn candidates(
    db: &Connection,
    p: &str,
    sender: &str,
    attempt: Option<&str>,
    reply: Option<&str>,
) -> R<BTreeMap<String, String>> {
    let mut rows=db.prepare("SELECT c.value->>'$.memberId',a.id FROM collab_attempts a
        JOIN collab_tasks t ON t.project=a.project AND t.id=a.task JOIN json_each(t.data,'$.contactGuide.contacts') c
        WHERE a.project=?1 AND a.id=?3 AND a.status='running' AND t.member=?2 AND t.status='running'
        AND coalesce(t.data->>'$.cancelRequested',0)=0
        UNION ALL SELECT d.sender,c.attempt FROM collab_events e JOIN collab_deliveries d ON d.project=e.project AND d.seq=e.seq
        JOIN collab_consult_deliveries c ON c.project=d.project AND c.delivery=d.id
        JOIN collab_attempts a ON a.project=c.project AND a.id=c.attempt
        JOIN collab_tasks t ON t.project=a.project AND t.id=a.task AND t.member=d.sender
        WHERE e.project=?1 AND e.type='message.sent' AND e.payload->>'$.messageId'=?4 AND d.recipient=?2
        AND t.status IN ('running','queued','waiting') AND coalesce(t.data->>'$.cancelRequested',0)=0
        AND a.status IN ('running','waiting') AND NOT EXISTS(SELECT 1 FROM collab_withdrawals w WHERE w.project=d.project AND w.delivery=d.id)")?;
    let found = rows.query_map(params![p, sender, attempt, reply], |r| {
        Ok((r.get(0)?, r.get(1)?))
    })?;
    Ok(found.collect::<Result<_, _>>()?)
}

pub(super) fn current(
    db: &Connection,
    p: &str,
    attempt: &str,
    from: &Value,
    to: &Value,
    kind: &str,
) -> R<bool> {
    if !entities::types_allow(from, to, kind) {
        return Ok(false);
    }
    Ok(db.query_row("SELECT EXISTS(SELECT 1 FROM collab_attempts a JOIN collab_tasks t ON t.project=a.project AND t.id=a.task
        JOIN collab_routes r1 ON r1.project=t.project AND r1.member=?3 AND r1.enabled=1
        JOIN collab_routes r2 ON r2.project=t.project AND r2.member=?4 AND r2.enabled=1 AND r1.scope=r2.scope
        WHERE a.project=?1 AND a.id=?2 AND a.status IN ('running','waiting') AND t.status IN ('queued','running','waiting')
        AND coalesce(t.data->>'$.cancelRequested',0)=0 AND t.member IN (?3,?4)
        AND EXISTS(SELECT 1 FROM json_each(t.data,'$.contactGuide.contacts') c WHERE c.value->>'$.memberId'=CASE WHEN t.member=?3 THEN ?4 ELSE ?3 END))",
        params![p,attempt,member_id(from)?,member_id(to)?],|r|r.get(0))?)
}

pub(super) fn delivery(
    db: &Connection,
    p: &str,
    delivery: &str,
    from: &Value,
    to: &Value,
    kind: &str,
) -> R<bool> {
    let a: Option<String> = db
        .query_row(
            "SELECT attempt FROM collab_consult_deliveries WHERE project=? AND delivery=?",
            params![p, delivery],
            |r| r.get(0),
        )
        .optional()?;
    match a {
        Some(a) => current(db, p, &a, from, to, kind),
        None => Ok(false),
    }
}
