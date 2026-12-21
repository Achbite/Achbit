use super::*;

pub(super) fn insert_event(
    transaction: &Transaction<'_>,
    snapshots: &context_storage::SnapshotCache,
    event: ValidatedNewEvent<'_>,
) -> Result<Value, LocalAgentStoreError> {
    let ValidatedNewEvent(event) = event;
    validate_event_references(transaction, event)?;
    let session_id = required_string(event, "sessionId")?;
    let event_type = required_string(event, "type")?;
    let sequence: i64 = transaction
        .query_row(
            "SELECT COALESCE(MAX(sequence), 0) + 1 FROM session_events WHERE session_id=?1",
            params![session_id],
            |row| row.get(0),
        )
        .map_err(sql_error("session_event_sequence_failed"))?;
    let event_id = random_id("event")?;
    let occurred_at = crate::now_text();
    let payload = event.get("payload").expect("validated payload");
    let encoded = encode_json(payload, "session_event_encode_failed")?;
    let encoded = if event_type == "context.composed" {
        context_storage::encode(transaction, snapshots, session_id, sequence, encoded)?
    } else {
        encoded
    };
    transaction
        .execute(
            "INSERT INTO session_events(
                 session_id, sequence, event_id, event_type, run_id, call_id,
                 payload_json, occurred_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                session_id,
                sequence,
                event_id,
                event_type,
                event.get("runId").and_then(Value::as_str),
                event.get("callId").and_then(Value::as_str),
                encoded,
                occurred_at,
            ],
        )
        .map_err(sql_error("session_event_append_failed"))?;
    let mut committed = event.clone();
    committed["schemaVersion"] = json!(EVENT_VERSION);
    committed["eventId"] = json!(event_id);
    committed["sequence"] = json!(sequence);
    committed["occurredAt"] = json!(occurred_at);
    Ok(committed)
}

fn validate_event_references(
    transaction: &Transaction<'_>,
    event: &Value,
) -> Result<(), LocalAgentStoreError> {
    let session_id = required_string(event, "sessionId")?;
    if let Some(run_id) = event.get("runId").and_then(Value::as_str) {
        if event["type"] != "run.started" {
            let exists: bool = transaction.query_row(
                "SELECT EXISTS(SELECT 1 FROM session_events WHERE session_id=?1 AND run_id=?2 AND event_type='run.started')",
                params![session_id, run_id], |row| row.get(0),
            ).map_err(sql_error("session_event_reference_read_failed"))?;
            if !exists {
                return Err(LocalAgentStoreError::new(
                    "session_event_run_missing",
                    "Session event references an unknown run.",
                ));
            }
        }
    }
    if matches!(
        event["type"].as_str(),
        Some(
            "tool.started"
                | "tool.completed"
                | "process.updated"
                | "tool.input-rejected"
                | "tool.interrupted"
                | "tool.not-executed"
                | "approval.requested"
                | "approval.resolved"
                | "plan.confirmed"
                | "plan.revision.requested"
                | "plan.cancelled"
        )
    ) {
        let exists: bool = transaction.query_row(
            "SELECT EXISTS(SELECT 1 FROM session_events WHERE session_id=?1 AND run_id=?2 AND call_id=?3)",
            params![session_id, event["runId"].as_str(), event["callId"].as_str()], |row| row.get(0),
        ).map_err(sql_error("session_event_reference_read_failed"))?;
        if !exists {
            return Err(LocalAgentStoreError::new(
                "session_event_call_missing",
                "Session event references an unknown call.",
            ));
        }
    }
    if event["type"] == "session.plugins.requested" {
        let exists: bool = transaction.query_row(
            "SELECT EXISTS(SELECT 1 FROM session_events WHERE session_id=?1 AND run_id=?2 AND event_type='context.composed'
             AND json_extract(payload_json, '$.providerRequestId')=?3 AND json_extract(payload_json, '$.purpose')='agent')",
            params![session_id, event["runId"].as_str(), event["payload"]["providerRequestId"].as_str()], |row| row.get(0),
        ).map_err(sql_error("session_event_reference_read_failed"))?;
        if !exists {
            return Err(LocalAgentStoreError::new(
                "session_event_request_missing",
                "Missing agent request for plugin activation.",
            ));
        }
    }
    if matches!(
        event["type"].as_str(),
        Some("session.plugins.preparing" | "session.plugins.failed")
    ) {
        let exists: bool = transaction.query_row(
            "SELECT EXISTS(SELECT 1 FROM session_events WHERE session_id=?1 AND run_id=?2 AND call_id=?3 AND event_type='session.plugins.requested')",
            params![session_id, event["runId"].as_str(), event["callId"].as_str()], |row| row.get(0),
        ).map_err(sql_error("session_event_reference_read_failed"))?;
        if !exists {
            return Err(LocalAgentStoreError::new(
                "session_event_call_missing",
                "Missing logical call for plugin activation.",
            ));
        }
    }
    if event["type"] == "interaction.resolved"
        || event["type"] == "input.queued" && event["payload"].get("interactionId").is_some()
    {
        let interaction_id = required_string(&event["payload"], "interactionId")?;
        let exists: bool = transaction.query_row(
            "SELECT EXISTS(SELECT 1 FROM session_events WHERE session_id=?1 AND run_id=?2
             AND event_type='interaction.requested' AND json_extract(payload_json, '$.interactionId')=?3)",
            params![session_id, event["runId"].as_str(), interaction_id], |row| row.get(0),
        ).map_err(sql_error("session_event_reference_read_failed"))?;
        if !exists {
            return Err(LocalAgentStoreError::new(
                "session_event_interaction_missing",
                "Session event references an unknown interaction.",
            ));
        }
    }
    Ok(())
}
