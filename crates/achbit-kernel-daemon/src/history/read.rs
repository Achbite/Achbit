use super::*;

// Only structured facts affect the failure filter. Keep the final outcome
// separate: a successful retry never erases an earlier rejected tool call.
const FAILURE:&str="CASE e.event_type
    WHEN 'tool.completed' THEN json_extract(e.payload_json,'$.record.outcome') <> 'completed'
    WHEN 'provider.attempt.updated' THEN json_extract(e.payload_json,'$.phase') IN ('failed','retryWaiting')
    WHEN 'approval.resolved' THEN json_extract(e.payload_json,'$.decision')='deny'
    WHEN 'run.settled' THEN json_extract(e.payload_json,'$.outcome')<>'completed'
    ELSE e.event_type IN ('run.failure.recorded','run.runtime.release_failed','tool.input-rejected',
        'tool.not-executed','tool.interrupted','session.plugins.failed','session.control.rejected') END";

const ACTIVE:&str="NOT EXISTS(SELECT 1 FROM session_events r WHERE r.session_id=e.session_id
    AND r.event_type='conversation.revised' AND r.sequence>e.sequence
    AND e.sequence BETWEEN json_extract(r.payload_json,'$.fromSequence') AND json_extract(r.payload_json,'$.throughSequence'))";

// Both readers bind a committed message as e and check its provenance separately.
// An assignment can claim the input ID even when it uses a different run ID.
pub(crate) const PUBLIC_MESSAGE_SQL: &str = "
    json_extract(e.payload_json,'$.assignmentTaskId') IS NULL
    AND NOT EXISTS(SELECT 1 FROM session_events r WHERE r.session_id=e.session_id
        AND r.event_type='run.started' AND json_extract(r.payload_json,'$.runtimeSnapshot.projectAssignment') IS NOT NULL
        AND (r.run_id=e.run_id OR json_extract(r.payload_json,'$.inputMessageId')=json_extract(e.payload_json,'$.messageId')))
    AND NOT EXISTS(SELECT 1 FROM session_events t WHERE t.session_id=e.session_id AND t.run_id=e.run_id
        AND t.event_type='provider.turn.settled' AND json_extract(t.payload_json,'$.outputAudience')='internal'
        AND json_extract(t.payload_json,'$.providerRequestId')=json_extract(e.payload_json,'$.providerRequestId'))";

