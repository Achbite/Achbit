use super::*;
use std::io::Read;

const SCHEMA: &str = include_str!("../../../../contracts/agent-runtime/history.sql");
const MAX_PASTE: usize = 32 * 1024 * 1024;

/// Background initialization publishes the complete projection atomically.
pub(crate) fn ready(db: &Connection) -> rusqlite::Result<bool> {
    db.query_row(
        "SELECT count(*)=4 FROM main.sqlite_schema WHERE type='table' AND name IN
        ('history_user_fts','history_locations','history_runs','history_cursor')",
        [],
        |row| row.get(0),
    )
}

/// Fresh stores have no history to scan and can publish an empty index before
/// the first desktop request. Existing stores always use the background path.
pub(crate) fn create_empty(db: &Connection) -> rusqlite::Result<()> {
    let tx = rusqlite::Transaction::new_unchecked(db, rusqlite::TransactionBehavior::Immediate)?;
    tx.execute_batch(SCHEMA)?;
    tx.commit()
}

pub(super) fn initialize(db: &Connection) -> Result<()> {
    let tx = rusqlite::Transaction::new_unchecked(db, rusqlite::TransactionBehavior::Immediate)?;
    let exists = ready(&tx)?;
    tx.execute_batch(SCHEMA)?;
    if !exists {
        reset(&tx)?;
    }
    tx.commit()?;
    Ok(())
}

fn reset(db: &Connection) -> Result<()> {
    db.execute_batch(
        "DELETE FROM history_runs; DELETE FROM history_locations;
        INSERT INTO history_user_fts(history_user_fts) VALUES('delete-all');
        UPDATE history_cursor SET through_sequence=0,generation=generation+1;",
    )?;
    Ok(())
}

pub(super) fn rebuild(db: &Connection) -> Result<()> {
    let tx = rusqlite::Transaction::new_unchecked(db, rusqlite::TransactionBehavior::Immediate)?;
    tx.execute_batch(SCHEMA)?;
    reset(&tx)?;
    tx.commit()?;
    Ok(())
}

/// Supply explicit boundaries around each Han character. UTF-8 text is never
/// split at arbitrary bytes. FTS phrase matching retains adjacency for 缓存,
/// 删除会话, mixed identifiers and quoted technical phrases.
pub(super) fn tokens(text: &str) -> String {
    let mut words = String::with_capacity(text.len());
    let mut word = false;
    for c in text.chars() {
        let ideograph = matches!(c as u32,0x3400..=0x4dbf | 0x4e00..=0x9fff | 0xf900..=0xfaff | 0x20000..=0x323af | 0x3040..=0x30ff | 0xac00..=0xd7a3);
        if !c.is_alphanumeric() {
            word = false;
            continue;
        }
        if (ideograph || !word) && !words.is_empty() {
            words.push(' ');
        }
        words.push(c);
        word = !ideograph;
    }
    words
}

struct Location {
    sequence: i64,
    message: String,
    origin: String,
    run: Option<String>,
    at: String,
    tokens: String,
}

