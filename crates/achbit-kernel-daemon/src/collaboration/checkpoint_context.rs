//! Recover the reply addresses a parked external process still owes within this task.
use super::*;

/// The first vendor prompt is composed after its protocol handshake. The
/// ordinary inbox remains responsible for delivery and acknowledgement.
pub(crate) fn first_mail(c: &FsPath, s: &FsPath, job: &ExternalJob) -> Result<Vec<Value>, String> {
    // Read before offering so a context read failure leaves incoming deliveries pending.
    let prior = read(c, job).map_err(|e| e.to_string())?;
    let mut mail = external_inbox::offer_external_mail(c, s, job)?;
    if !prior.is_empty() {
        if let Some(first) = mail.first_mut() {
            first["_checkpointQuestions"] = Value::Array(prior);
        }
    }
    Ok(mail)
}

fn read(catalog: &FsPath, job: &ExternalJob) -> R<Vec<Value>> {
    let mut conn =
        Connection::open_with_flags(catalog, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    conn.busy_timeout(Duration::from_secs(5))?;
    let db = conn.transaction()?;
    let resuming: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM collab_attempts a JOIN collab_tasks t ON t.project=a.project AND t.id=a.task
         WHERE a.project=? AND a.task=? AND a.id=? AND t.member=? AND t.status='running' AND a.status='running'
         AND a.data->>'$.registration.id'=? AND json_type(a.data,'$.checkpoint')='text'
         AND json_type(a.data,'$.previousAttemptId')='text')",
        params![job.project_id,job.task_id,job.attempt_id,job.member_id,job.registration_id],
        |r|r.get(0),
    )?;
    if !resuming {
        return Ok(Vec::new());
    }
    let member = enabled_member(&db, &job.project_id, &job.member_id)?;
    pending_questions(&db, &job.project_id, &job.task_id, &member, &job.attempt_id)
}

/// Resolve past questions as task context. Recheck both visibility and the
/// reverse answer route before including even the question preview.
fn pending_questions(
    db: &Connection,
    p: &str,
    task: &str,
    me: &Value,
    attempt: &str,
) -> R<Vec<Value>> {
    let who = member_id(me)?;
    let mut stmt = db.prepare(
        "SELECT d.id,d.sender,q.payload->>'$.messageId',substr(coalesce(body.text,q.payload->>'$.text',''),1,161)
         FROM collab_deliveries d JOIN collab_external_inputs i ON i.project=d.project AND i.delivery=d.id
         JOIN collab_attempts a ON a.project=i.project AND a.id=i.attempt
         JOIN collab_events q ON q.project=d.project AND q.seq=d.seq
         LEFT JOIN collab_message_contents body ON body.project=q.project AND body.message=q.payload->>'$.messageId'
         WHERE d.project=?1 AND d.recipient=?2 AND d.ack=1 AND i.state='accepted' AND a.task=?3 AND a.id!=?4
           AND q.type='message.sent' AND q.payload->>'$.type'='question'
           AND NOT EXISTS(SELECT 1 FROM collab_withdrawals w WHERE w.project=d.project AND w.delivery=d.id)
           AND NOT EXISTS(SELECT 1 FROM collab_events ans JOIN collab_deliveries ret ON ret.project=ans.project AND ret.seq=ans.seq
             WHERE ans.project=d.project AND ans.type='message.sent' AND ans.payload->>'$.type'='answer'
             AND ans.payload->>'$.replyTo'=q.payload->>'$.messageId' AND ret.sender=d.recipient AND ret.recipient=d.sender)
           AND NOT EXISTS(SELECT 1 FROM collab_message_reviews review JOIN json_each(review.data,'$.recipientIds') recipient
             WHERE review.project=d.project AND review.status='pending' AND review.deadline>unixepoch()
             AND review.data->>'$.senderId'=d.recipient AND review.data->>'$.messageType'='answer'
             AND review.envelope->>'$.message.replyTo'=q.payload->>'$.messageId' AND recipient.value=d.sender)
         ORDER BY d.seq DESC",
    )?;
    let mut rows = stmt.query(params![p, who, task, attempt])?;
    let mut questions = Vec::new();
    while let Some(row) = rows.next()? {
        let delivery: String = row.get(0)?;
        let from: String = row.get(1)?;
        let original: String = row.get(2)?;
        if !mail::visible(db, p, &from, me, "question", &delivery)?
            || routing::admitted(db, p, me, &from, Some(&original)).is_err()
        {
            continue;
        }
        let recipient = enabled_member(db, p, &from)?;
        if !entities::may_send(me, &recipient, "answer") {
            let introduced = consult::candidates(db, p, who, Some(attempt), Some(&original))?;
            let Some(origin) = introduced.get(&from) else {
                continue;
            };
            if !consult::current(db, p, origin, me, &recipient, "answer")? {
                continue;
            }
        }
        let mut message = json!({"from":from,"messageId":original,"type":"question",
            "text":bus_reader::short(&row.get::<_,String>(3)?)});
        mail::add_reply_address(db, p, &mut message)?;
        questions.push(message);
        if questions.len() == 8 {
            break;
        }
    }
    Ok(questions)
}
