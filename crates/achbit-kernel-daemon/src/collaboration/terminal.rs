//! A worker's formal retirement releases its live mailbox. Its already earned
//! task outcome remains addressable by the original, still-appointed requester.
use super::*;

pub(super) fn freeze(db: &Connection, p: &str, task: &Value, attempt: &str) -> R<()> {
    let (Some(address), Some(scope)) = (opt(task, "requestedBy"), opt(task, "ownerSessionId"))
    else {
        return Ok(());
    };
    let sender = id(task, "memberId")?;
    let (Ok(author), Ok(requester)) = (
        enabled_member(db, p, sender),
        enabled_member(db, p, address),
    ) else {
        return Ok(());
    };
    if !entities::related(&author, &requester) {
        return Ok(());
    }
    db.execute("INSERT INTO collab_terminal_recipients(project,attempt,scope,sender,recipient,sender_registration,recipient_registration,recipient_session)
        SELECT ?1,?2,?3,a.member,r.member,a.registration,r.registration,?6 FROM collab_routes a
        JOIN collab_routes r ON r.project=a.project AND r.scope=a.scope
        WHERE a.project=?1 AND a.scope=?3 AND a.member=?4 AND a.enabled=1 AND r.member=?5 AND r.enabled=1
        ON CONFLICT DO NOTHING",params![p,attempt,scope,sender,address,opt(&requester,"sessionId")])?;
    Ok(())
}

pub(super) fn retired_return(
    db: &Connection,
    p: &str,
    attempt: &str,
    sender: &str,
    recipient: &str,
) -> R<bool> {
    Ok(db.query_row("SELECT EXISTS(SELECT 1 FROM collab_terminal_recipients f
        JOIN collab_routes s ON s.project=f.project AND s.scope=f.scope AND s.member=f.sender AND s.registration=f.sender_registration AND s.lifecycle='retired'
        JOIN collab_routes r ON r.project=f.project AND r.scope=f.scope AND r.member=f.recipient AND r.registration=f.recipient_registration AND r.enabled=1
        JOIN collab_members m ON m.project=f.project AND m.id=f.recipient
        WHERE f.project=? AND f.attempt=? AND f.sender=? AND f.recipient=? AND f.revoked=0
        AND (f.recipient_session IS NULL OR f.recipient_session=m.session))",params![p,attempt,sender,recipient],|r|r.get(0))?)
}

pub(super) fn retired_delivery(
    db: &Connection,
    p: &str,
    delivery: &str,
    sender: &str,
    recipient: &str,
) -> R<bool> {
    let attempt:Option<String>=db.query_row("SELECT e.attempt FROM collab_deliveries d JOIN collab_events e ON e.project=d.project AND e.seq=d.seq
        WHERE d.project=? AND d.id=? AND d.sender=? AND d.recipient=? AND e.type='message.sent' AND e.payload->>'$.type'='task.result' AND e.attempt IS NOT NULL",
        params![p,delivery,sender,recipient],|r|r.get(0)).optional()?;
    match attempt {
        Some(a) => retired_return(db, p, &a, sender, recipient),
        None => Ok(false),
    }
}

pub(super) fn appointment_changed(
    db: &Connection,
    p: &str,
    key: &str,
    reappointed: bool,
    old: &Value,
    new: &Value,
) -> R<()> {
    let retiring = new["lifecycle"] == "retired"
        && old["lifecycle"] != "retired"
        && old["registrationId"] == new["registrationId"];
    if reappointed || new["enabled"] != true {
        db.execute("UPDATE collab_terminal_recipients SET revoked=1 WHERE project=?1 AND revoked=0 AND (recipient=?2 OR (sender=?2 AND NOT ?3))",params![p,key,retiring])?;
    }
    if ["managerId", "contacts", "teamRootId"]
        .iter()
        .any(|k| old[*k] != new[*k])
    {
        let rows=json_rows(db,"SELECT json_array(attempt,sender,recipient) FROM collab_terminal_recipients WHERE project=?1 AND revoked=0 AND (sender=?2 OR recipient=?2)",params![p,key])?;
        for fact in rows {
            let (sender, recipient) = (fact[1].as_str().unwrap(), fact[2].as_str().unwrap());
            let mut author = member(db, p, sender)?;
            if author["lifecycle"] == "retired" {
                author["enabled"] = json!(true);
            }
            if !entities::related(&author, &member(db, p, recipient)?) {
                db.execute("UPDATE collab_terminal_recipients SET revoked=1 WHERE project=? AND attempt=? AND recipient=?",params![p,fact[0].as_str(),recipient])?;
            }
        }
    }
    Ok(())
}
