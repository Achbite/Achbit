//! Import only the active conversational prefix. A copied reply is provenance, not
//! a live Provider turn. Never replay a request, grant, run, checkpoint or child.
use super::*;
use std::collections::BTreeMap;

#[derive(Debug, Clone, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct BranchSource {
    pub(crate) session_id: String,
    pub(crate) message_id: String,
    pub(crate) sequence: i64,
    pub(crate) workspaces: BTreeMap<String, String>,
    #[serde(default)]
    pub(crate) deliveries: BTreeMap<String, Value>,
}

pub(crate) struct Delivery {
    pub(crate) id: String,
    pub(crate) artifact: String,
    pub(crate) call: String,
    pub(crate) record: String,
    pub(crate) label: String,
    pub(crate) after: i64,
}

struct Original {
    sequence: i64,
    occurred_at: String,
    run_id: Option<String>,
    payload: Value,
}

fn invalid(reason: &str) -> LocalAgentStoreError {
    LocalAgentStoreError::new("branch_source_invalid", reason)
}

// Read revision intervals even after the selected tip. A message that was replaced
// before the copy commits is not a valid target. Never materialize model receipts.
fn prefix(
    conn: &Connection,
    id: &str,
    message: &str,
) -> Result<Vec<Original>, LocalAgentStoreError> {
    validate_id("sessionId", id)?;
    validate_id("messageId", message)?;
    let read = |e| sql_error("branch_history_read_failed")(e);
    let request = crate::history::user_request_sql("m");
    let mut query = conn.prepare(&format!(
        "WITH revisions(lo,hi) AS MATERIALIZED (
            SELECT json_extract(payload_json,'$.fromSequence'),json_extract(payload_json,'$.throughSequence')
            FROM session_events WHERE session_id=?1 AND event_type='conversation.revised'),
         dispatch(id,owner_run) AS MATERIALIZED (
            SELECT json_extract(payload_json,'$.inputMessageId'),run_id FROM session_events WHERE session_id=?1
            AND event_type='run.started' AND json_extract(payload_json,'$.runtimeSnapshot.projectAssignment') IS NOT NULL),
         private_turns(request_id) AS MATERIALIZED (
            SELECT json_extract(payload_json,'$.providerRequestId') FROM session_events WHERE session_id=?1
            AND event_type='provider.turn.settled' AND json_extract(payload_json,'$.outputAudience')='internal')
         SELECT sequence,occurred_at,run_id,payload_json FROM session_events m
         WHERE session_id=?1 AND event_type='message.committed'
         AND json_extract(payload_json,'$.role') IN ('user','assistant')
         AND (json_extract(m.payload_json,'$.role')='assistant'
           OR json_type(m.payload_json,'$.branchOrigin')='object' OR ({request}) IS NOT 0)
         AND json_type(payload_json,'$.assignmentTaskId') IS NULL
         AND NOT EXISTS(SELECT 1 FROM private_turns WHERE request_id=json_extract(m.payload_json,'$.providerRequestId'))
         AND NOT EXISTS(SELECT 1 FROM revisions WHERE m.sequence BETWEEN lo AND hi)
         AND NOT EXISTS(SELECT 1 FROM dispatch WHERE owner_run=m.run_id OR id=json_extract(m.payload_json,'$.messageId'))
         ORDER BY sequence"
    )).map_err(&read)?;
    let mut rows = query.query([id]).map_err(&read)?;
    let mut originals = Vec::new();
    while let Some(row) = rows.next().map_err(&read)? {
        let raw: String = row.get(3).map_err(&read)?;
        let original = Original {
            sequence: row.get(0).map_err(&read)?,
            occurred_at: row.get(1).map_err(&read)?,
            run_id: row.get(2).map_err(&read)?,
            payload: decode_json(&raw, "branch_message_corrupt")?,
        };
        if original.payload["messageId"] == message {
            if original.payload["role"] != "assistant" {
                return Err(invalid("Select a committed assistant reply."));
            }
            if original.payload.get("branchOrigin").is_none() {
                let settled: bool = conn.query_row(
                    "SELECT EXISTS(SELECT 1 FROM session_events WHERE session_id=?1 AND run_id=?2
                     AND event_type='run.settled' AND sequence>?3)",
                    params![id, original.run_id, original.sequence], |row| row.get(0)
                ).map_err(read)?;
                if !settled {
                    return Err(invalid("Wait for the reply to finish."));
                }
            }
            originals.push(original);
            return Ok(originals);
        }
        originals.push(original);
    }
    Err(invalid(
        "The selected reply is unavailable or has been replaced.",
    ))
}