impl History {
    pub(super) fn next_batch(&self, db: &Connection, after: &mut String) -> Result<bool> {
        // Seek forward in the partial pending index, wrapping once at the end.
        // A chat that is continuously appending, or fails to index, must not
        // have first claim on every batch. SQLite still owns durable progress.
        let mut pending = db.prepare(
            "SELECT c.session_id,c.through_sequence,c.latest,c.generation,e.event_id FROM history_cursor c
             JOIN session_events e ON e.session_id=c.session_id AND e.sequence=1
             WHERE c.through_sequence<c.latest AND c.session_id>?1
             -- A branch publishes its catalog row and copied paste roots after
             -- committing the journal. Never advance its cursor before then.
             AND (EXISTS(SELECT 1 FROM directory.session_catalog d WHERE d.session_id=c.session_id)
               OR NOT EXISTS(SELECT 1 FROM session_events first WHERE first.session_id=c.session_id
                 AND first.sequence=2 AND first.event_type='message.committed'
                 AND json_type(first.payload_json,'$.branchOrigin')='object'))
             ORDER BY c.session_id LIMIT 1")?;
        let (session, from, latest, generation, creation) = loop {
            if let Some(row) = pending
                .query_row([after.as_str()], |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, i64>(1)?,
                        row.get::<_, i64>(2)?,
                        row.get::<_, i64>(3)?,
                        row.get::<_, String>(4)?,
                    ))
                })
                .optional()?
            {
                break row;
            }
            if after.is_empty() {
                return Ok(false);
            }
            after.clear();
        };
        after.clone_from(&session);
        // Read in bounded batches, off the write transaction. Finished and
        // interrupted work use the same input facts. Exclude assignments even
        // when an old worker recorded them as role=user.
        let mut through = latest.min(from + 2048);
        let mut locations = Vec::new();
        let mut candidates = db.prepare(
            "SELECT m.sequence,m.payload_json,m.occurred_at,m.run_id FROM session_events m
             WHERE m.session_id=?1 AND m.sequence>?2 AND m.sequence<=?3
               AND m.event_type='message.committed'
               AND json_extract(m.payload_json,'$.role')='user'
               AND json_extract(m.payload_json,'$.assignmentTaskId') IS NULL
               AND EXISTS(SELECT 1 FROM session_events c WHERE c.session_id=m.session_id AND c.sequence=1
                  AND c.event_type='session.created' AND json_extract(c.payload_json,'$.agentContext') IS NULL)
               AND (json_extract(m.payload_json,'$.branchOrigin') IS NOT NULL
                  OR (SELECT json_extract(a.payload_json,'$.messageId')=json_extract(m.payload_json,'$.messageId')
                     AND json_extract(a.payload_json,'$.text')=json_extract(m.payload_json,'$.content')
                    FROM session_events a WHERE a.session_id=m.session_id AND a.sequence<m.sequence AND a.event_type='input.accepted'
                    ORDER BY a.sequence DESC LIMIT 1))
               AND NOT EXISTS(SELECT 1 FROM session_events s WHERE s.session_id=m.session_id
                  AND s.run_id=m.run_id AND s.event_type='run.started'
                  AND json_extract(s.payload_json,'$.runtimeSnapshot.projectAssignment') IS NOT NULL)
               AND NOT EXISTS(SELECT 1 FROM session_events r WHERE r.session_id=m.session_id
                 AND r.sequence>m.sequence AND r.event_type='conversation.revised'
                 AND m.sequence BETWEEN json_extract(r.payload_json,'$.fromSequence')
                                    AND json_extract(r.payload_json,'$.throughSequence'))
             ORDER BY m.sequence LIMIT 32")?;
        let rows = candidates
            .query_map(params![session, from, through], |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, Option<String>>(3)?,
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let mut bytes = 0;
        for (position, (sequence, raw, at, mut run)) in rows.into_iter().enumerate() {
            if position == 31 {
                through = sequence;
            }
            let payload: Value =
                serde_json::from_str(&raw).map_err(|_| invalid("Invalid history message."))?;
            let message = id(&payload, "messageId")?.to_owned();
            if run.is_none() {
                let start = db.query_row(
                    "SELECT run_id,json_extract(payload_json,'$.inputMessageId'),
                       json_extract(payload_json,'$.runtimeSnapshot.projectAssignment') IS NOT NULL
                     FROM session_events WHERE session_id=?1 AND sequence>?2 AND event_type='run.started'
                     ORDER BY sequence LIMIT 1", params![session,sequence], |row|
                       Ok((row.get::<_,String>(0)?,row.get::<_,String>(1)?,row.get::<_,bool>(2)?))).optional()?;
                match start {
                    Some((run_id, input, false)) if input == message => run = Some(run_id),
                    _ if payload["branchOrigin"].is_object() => {}
                    _ => continue,
                }
            }
            let origin = json!([
                payload["branchOrigin"]["sessionId"]
                    .as_str()
                    .unwrap_or(&session),
                payload["branchOrigin"]["messageId"]
                    .as_str()
                    .unwrap_or(&message)
            ])
            .to_string();
            let (text, _) = self.content(db, &session, &payload)?;
            let terms = tokens(&text);
            bytes += terms.len();
            locations.push(Location {
                sequence,
                message,
                run,
                at,
                tokens: terms,
                origin,
            });
            if bytes >= 1_048_576 {
                through = sequence;
                break;
            }
        }
        let runs = read::batch_runs(db, &session, from, through)?;
        let tx = db.unchecked_transaction()?;
        // The conditional write rejects a stale batch if the user edited,
        // deleted, rebuilt, or another worker advanced the cursor.
        if tx.execute(
            "UPDATE history_cursor SET through_sequence=?2 WHERE session_id=?1 AND through_sequence=?3
             AND latest=?4 AND generation=?5
             AND EXISTS(SELECT 1 FROM session_events WHERE session_id=?1 AND sequence=1 AND event_id=?6)",
            params![session,through,from,latest,generation,creation])?==0 {
            return Ok(true);
        }
        for (run, seq, model, failed, outcome) in runs {
            tx.execute("INSERT INTO history_runs(session_id,run_id,first_sequence,profile_id,failed,outcome)
                VALUES(?1,?2,?3,?4,?5,?6) ON CONFLICT(session_id,run_id) DO UPDATE SET
                failed=max(history_runs.failed,excluded.failed),
                outcome=coalesce(excluded.outcome,history_runs.outcome)",
                params![session,run,seq,model,failed,outcome])?;
        }
        for item in locations {
            tx.execute("INSERT INTO history_locations(session_id,sequence,message_id,run_id,occurred_at,origin)
                VALUES(?1,?2,?3,?4,?5,?6)",
                params![session,item.sequence,item.message,item.run,item.at,item.origin])?;
            tx.execute(
                "INSERT INTO history_user_fts(rowid,tokens) VALUES (?1,?2)",
                params![tx.last_insert_rowid(), item.tokens],
            )?;
        }
        tx.commit()?;
        Ok(true)
    }

    /// Only submitted, Host-owned pasted text is searchable. Normal attachments,
    /// workspace files and paths supplied by a model are never traversed here.
    pub(super) fn content(
        &self,
        db: &Connection,
        session: &str,
        payload: &Value,
    ) -> Result<(String, bool)> {
        let mut text = payload["content"].as_str().unwrap_or_default().to_owned();
        let mut missing = false;
        let mut remaining = MAX_PASTE;
        for file in payload["filesystemReferences"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|r| {
                r["source"] == "pastedText"
                    && r["kind"] == "file"
                    && r["logicalPath"] == "user-input.txt"
            })
        {
            let workspace = id(file, "workspaceId")?;
            let root: Option<String> = db.query_row(
                "SELECT canonical_root FROM directory.workspaces WHERE owner_session_id=?1 AND workspace_id=?2",
                params![session,workspace], |row|row.get(0)).optional()?;
            let read = || -> Option<String> {
                let root = Path::new(root.as_deref()?);
                let intended =
                    crate::conversation_api::session_attachment_root(&self.attachments, session);
                let expected = intended.canonicalize().ok()?;
                if expected.parent() != Some(self.attachments.canonicalize().ok()?.as_path())
                    || expected.file_name() != intended.file_name()
                    || root.parent() != Some(expected.as_path())
                    || root.canonicalize().ok()? != root
                {
                    return None;
                }
                let path = root.join("user-input.txt");
                let meta = path.symlink_metadata().ok()?;
                if !meta.is_file()
                    || meta.len() > remaining as u64
                    || file["byteLength"].as_u64() != Some(meta.len())
                {
                    return None;
                }
                let mut pasted = String::new();
                std::fs::File::open(path)
                    .ok()?
                    .take(remaining as u64 + 1)
                    .read_to_string(&mut pasted)
                    .ok()?;
                (pasted.len() as u64 == meta.len()).then_some(pasted)
            };
            if let Some(paste) = read() {
                remaining -= paste.len();
                if !text.is_empty() {
                    text.push('\n');
                }
                text.push_str(&paste);
            } else {
                missing = true;
            }
        }
        Ok((text, missing))
    }
}