type RunFact = (String, i64, Option<String>, bool, Option<String>);
pub(super) fn batch_runs(
    db: &Connection,
    session: &str,
    from: i64,
    through: i64,
) -> Result<Vec<RunFact>> {
    let sql=format!("SELECT run_id,min(sequence),
        max(CASE WHEN e.event_type='run.started' THEN json_extract(payload_json,'$.runtimeSnapshot.provider.profileId') END),
        max({FAILURE}),
        max(CASE WHEN e.event_type='run.settled' THEN json_extract(payload_json,'$.outcome') END)
        FROM session_events e WHERE session_id=?1 AND sequence>?2 AND sequence<=?3 AND run_id IS NOT NULL
        AND event_type IN ('run.started','run.failure.recorded','run.runtime.release_failed','run.settled','tool.completed',
            'tool.input-rejected','tool.not-executed','tool.interrupted','session.plugins.failed','session.control.rejected','approval.resolved','provider.attempt.updated')
        AND {ACTIVE}
        GROUP BY run_id");
    let mut stmt = db.prepare(&sql)?;
    let rows = stmt
        .query_map(params![session, from, through], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows)
}

fn chunk(text: &str, offset: u64, limit: usize) -> (String, Option<usize>) {
    let mut consumed = 0;
    let mut pos = 0;
    for (index, c) in text.char_indices() {
        if consumed >= offset as usize {
            break;
        }
        consumed += c.len_utf16();
        pos = index + c.len_utf8();
    }
    let content = text[pos..].chars().take(limit).collect::<String>();
    let next =
        (pos + content.len() < text.len()).then(|| consumed + content.encode_utf16().count());
    (content, next)
}

impl History {
    pub(super) fn slice(
        &self,
        db: &Connection,
        session: &str,
        q: &Value,
        view: &str,
    ) -> Result<Value> {
        if !ready(db)? {
            return Err(preparing());
        }
        let cap = q["throughSequence"].as_i64().unwrap_or(i64::MAX);
        let revision = || {
            db.query_row(
            "SELECT MAX(sequence) FROM session_events WHERE session_id=?1 AND event_type='conversation.revised'",
            [session], |row| row.get::<_,Option<i64>>(0))
        };
        let before = revision()?;
        let result = if view == "around" {
            self.around(db, session, q, cap)?
        } else {
            self.run(db, session, q, view, cap)?
        };
        // An edit while a paste was being fetched invalidates the earlier
        // neighborhood. Return no superseded text, even from adjacent rows.
        if revision()? != before {
            return Err(denied());
        }
        Ok(result)
    }

    fn run(
        &self,
        db: &Connection,
        session: &str,
        q: &Value,
        view: &str,
        cap: i64,
    ) -> Result<Value> {
        let run = id(q, "runId")?;
        let start_sql=format!("SELECT sequence,occurred_at,json_extract(payload_json,'$.inputMessageId'),
                json_extract(payload_json,'$.runtimeSnapshot.provider.profileId')
            FROM session_events e WHERE session_id=?1 AND run_id=?2 AND e.event_type='run.started' AND sequence<=?3
            AND json_extract(payload_json,'$.runtimeSnapshot.projectAssignment') IS NULL AND {ACTIVE}");
        let (start, at, input, profile) = db
            .query_row(&start_sql, params![session, run, cap], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, Option<String>>(3)?,
                ))
            })
            .optional()?
            .ok_or_else(denied)?;
        let mut result = json!({"sessionId":session,"runId":run,"view":view,"sequence":start,"occurredAt":at,
            "profileId":profile,"inputMessageId":input,"verifiedRange":"selectedEvents"});
        let outcome=db.query_row("SELECT json_extract(payload_json,'$.outcome'),json_extract(payload_json,'$.finalMessageId')
            FROM session_events WHERE session_id=?1 AND run_id=?2 AND event_type='run.settled' AND sequence<=?3",
            params![session,run,cap],|r|Ok((r.get::<_,String>(0)?,r.get::<_,Option<String>>(1)?))).optional()?;
        if let Some((outcome, final_message)) = outcome {
            result["outcome"] = json!(outcome);
            result["finalMessageId"] = json!(final_message);
        }
        let filter = if view == "failures" {
            FAILURE
        } else {
            "e.event_type IN ('run.started','run.failure.recorded','run.runtime.release_failed','run.settled','tool.completed',
               'tool.input-rejected','tool.not-executed','tool.interrupted','session.plugins.failed','session.control.rejected',
               'approval.resolved','message.committed','plan.published') OR (e.event_type='provider.attempt.updated'
                 AND (json_extract(payload_json,'$.phase') IN ('failed','retryWaiting') OR json_extract(payload_json,'$.attempt')>1))"
        };
        let sql=format!("SELECT sequence,event_type,call_id,occurred_at,
           coalesce(json_extract(payload_json,'$.record.toolName'),json_extract(payload_json,'$.rejection.toolName'),json_extract(payload_json,'$.toolName')),
           json_extract(payload_json,'$.record.recordId'),
           coalesce(json_extract(payload_json,'$.record.outcome'),json_extract(payload_json,'$.outcome'),json_extract(payload_json,'$.decision'),json_extract(payload_json,'$.phase')),
           coalesce(json_extract(payload_json,'$.record.error.code'),json_extract(payload_json,'$.rejection.error.code'),json_extract(payload_json,'$.error.code')),
           substr(coalesce(json_extract(payload_json,'$.record.error.message'),json_extract(payload_json,'$.rejection.error.message'),
              json_extract(payload_json,'$.error.message'),json_extract(payload_json,'$.reason')),1,600),
           json_extract(payload_json,'$.messageId'),
           json_extract(payload_json,'$.providerAttemptId'),json_extract(payload_json,'$.continuation.runId'),
           json_extract(payload_json,'$.attempt')
           FROM session_events e WHERE session_id=?1 AND run_id=?2 AND sequence<=?3 AND {ACTIVE} AND ({filter})
           ORDER BY sequence LIMIT ?4 OFFSET ?5");
        let limit = q["limit"].as_i64().unwrap_or(12).clamp(1, 30);
        let offset = q["offset"].as_i64().unwrap_or(0).max(0);
        let mut stmt = db.prepare(&sql)?;
        let mut rows = stmt.query(params![session, run, cap, limit + 1, offset])?;
        let mut facts = Vec::new();
        let mut size = 0;
        while let Some(row) = rows.next()? {
            let mut fact = json!({"sequence":row.get::<_,i64>(0)?,"type":row.get::<_,String>(1)?,"occurredAt":row.get::<_,String>(3)?});
            for (column, key) in [
                (2, "callId"),
                (4, "toolName"),
                (5, "recordId"),
                (6, "outcome"),
                (7, "errorCode"),
                (8, "detail"),
                (9, "messageId"),
                (10, "providerAttemptId"),
                (11, "continuedFromRunId"),
            ] {
                if let Some(value) = row.get::<_, Option<String>>(column)? {
                    fact[key] = json!(value);
                }
            }
            if let Some(attempt) = row.get::<_, Option<i64>>(12)? {
                fact["attempt"] = json!(attempt);
            }
            size += fact.to_string().len();
            if facts.len() >= limit as usize || size > 24000 && !facts.is_empty() {
                result["nextOffset"] = json!(offset + facts.len() as i64);
                break;
            }
            facts.push(fact);
        }
        result["events"] = json!(facts);
        if view == "run" && cap == i64::MAX && offset == 0 {
            if let Some(note) = crate::task_notes::lookup(&self.catalog, session, run) {
                result["taskNote"] = json!({"generated":true,"sourceRunId":run,"text":note.chars().take(1200).collect::<String>()});
            }
        }
        Ok(result)
    }

    fn around(&self, db: &Connection, session: &str, q: &Value, cap: i64) -> Result<Value> {
        let message = id(q, "messageId")?;
        let sequence=db.query_row("SELECT sequence FROM history_locations WHERE session_id=?1 AND message_id=?2 AND sequence<=?3",
            params![session,message,cap],|row|row.get::<_,i64>(0)).optional()?;
        let at = match sequence {
            Some(sequence) => sequence,
            None => db
                .query_row(
                    &format!(
                        "SELECT e.sequence FROM session_events e
                WHERE e.session_id=?1 AND e.event_type='message.committed' AND e.sequence<=?3
                AND json_extract(e.payload_json,'$.messageId')=?2 AND {ACTIVE} LIMIT 1"
                    ),
                    params![session, message, cap],
                    |row| row.get(0),
                )
                .optional()?
                .ok_or_else(denied)?,
        };
        let before = q["before"].as_i64().unwrap_or(1).clamp(0, 6);
        let after = q["after"].as_i64().unwrap_or(3).clamp(0, 8);
        let request = user_request_sql("e");
        let mut originals = Vec::new();
        for (condition, order, limit) in [
            ("e.sequence<?2", "DESC", before),
            ("e.sequence>=?2", "ASC", after + 1),
        ] {
            let sql=format!("SELECT e.sequence,e.occurred_at,e.run_id,e.payload_json FROM session_events e
                WHERE e.session_id=?1 AND {condition} AND e.sequence<=?3 AND e.event_type='message.committed'
                AND json_extract(e.payload_json,'$.role') IN ('user','assistant') AND {ACTIVE}
                AND (json_extract(e.payload_json,'$.role')='assistant'
                     OR json_type(e.payload_json,'$.branchOrigin')='object' OR ({request}))
                AND {PUBLIC_MESSAGE_SQL}
                ORDER BY e.sequence {order} LIMIT ?4");
            let mut stmt = db.prepare(&sql)?;
            let rows = stmt.query_map(params![session, at, cap, limit], |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, Option<String>>(2)?,
                    row.get::<_, String>(3)?,
                ))
            })?;
            for row in rows {
                originals.push(row?);
            }
        }
        // Drop all statements before opening any files. Keep the selected
        // message and its nearest neighbors within a small response budget.
        originals.sort_by_key(|(sequence, ..)| sequence.abs_diff(at));
        let mut events = Vec::new();
        let mut remaining = 24_000;
        let mut truncated = false;
        for (sequence, occurred_at, run, raw) in originals {
            let payload: Value =
                serde_json::from_str(&raw).map_err(|_| invalid("Invalid history message."))?;
            let (text, missing) = self.content(db, session, &payload)?;
            let offset = if sequence == at {
                q["offset"].as_u64().unwrap_or_default()
            } else {
                0
            };
            let (content, next) = chunk(&text, offset, if sequence == at { 2400 } else { 300 });
            let mut item = json!({"sequence":sequence,"messageId":payload["messageId"],"role":payload["role"],
                "runId":run,"occurredAt":occurred_at,"content":content,"offset":offset,"nextOffset":next});
            if missing {
                item["pasteUnavailable"] = json!(true);
            }
            let bytes = item.to_string().len() + 1;
            if bytes > remaining {
                truncated = true;
                break;
            }
            remaining -= bytes;
            events.push(item);
        }
        if !events.iter().any(|item| item["messageId"] == message) {
            return Err(denied());
        }
        events.sort_by_key(|item| item["sequence"].as_i64());
        let mut result = json!({"sessionId":session,"messageId":message,"view":"around","messages":events,"verifiedRange":"selectedEvents"});
        if truncated {
            result["truncated"] = json!(true);
        }
        Ok(result)
    }
}