// Only deliveries explicitly presented in an active run before the selected
// reply qualify. Select the archived version at that point, never today's live
// workspace file or the set of every captured intermediate browser/CLI output.
fn deliveries(
    conn: &Connection,
    id: &str,
    originals: &[Original],
) -> Result<Vec<Delivery>, LocalAgentStoreError> {
    let tip = originals
        .last()
        .ok_or_else(|| invalid("Missing reply."))?
        .sequence;
    let read = |e| sql_error("branch_delivery_read_failed")(e);
    let mut query = conn.prepare(
        "WITH shown AS MATERIALIZED (
           SELECT p.sequence,p.run_id,i.value->>'$.artifactId' artifact,
                  i.value->>'$.deliveryId' delivery,i.value->>'$.label' label
           FROM session_events p, json_each(p.payload_json,'$.items') i
           WHERE p.session_id=?1 AND p.event_type='artifacts.presented' AND p.sequence<?2
             AND NOT EXISTS(SELECT 1 FROM session_events r WHERE r.session_id=?1
               AND r.event_type='conversation.revised' AND p.sequence BETWEEN
               r.payload_json->>'$.fromSequence' AND r.payload_json->>'$.throughSequence'))
         SELECT s.sequence,s.run_id,s.artifact,s.delivery,s.label,t.call_id,t.payload_json->>'$.record.recordId'
         FROM shown s JOIN session_events t ON t.session_id=?1 AND t.event_type='tool.completed'
           AND t.sequence<s.sequence
         JOIN json_each(t.payload_json,'$.record.output.artifacts') a ON a.value->>'$.artifactId'=s.artifact
         WHERE a.value->>'$.contentMode'='fixed' AND NOT EXISTS(SELECT 1 FROM session_events r
           WHERE r.session_id=?1 AND r.event_type='conversation.revised' AND t.sequence BETWEEN
           r.payload_json->>'$.fromSequence' AND r.payload_json->>'$.throughSequence')
         ORDER BY s.sequence"
    ).map_err(&read)?;
    let mut rows = query.query(params![id, tip]).map_err(&read)?;
    let mut result = Vec::new();
    while let Some(row) = rows.next().map_err(&read)? {
        let shown: i64 = row.get(0).map_err(&read)?;
        let run: String = row.get(1).map_err(&read)?;
        let Some(reply) = originals.iter().find(|m| {
            m.sequence > shown
                && m.run_id.as_ref() == Some(&run)
                && m.payload["role"] == "assistant"
        }) else {
            continue;
        };
        result.push(Delivery {
            artifact: row.get(2).map_err(&read)?,
            id: row.get(3).map_err(&read)?,
            label: row.get(4).map_err(&read)?,
            call: row.get(5).map_err(&read)?,
            record: row.get(6).map_err(&read)?,
            after: reply.sequence,
        });
    }
    Ok(result)
}

