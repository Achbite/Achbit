use super::*;

/// User strings never enter MATCH as FTS operators. Quoting a multiword
/// expression requires adjacent terms; unquoted words are combined with AND.
fn expression(query: &str) -> Result<String> {
    if query.chars().count() > 240 {
        return Err(invalid("Use 240 characters or fewer."));
    }
    let mut clauses = Vec::new();
    for (index, segment) in query.split('"').enumerate() {
        if index % 2 == 1 {
            let phrase = index::tokens(segment);
            if !phrase.is_empty() {
                clauses.push(format!("\"{phrase}\""));
            }
        } else {
            for word in segment.split_whitespace() {
                let terms = index::tokens(word);
                if !terms.is_empty() {
                    let suffix = if terms.ends_with(|c: char| c.is_ascii_alphanumeric()) {
                        "*"
                    } else {
                        ""
                    };
                    clauses.push(format!("\"{terms}\"{suffix}"));
                }
            }
        }
    }
    if clauses.is_empty() {
        return Err(invalid("Supply one or more search terms."));
    }
    Ok(clauses.join(" AND "))
}

fn snippet(text: &str, query: &str) -> String {
    let lower = text.to_ascii_lowercase();
    let location = query
        .split_whitespace()
        .filter_map(|word| {
            let needle = word.trim_matches('"').to_ascii_lowercase();
            (!needle.is_empty()).then(|| lower.find(&needle)).flatten()
        })
        .min()
        .unwrap_or(0);
    let begin = text[..location]
        .char_indices()
        .rev()
        .nth(48)
        .map(|(idx, _)| idx)
        .unwrap_or(0);
    let excerpt = text[begin..].chars().take(180).collect::<String>();
    format!(
        "{}{}{}",
        if begin > 0 { "…" } else { "" },
        excerpt,
        if begin + excerpt.len() < text.len() {
            "…"
        } else {
            ""
        }
    )
}

// The journal stores epoch milliseconds. Accept ISO dates from model clients
// and decimal timestamps returned in a previous page without timezone guesses.
fn timestamp(db: &Connection, value: &Value) -> Result<Option<i64>> {
    if value.is_null() {
        return Ok(None);
    }
    let text = value
        .as_str()
        .ok_or_else(|| invalid("Expected a UTC date or millisecond timestamp."))?;
    if let Ok(ms) = text.parse::<i64>() {
        return Ok(Some(ms));
    }
    let ms: Option<i64> = db.query_row(
        "SELECT CAST(round(unixepoch(?1,'subsec')*1000) AS INTEGER)",
        [text],
        |row| row.get(0),
    )?;
    ms.map(Some)
        .ok_or_else(|| invalid("Invalid timestamp. Supply an ISO date or epoch milliseconds."))
}

