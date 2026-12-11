//! Restore search keys and only those legacy claim receipts supported by persisted facts.
use super::*;

pub(super) fn upgrade(db: &Connection) -> R<()> {
    let migration = "conversation-bus-index-v2";
    let done = || -> R<bool> {
        Ok(db.query_row(
            "SELECT EXISTS(SELECT 1 FROM collab_migrations WHERE id=?)",
            [migration],
            |r| r.get(0),
        )?)
    };
    if done()? {
        return Ok(());
    }
    let tx = db.unchecked_transaction()?;
    // Acquire the write reservation first. Concurrent openers serialize and observe completion.
    if tx.execute(
        "INSERT OR IGNORE INTO collab_migrations(id) VALUES(?)",
        [migration],
    )? != 0
    {
        tx.execute(
            "INSERT OR REPLACE INTO collab_routes SELECT * FROM collab_expected_routes",
            [],
        )?;
        tx.execute("INSERT INTO collab_assignments(project,delivery,attempt,sender,recipient,state)
            SELECT e.project,'assignment:'||a.id,a.id,coalesce(e.payload->>'$.senderId',e.payload->>'$.requestedBy','@host'),t.member,
            CASE WHEN a.status='queued' THEN 'pending' ELSE 'accepted' END
            FROM collab_events e JOIN collab_attempts a ON a.project=e.project AND a.id=e.attempt
            JOIN collab_tasks t ON t.project=a.project AND t.id=a.task
            WHERE e.type='task.created' AND (a.status IN ('running','queued') OR EXISTS(SELECT 1 FROM collab_events claim
                WHERE claim.project=a.project AND claim.attempt=a.id AND claim.type='attempt.running'))
            ON CONFLICT DO NOTHING",[])?;
        let mut q=tx.prepare("SELECT b.project,b.session,b.seq,b.type,b.member,b.task,b.attempt,b.payload,e.payload
            FROM collab_session_bus b JOIN collab_events e ON e.project=b.project AND e.seq=b.audit_seq ORDER BY b.project,b.session,b.seq")?;
        let mut rows = q.query([])?;
        while let Some(r) = rows.next()? {
            let p: String = r.get(0)?;
            let s: String = r.get(1)?;
            let seq: i64 = r.get(2)?;
            let kind: String = r.get(3)?;
            let old: Value = serde_json::from_str(&r.get::<_, String>(7)?)?;
            let mut raw: Value = serde_json::from_str(&r.get::<_, String>(8)?)?;
            if kind == "task.created" {
                if let Some(receipt)=read_json(&tx,"SELECT json_object('deliveryId',a.delivery,'title',substr(t.data->>'$.title',1,160)) FROM collab_assignments a JOIN collab_attempts x ON x.project=a.project AND x.id=a.attempt JOIN collab_tasks t ON t.project=x.project AND t.id=x.task WHERE a.project=? AND a.attempt=?",params![p,r.get::<_,Option<String>>(6)?])?{
                    raw["deliveryId"]=receipt["deliveryId"].clone();raw["tags"]=json!(["assignment"]);raw["title"]=receipt["title"].clone();
                }
            }
            let prior_summary = old.get("summary").cloned();
            let mut e = bus_reader::projection(old, &kind, &raw);
            if e["summary"] == kind && prior_summary.is_some() {
                e["summary"] = prior_summary.unwrap();
            }
            bus_reader::attach_cause(&tx, &p, &raw, &mut e)?;
            tx.execute(
                "UPDATE collab_session_bus SET payload=? WHERE project=? AND session=? AND seq=?",
                params![e.to_string(), p, s, seq],
            )?;
            bus_reader::index(
                &tx,
                &p,
                &s,
                seq,
                r.get::<_, Option<String>>(4)?.as_deref(),
                r.get::<_, Option<String>>(5)?.as_deref(),
                r.get::<_, Option<String>>(6)?.as_deref(),
                &e,
            )?;
        }
    }
    tx.commit()?;
    Ok(())
}