impl LocalAgentJournal {
    pub(crate) fn branch_references(
        &self,
        id: &str,
        message: &str,
    ) -> Result<(BranchSource, Vec<Value>, String, Vec<Delivery>), LocalAgentStoreError> {
        let conn = self.lock()?;
        let originals = prefix(&conn, id, message)?;
        let sequence = originals
            .last()
            .ok_or_else(|| invalid("Missing reply"))?
            .sequence;
        let references = originals
            .iter()
            .flat_map(|row| {
                row.payload["filesystemReferences"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .cloned()
            })
            .collect();
        let title = originals
            .iter()
            .filter(|item| item.payload["role"] == "user")
            .filter_map(|item| item.payload["content"].as_str())
            .find(|s| !s.trim().is_empty())
            .unwrap_or(message);
        let title = crate::conversation_catalog::automatic_conversation_title(title)
            .chars()
            .filter(|c| !c.is_control())
            .collect();
        Ok((
            BranchSource {
                session_id: id.into(),
                message_id: message.into(),
                sequence,
                workspaces: BTreeMap::new(),
                deliveries: BTreeMap::new(),
            },
            references,
            title,
            deliveries(&conn, id, &originals)?,
        ))
    }
}

// Keep both the recorded answer token and its human meaning. The question
// and label are inert evidence, with no pending prompt or approval in the copy.
fn answers(
    conn: &Connection,
    source: &BranchSource,
) -> Result<BTreeMap<String, (String, Option<String>)>, LocalAgentStoreError> {
    let read = |e| sql_error("branch_answers_read_failed")(e);
    let mut query=conn.prepare(
        "WITH interactions(kind,payload) AS MATERIALIZED (
           SELECT event_type,payload_json FROM session_events e
           WHERE e.session_id=?1 AND e.sequence<?2 AND e.event_type IN ('interaction.requested','interaction.resolved','input.accepted')
             AND NOT EXISTS(SELECT 1 FROM session_events r WHERE r.session_id=?1 AND r.event_type='conversation.revised'
             AND e.sequence BETWEEN r.payload_json->>'$.fromSequence' AND r.payload_json->>'$.throughSequence'))
         SELECT i.payload->>'$.messageId', q.payload->>'$.prompt',
           (SELECT option.value->>'$.label' FROM json_each(q.payload,'$.options') option WHERE option.value->>'$.id'=a.payload->>'$.response')
         FROM interactions a JOIN interactions q ON q.kind='interaction.requested'
            AND q.payload->>'$.interactionId'=a.payload->>'$.interactionId'
         JOIN interactions i ON i.kind='input.accepted' AND i.payload->>'$.commandId'=a.payload->>'$.commandId'
         WHERE a.kind='interaction.resolved'"
    ).map_err(&read)?;
    let rows = query
        .query_map(params![source.session_id, source.sequence], |r| {
            Ok((r.get(0)?, (r.get(1)?, r.get(2)?)))
        })
        .map_err(&read)?;
    rows.collect::<Result<_, _>>().map_err(read)
}

impl BranchSource {
    pub(super) fn copy_messages(
        &self,
        tx: &Transaction<'_>,
        destination: &str,
    ) -> Result<(), LocalAgentStoreError> {
        let originals = prefix(tx, &self.session_id, &self.message_id)?;
        if self.session_id == destination
            || originals.last().map(|o| o.sequence) != Some(self.sequence)
        {
            return Err(invalid("The selected reply changed."));
        }
        let mut replies = answers(tx, self)?;
        let mut presented = BTreeMap::<i64, Vec<Value>>::new();
        for delivery in deliveries(tx, &self.session_id, &originals)? {
            let file = self
                .deliveries
                .get(&delivery.artifact)
                .ok_or_else(|| invalid("Missing archived delivery."))?;
            let refs = presented.entry(delivery.after).or_default();
            if !refs.contains(file) {
                refs.push(file.clone());
            }
        }
        let mut insert = tx.prepare(
            "INSERT INTO session_events(session_id,sequence,event_id,event_type,run_id,payload_json,occurred_at)
             VALUES (?1,?2,?3,'message.committed',?4,?5,?6)"
        ).map_err(sql_error("branch_prepare_failed"))?;
        for (index, original) in originals.into_iter().enumerate() {
            let mut payload = original.payload;
            let assistant = payload["role"] == "assistant";
            // These are display keys only. No run.started, model turn, usage or
            // permission event exists in the destination for an imported message.
            let key = assistant.then(|| format!("branch-reply:{}", original.sequence));
            if let Some(key) = &key {
                payload["providerRequestId"] = json!(key);
            }
            if let Some(refs) = payload
                .get_mut("filesystemReferences")
                .and_then(Value::as_array_mut)
            {
                for reference in refs {
                    let from = required_string(reference, "workspaceId")?;
                    if let Some(to) = self.workspaces.get(from) {
                        validate_id("workspaceId", to)?;
                        reference["workspaceId"] = json!(to);
                    }
                }
            }
            if let Some(mut extra) = presented.remove(&original.sequence) {
                if payload.get("filesystemReferences").is_none() {
                    payload["filesystemReferences"] = json!([]);
                }
                payload["filesystemReferences"]
                    .as_array_mut()
                    .ok_or_else(|| invalid("Invalid file list."))?
                    .append(&mut extra);
            }
            let fields = payload
                .as_object_mut()
                .ok_or_else(|| invalid("Invalid original message."))?;
            let previous_origin = fields.remove("branchOrigin");
            fields.remove("pluginSelections");
            fields.remove("guidanceReferences");
            let mut checked =
                json!({"sessionId":destination,"type":"message.committed","payload":payload});
            if let Some(key) = &key {
                checked["runId"] = json!(key);
            }
            validate_new_event(&checked, false)?;
            // A normal client append cannot forge this field. Only a validated
            // copy from the immutable source journal can carry it.
            payload["branchOrigin"] = json!({
                "sessionId":self.session_id, "sequence":original.sequence,
                "messageId":payload["messageId"], "tip":original.sequence == self.sequence,
            });
            // Deep branches de-duplicate copied user requests by their first
            // source. Assistant replies point to the selected immediate parent.
            if !assistant {
                if let Some(origin) = previous_origin {
                    payload["branchOrigin"] = origin;
                } else if let Some((question, choice)) =
                    replies.remove(required_string(&payload, "messageId")?)
                {
                    payload["branchOrigin"]["question"] = json!(question);
                    if let Some(choice) = choice {
                        payload["branchOrigin"]["choice"] = json!(choice);
                    }
                }
            }
            insert
                .execute(params![
                    destination,
                    (index + 2) as i64,
                    random_id("event")?,
                    key,
                    encode_json(&payload, "branch_encode_failed")?,
                    original.occurred_at
                ])
                .map_err(sql_error("branch_message_copy_failed"))?;
        }
        Ok(())
    }