impl History {
    pub(super) fn search(&self, db: &Connection, caller: Option<&str>, q: &Value) -> Result<Value> {
        let query = id(q, "query")?;
        let terms = expression(query)?;
        if !ready(db)? {
            return Ok(json!({"hits":[],"indexing":true}));
        }
        let since = timestamp(db, &q["since"])?;
        let until = timestamp(db, &q["until"])?;
        if matches!((since,until),(Some(a),Some(b)) if a >= b) {
            return Err(invalid("since must be before until."));
        }
        let limit = q["limit"]
            .as_i64()
            .unwrap_or(8)
            .clamp(1, if caller.is_some() { 20 } else { 50 });
        let offset = q["offset"].as_i64().unwrap_or(0).max(0);
        // Older projections could index a user row with a dangling run ID.
        let started = policy::user_run_sql("h");
        let sql=format!("WITH eligible AS (
            SELECT h.session_id,h.sequence,h.message_id,h.run_id,h.occurred_at,target.title,
                   ifnull(r.failed,0) failed,r.outcome,r.profile_id,
                   row_number() OVER(PARTITION BY h.origin ORDER BY
                       (:caller IS NULL AND a.session_id IS NOT NULL),h.run_id IS NULL,h.id) duplicate
            FROM history_user_fts
            JOIN history_locations h ON h.id=history_user_fts.rowid
            JOIN directory.session_catalog target ON target.session_id=h.session_id
            LEFT JOIN directory.session_archives a ON a.session_id=h.session_id
            LEFT JOIN history_runs r ON r.session_id=h.session_id AND r.run_id=h.run_id
            WHERE history_user_fts MATCH :terms
              AND (h.run_id IS NULL OR {started})
              AND (:project IS NULL OR target.project_id=:project)
              AND (:failed IS NULL OR ifnull(r.failed,0)=:failed)
              AND (:profile IS NULL OR r.profile_id=:profile)
              AND (:outcome IS NULL OR r.outcome=:outcome)
              AND (:since IS NULL OR (CASE WHEN instr(h.occurred_at,'-')>0 THEN round(unixepoch(h.occurred_at,'subsec')*1000)
                                           ELSE CAST(h.occurred_at AS INTEGER) END)>=:since)
              AND (:until IS NULL OR (CASE WHEN instr(h.occurred_at,'-')>0 THEN round(unixepoch(h.occurred_at,'subsec')*1000)
                                           ELSE CAST(h.occurred_at AS INTEGER) END)<:until)
              AND NOT EXISTS(SELECT 1 FROM directory.session_family_cleanup d WHERE d.session_id=h.session_id)
              AND (:caller IS NULL OR (target.session_id<>:caller AND ({})))
        ) SELECT session_id,sequence,message_id,run_id,occurred_at,title,failed,outcome,profile_id FROM eligible
          WHERE duplicate=1 ORDER BY occurred_at DESC,session_id DESC,sequence DESC LIMIT :limit OFFSET :offset",
          policy::ELIGIBLE);
        let mut statement = db.prepare(&sql)?;
        let mut rows=statement.query(rusqlite::named_params!{
            ":terms":terms, ":caller":caller, ":project":q["projectId"].as_str(),":failed":q["failed"].as_bool(),
            ":profile":q["profileId"].as_str(),":outcome":q["outcome"].as_str(),":since":since,":until":until,
            ":limit":limit+1,":offset":offset})?;
        let mut matches = Vec::new();
        while let Some(row) = rows.next()? {
            matches.push(
                json!({"sessionId":row.get::<_,String>(0)?,"sequence":row.get::<_,i64>(1)?,
                "messageId":row.get::<_,String>(2)?,"runId":row.get::<_,Option<String>>(3)?,
                "occurredAt":row.get::<_,String>(4)?,"title":row.get::<_,String>(5)?,
                "failed":row.get::<_,bool>(6)?,"outcome":row.get::<_,Option<String>>(7)?,
                "profileId":row.get::<_,Option<String>>(8)?}),
            );
        }
        drop(rows);
        let mut hits = Vec::new();
        let mut used = 0;
        let mut next = None;
        for (position, mut hit) in matches.into_iter().enumerate() {
            if hits.len() >= limit as usize {
                next = Some(offset + position as i64);
                break;
            }
            let target = id(&hit, "sessionId")?;
            let message = id(&hit, "messageId")?;
            let Some(raw)=db.query_row("SELECT e.payload_json FROM history_locations h JOIN session_events e
                ON e.session_id=h.session_id AND e.sequence=h.sequence WHERE h.session_id=?1 AND h.message_id=?2
                AND h.sequence=?3",params![target,message,hit["sequence"].as_i64()],|r|r.get::<_,String>(0)).optional()?
                else {continue;};
            let payload =
                serde_json::from_str(&raw).map_err(|_| invalid("Invalid history message."))?;
            let (text, missing) = self.content(db, target, &payload)?;
            hit["snippet"] = json!(snippet(&text, query));
            if missing {
                hit["pasteUnavailable"] = json!(true);
            }
            used += hit.to_string().len();
            if used > 24_576 && !hits.is_empty() {
                next = Some(offset + position as i64);
                break;
            }
            hits.push(hit);
        }
        // Revalidate after loading snippets, including potentially slow paste files.
        // This short transaction does not span file IO or calls to Session.
        let tx = db.unchecked_transaction()?;
        for hit in &mut hits {
            let target = id(hit, "sessionId")?;
            let archived: Option<bool> = tx.query_row(
                "SELECT a.session_id IS NOT NULL FROM history_locations h JOIN directory.session_catalog s USING(session_id)
                 LEFT JOIN directory.session_archives a USING(session_id)
                 LEFT JOIN directory.session_family_cleanup d USING(session_id)
                 WHERE h.session_id=?1 AND h.sequence=?2 AND h.message_id=?3 AND d.session_id IS NULL
                   AND (?4 IS NULL OR s.project_id=?4)",
                params![target,hit["sequence"].as_i64(),id(hit,"messageId")?,q["projectId"].as_str()], |row|row.get(0)).optional()?;
            let archived = archived.ok_or_else(denied)?;
            if let Some(caller) = caller {
                if !policy::discoverable(&tx, caller, target)? {
                    return Err(denied());
                }
            } else if archived {
                hit["archived"] = json!(true);
            }
        }
        let mut result = json!({"hits":hits,"indexing":policy::indexing(&tx)?});
        tx.commit()?;
        if let Some(next) = next {
            result["nextOffset"] = json!(next);
        }
        Ok(result)
    }
}