    pub(crate) fn record_lineage(
        &self,
        tx: &Transaction<'_>,
        destination: &str,
    ) -> Result<(), String> {
        let sql = |e: rusqlite::Error| e.to_string();
        let parent: Option<String> = tx
            .query_row(
                "SELECT lineage_json FROM session_branches WHERE session_id=?1",
                [&self.session_id],
                |row| row.get(0),
            )
            .optional()
            .map_err(sql)?;
        let mut lineage =
            vec![json!({"sessionId":self.session_id,"throughSequence":self.sequence})];
        if let Some(parent) = parent {
            lineage.extend(serde_json::from_str::<Vec<Value>>(&parent).map_err(|e| e.to_string())?);
        }
        tx.execute("INSERT INTO session_branches(session_id,source_session_id,source_message_id,source_sequence,lineage_json)
            VALUES(?1,?2,?3,?4,?5)", params![destination,self.session_id,self.message_id,self.sequence,json!(lineage).to_string()]).map_err(sql)?;
        tx.execute(
            "INSERT OR IGNORE INTO history_disabled_sessions(session_id)
            SELECT ?1 FROM history_disabled_sessions WHERE session_id=?2",
            params![destination, self.session_id],
        )
        .map_err(sql)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn source() -> BranchSource {
        BranchSource {
            session_id: "session:source".into(),
            message_id: "answer".into(),
            sequence: 9,
            deliveries: BTreeMap::new(),
            workspaces: BTreeMap::from([("private-id".into(), "copy-id".into())]),
        }
    }

    fn example() -> Connection {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(SESSION_STORE_SCHEMA).unwrap();
        for id in ["session:source", "session:next", "session:last"] {
            db.execute(
                "INSERT INTO sessions(session_id,display_title,created_at) VALUES(?1,'name','now')",
                [id],
            )
            .unwrap();
            db.execute("INSERT INTO session_events(session_id,sequence,event_id,event_type,payload_json,occurred_at)
                VALUES(?1,1,?1,'session.created','{}','now')",[id]).unwrap();
        }
        let facts = [
            (
                "message.committed",
                json!({"messageId":"old","role":"user","content":"edited away"}),
            ),
            (
                "conversation.revised",
                json!({"fromSequence":2,"throughSequence":2}),
            ),
            (
                "message.committed",
                json!({"messageId":"request","role":"user","content":"keep this",
                "filesystemReferences":[{"referenceId":"pasted","workspaceId":"private-id","kind":"file",
                  "logicalPath":"user-input.txt","displayName":"sample","source":"pastedText","byteLength":7,"mediaType":"text/plain"}]}),
            ),
            ("approval.resolved", json!({"decision":"allow"})),
            (
                "provider.turn.settled",
                json!({"providerRequestId":"p1","outputAudience":"internal"}),
            ),
            (
                "message.committed",
                json!({"messageId":"hidden","role":"assistant","providerRequestId":"p1","content":"internal"}),
            ),
            (
                "provider.turn.settled",
                json!({"providerRequestId":"p2","outputAudience":"user"}),
            ),
            (
                "message.committed",
                json!({"messageId":"answer","role":"assistant","providerRequestId":"p2","content":"reply"}),
            ),
            ("run.settled", json!({"outcome":"completed"})),
            (
                "message.committed",
                json!({"messageId":"later","role":"user","content":"later"}),
            ),
            (
                "context.compacted",
                json!({"summary":"later conclusion","coveredThroughSequence":11}),
            ),
        ];
        for (offset, (kind, payload)) in facts.iter().enumerate() {
            db.execute("INSERT INTO session_events(session_id,sequence,event_id,event_type,run_id,payload_json,occurred_at)
                VALUES('session:source',?1,?2,?3,'run:source',?4,'first-time')",params![(offset+2) as i64,format!("event:{offset}"),kind,payload.to_string()]).unwrap();
        }
        db
    }

    #[test]
    fn independent_branches_preserve_only_visible_prefix_and_rebind_resources() {
        let mut db = example();
        let tx = db.transaction().unwrap();
        source().copy_messages(&tx, "session:next").unwrap();
        let copied = prefix(&tx, "session:next", "answer").unwrap();
        assert_eq!(copied.len(), 2);
        assert_eq!(copied[0].payload["messageId"], "request");
        assert_eq!(
            copied[0].payload["filesystemReferences"][0]["workspaceId"],
            "copy-id"
        );
        assert_eq!(copied[1].payload["branchOrigin"]["tip"], true);
        assert_eq!(copied[1].occurred_at, "first-time");
        assert_eq!(copied[1].run_id.as_deref(), Some("branch-reply:9"));
        assert!(prefix(&tx, "session:source", "hidden").is_err());
        assert!(prefix(&tx, "session:source", "request").is_err());
        let fork = BranchSource {
            session_id: "session:next".into(),
            message_id: "answer".into(),
            sequence: 3,
            deliveries: BTreeMap::new(),
            workspaces: BTreeMap::from([("copy-id".into(), "last-id".into())]),
        };
        fork.copy_messages(&tx, "session:last").unwrap();
        tx.execute(
            "DELETE FROM sessions WHERE session_id IN ('session:source','session:next')",
            [],
        )
        .unwrap();
        let retained = prefix(&tx, "session:last", "answer").unwrap();
        assert_eq!(
            retained[0].payload["branchOrigin"]["sessionId"],
            "session:source"
        );
        assert_eq!(
            retained[1].payload["branchOrigin"]["sessionId"],
            "session:next"
        );
        let count: i64 = tx
            .query_row("SELECT count(*) FROM session_events", [], |row| row.get(0))
            .unwrap();
        assert_eq!(count, 3);
    }

    #[test]
    fn old_and_current_assignments_never_become_branch_messages_or_targets() {
        for assignment in [json!({"id":"old"}), json!(true)] {
            let mut db = example();
            let tx = db.transaction().unwrap();
            for (seq, kind, payload, run) in [
                (
                    5,
                    "message.committed",
                    json!({"messageId":"assignment","role":"user","content":"assigned"}),
                    None,
                ),
                (
                    6,
                    "run.started",
                    json!({"inputMessageId":"assignment","runtimeSnapshot":{"projectAssignment":assignment}}),
                    Some("run:dispatch"),
                ),
                (
                    7,
                    "message.committed",
                    json!({"messageId":"follow","role":"user","content":"worker"}),
                    Some("run:dispatch"),
                ),
                (
                    8,
                    "message.committed",
                    json!({"messageId":"private","role":"assistant","providerRequestId":"private","content":"member"}),
                    Some("run:dispatch"),
                ),
                (
                    12,
                    "run.settled",
                    json!({"outcome":"completed"}),
                    Some("run:dispatch"),
                ),
            ] {
                tx.execute("UPDATE session_events SET event_type=?1,payload_json=?2,run_id=?3 WHERE sequence=?4",params![kind,payload.to_string(),run,seq]).unwrap();
            }
            assert!(prefix(&tx, "session:source", "private").is_err());
            source().copy_messages(&tx, "session:next").unwrap();
            let copied = prefix(&tx, "session:next", "answer").unwrap();
            assert_eq!(copied.len(), 2);
            assert_eq!(copied[0].payload["messageId"], "request");
            assert_eq!(copied[1].payload["messageId"], "answer");
        }
    }

    #[test]
    fn fixed_delivery_is_selected_from_the_visible_turn_only() {
        let mut db = example();
        let tx = db.transaction().unwrap();
        let files = json!({"record":{"recordId":"record:one","output":{"artifacts":[
            {"artifactId":"artifact:one","contentMode":"fixed"},
            {"artifactId":"artifact:unpublished","contentMode":"fixed"},
            {"artifactId":"artifact:live","contentMode":"live"}]}}});
        let shown = json!({"items":[
            {"artifactId":"artifact:one","deliveryId":"delivery:one","label":"First version"},
            {"artifactId":"artifact:live","deliveryId":"delivery:live","label":"Not a fixed snapshot"}]});
        tx.execute("UPDATE session_events SET event_type='tool.completed',call_id='call:one',payload_json=?1 WHERE sequence=5",[files.to_string()]).unwrap();
        tx.execute("UPDATE session_events SET event_type='artifacts.presented',payload_json=?1 WHERE sequence IN(8,12)",[shown.to_string()]).unwrap();
        let mut branch = source();
        let selected = deliveries(
            &tx,
            &branch.session_id,
            &prefix(&tx, &branch.session_id, &branch.message_id).unwrap(),
        )
        .unwrap();
        assert_eq!(selected.len(), 1);
        assert_eq!(selected[0].artifact, "artifact:one");
        assert!(branch.copy_messages(&tx, "session:next").is_err());
        branch.deliveries.insert("artifact:one".into(),json!({"referenceId":"ref:report","workspaceId":"report-id","kind":"file",
                "logicalPath":"result.pdf","displayName":"First version","byteLength":30,"mediaType":"application/pdf"}));
        branch.copy_messages(&tx, "session:next").unwrap();
        let copied = prefix(&tx, "session:next", "answer").unwrap();
        assert_eq!(
            copied[1].payload["filesystemReferences"][0]["workspaceId"],
            "report-id"
        );
        assert_eq!(
            copied[1].payload["filesystemReferences"]
                .as_array()
                .unwrap()
                .len(),
            1
        );
    }

    #[test]
    fn copied_answer_has_an_inert_label_and_keeps_its_original_id() {
        let mut db = example();
        let tx = db.transaction().unwrap();
        for (seq, kind, payload) in [
            (
                2,
                "interaction.requested",
                json!({"interactionId":"q","prompt":"Pick an option","options":[{"id":"id1","label":"Only local"}]}),
            ),
            (
                3,
                "input.accepted",
                json!({"commandId":"c","messageId":"request"}),
            ),
            (
                4,
                "interaction.resolved",
                json!({"commandId":"c","interactionId":"q","response":"id1"}),
            ),
            (
                5,
                "message.committed",
                json!({"role":"user","messageId":"request","content":"id1"}),
            ),
        ] {
            tx.execute(
                "UPDATE session_events SET event_type=?1,payload_json=?2 WHERE sequence=?3",
                params![kind, payload.to_string(), seq],
            )
            .unwrap();
        }
        source().copy_messages(&tx, "session:next").unwrap();
        let copied = prefix(&tx, "session:next", "answer").unwrap();
        assert_eq!(copied[0].payload["content"], "id1");
        assert_eq!(
            copied[0].payload["branchOrigin"]["question"],
            "Pick an option"
        );
        assert_eq!(copied[0].payload["branchOrigin"]["choice"], "Only local");
    }

    #[test]
    fn a_replaced_or_unsettled_tip_cannot_publish_a_partial_branch() {
        let mut db = example();
        let tx = db.transaction().unwrap();
        let mut stale = source();
        stale.sequence = 8;
        assert!(stale.copy_messages(&tx, "session:next").is_err());
        tx.execute(
            "DELETE FROM session_events WHERE event_type='run.settled'",
            [],
        )
        .unwrap();
        assert!(source().copy_messages(&tx, "session:next").is_err());
        tx.execute("INSERT INTO session_events(session_id,sequence,event_id,event_type,payload_json,occurred_at)
            VALUES('session:source',13,'revise','conversation.revised','{\"fromSequence\":4,\"throughSequence\":12}','now')",[]).unwrap();
        assert!(source().copy_messages(&tx, "session:next").is_err());
        let count: i64 = tx
            .query_row(
                "SELECT count(*) FROM session_events WHERE session_id='session:next'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(count, 1);
    }

    #[test]
    fn source_deletion_keeps_lineage_and_inherited_opt_out() {
        let mut db = Connection::open_in_memory().unwrap();
        db.execute_batch(include_str!(
            "../../../../contracts/agent-runtime/catalog.sql"
        ))
        .unwrap();
        db.execute_batch(include_str!(
            "../../../../contracts/agent-runtime/session-branches.sql"
        ))
        .unwrap();
        db.execute_batch(include_str!(
            "../../../../contracts/agent-runtime/history-catalog.sql"
        ))
        .unwrap();
        let tx = db.transaction().unwrap();
        for id in ["session:source", "session:next"] {
            tx.execute("INSERT INTO session_catalog(session_id,title,workspace_bindings_json,created_at,updated_at)
                VALUES(?1,'name','[]','now','now')",[id]).unwrap();
        }
        tx.execute(
            "INSERT INTO history_disabled_sessions(session_id) VALUES('session:source')",
            [],
        )
        .unwrap();
        source().record_lineage(&tx, "session:next").unwrap();
        tx.execute(
            "DELETE FROM session_catalog WHERE session_id='session:source'",
            [],
        )
        .unwrap();
        let lineage:String=tx.query_row("SELECT lineage_json FROM session_branches JOIN history_disabled_sessions USING(session_id)
            WHERE session_id='session:next'",[],|row|row.get(0)).unwrap();
        let ancestors = serde_json::from_str::<Value>(&lineage).unwrap();
        assert_eq!(ancestors[0]["throughSequence"], 9);
    }

    #[test]
    fn branch_before_a_correction_keeps_only_verified_originals_after_source_deletion() {
        let mut db = example();
        let tx = db.transaction().unwrap();
        tx.execute(
            "DELETE FROM session_events WHERE session_id='session:source' AND sequence>1",
            [],
        )
        .unwrap();
        let events = [
            (
                "input.accepted",
                None,
                json!({"messageId":"question","text":"original"}),
            ),
            (
                "message.committed",
                None,
                json!({"messageId":"question","role":"user","content":"original"}),
            ),
            (
                "run.started",
                Some("run:source"),
                json!({"inputMessageId":"question"}),
            ),
            (
                "context.compacted",
                Some("run:source"),
                json!({"summary":"first summary"}),
            ),
            (
                "input.accepted",
                None,
                json!({"messageId":"replaced","text":"real"}),
            ),
            (
                "message.committed",
                Some("run:source"),
                json!({"messageId":"replaced","role":"user","content":"forged"}),
            ),
            (
                "context.compacted",
                Some("run:source"),
                json!({"summary":"second summary"}),
            ),
            (
                "message.committed",
                Some("run:source"),
                json!({"messageId":"answer","role":"assistant","providerRequestId":"first","content":"early answer"}),
            ),
            (
                "input.accepted",
                None,
                json!({"messageId":"fix","text":"correction"}),
            ),
            (
                "message.committed",
                Some("run:source"),
                json!({"messageId":"fix","role":"user","content":"correction"}),
            ),
            (
                "approval.resolved",
                Some("run:source"),
                json!({"decision":"allow"}),
            ),
            (
                "agent.task.created",
                Some("run:source"),
                json!({"taskId":"late"}),
            ),
            (
                "message.committed",
                Some("run:source"),
                json!({"messageId":"final","role":"assistant","providerRequestId":"last","content":"corrected answer"}),
            ),
            (
                "run.settled",
                Some("run:source"),
                json!({"outcome":"completed","finalMessageId":"final"}),
            ),
        ];
        for (offset, (kind, run, payload)) in events.iter().enumerate() {
            tx.execute("INSERT INTO session_events(session_id,sequence,event_id,event_type,run_id,payload_json,occurred_at)
                VALUES('session:source',?1,?2,?3,?4,?5,'now')",params![(offset+2) as i64,format!("event:{offset}"),kind,run,payload.to_string()]).unwrap();
        }
        source().copy_messages(&tx, "session:next").unwrap();
        tx.execute("DELETE FROM sessions WHERE session_id='session:source'", [])
            .unwrap();
        let copied = prefix(&tx, "session:next", "answer").unwrap();
        assert_eq!(
            copied
                .iter()
                .map(|row| row.payload["content"].as_str().unwrap())
                .collect::<Vec<_>>(),
            ["original", "early answer"]
        );
        assert_eq!(
            tx.query_row(
                "SELECT count(*) FROM session_events WHERE session_id='session:next'",
                [],
                |row| row.get::<_, i64>(0)
            )
            .unwrap(),
            3
        );
    }
}
