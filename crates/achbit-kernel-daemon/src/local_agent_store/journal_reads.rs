use super::*;

impl LocalAgentJournal {
    /// Only the latest settled batch can still be dispatched. Resolve call identities
    /// through the journal, never from a model-supplied reference or a run-wide cache.
    pub(crate) fn earlier_batch_call(
        &self,
        session: &str,
        run: &str,
        call: &str,
        attempt: &str,
        tool: &str,
        input: &Value,
    ) -> Result<Option<(String, String)>, LocalAgentStoreError> {
        let db = self.lock()?;
        let mut query = db.prepare(
            "WITH latest AS (
                SELECT payload_json AS turn FROM session_events
                WHERE session_id=?1 AND run_id=?2
                  AND event_type IN ('provider.turn.settled','run.host.rebound','run.tools.prepared')
                ORDER BY sequence DESC LIMIT 1
             )
             SELECT ids.value, req.payload_json->>'toolName', req.payload_json->>'attemptId',
                    req.payload_json->>'input' = ?3
             FROM latest CROSS JOIN json_each(turn,'$.orderedCallIds') ids
             LEFT JOIN session_events req ON req.session_id=?1 AND req.call_id=ids.value
                AND req.run_id=?2 AND req.event_type='tool.requested'
             WHERE turn->>'purpose'='agent' AND turn->>'outcome'='completed'
               AND json_array_length(turn,'$.orderedCallIds')>1
             ORDER BY ids.key"
        ).map_err(sql_error("batch_call_lookup_failed"))?;
        let mut rows = query
            .query(params![session, run, input.to_string()])
            .map_err(sql_error("batch_call_lookup_failed"))?;
        let mut earlier = None;
        let mut found = false;
        while let Some(row) = rows.next().map_err(sql_error("batch_call_lookup_failed"))? {
            // Controls, missing proposals and mixed batches are barriers.
            if row.get_ref(1).ok().and_then(|v| v.as_str().ok()) != Some(tool) {
                return Ok(None);
            }
            let id: String = row.get(0).map_err(sql_error("batch_call_lookup_failed"))?;
            let same: bool = row.get(3).map_err(sql_error("batch_call_lookup_failed"))?;
            if id == call {
                if !same || row.get_ref(2).ok().and_then(|v| v.as_str().ok()) != Some(attempt) {
                    return Ok(None);
                }
                found = true;
            } else if !found && same && earlier.is_none() {
                let source_attempt = row.get(2).map_err(sql_error("batch_call_lookup_failed"))?;
                earlier = Some((id, source_attempt));
            }
        }
        Ok(earlier.filter(|_| found))
    }

    #[cfg(test)]
    pub(crate) fn read_events(
        &self,
        session_id: &str,
        after: u64,
    ) -> Result<Vec<Value>, LocalAgentStoreError> {
        self.select_event_rows::<Value>(session_id, after, true, |_, _, raw, restored| {
            serde_json::from_str(restored.as_deref().unwrap_or(raw)).map(Some)
        }).map(|rows| {
            rows.into_iter().map(|row| {
                let mut event = json!({"schemaVersion": row.schema_version,
                    "eventId": row.event_id, "sessionId": row.session_id,
                    "sequence": row.sequence, "occurredAt": row.occurred_at, "type": row.event_type});
                event["payload"] = row.payload;
                if let Some(run) = row.run_id { event["runId"] = json!(run); }
                if let Some(call) = row.call_id { event["callId"] = json!(call); }
                event
            }).collect()
        })
    }

    pub(crate) fn history_version(&self) -> Result<String, LocalAgentStoreError> {
        // data_version observes commits from other connections; total_changes
        // covers this connection's writes. Both counters are connection-local.
        self.lock()?
            .query_row(
                "SELECT data_version, total_changes() FROM pragma_data_version",
                [],
                |row| Ok((row.get::<_, i64>(0)?, row.get::<_, i64>(1)?)),
            )
            .map(|(external, local)| format!("{}:{external}:{local}", self.connection_id))
            .map_err(sql_error("session_read_failed"))
    }

    pub(crate) fn read_events_publication(
        &self,
        session_id: &str,
        after: u64,
    ) -> Result<JournalEventPublication, LocalAgentStoreError> {
        // Stored payloads are already JSON. Validate their syntax and serialize
        // them directly, without constructing and re-encoding a second tree.
        let value = self.select_event_rows(session_id, after, true, |_, _, raw, restored| {
            // Reuse the reconstructed allocation. RawValue validates both paths.
            match restored {
                Some(owned) => serde_json::value::RawValue::from_string(owned),
                None => serde_json::from_str(raw),
            }
            .map(Some)
        })?;
        let permissions = self.permission_model()?.publication(session_id, true);
        Ok(JournalEventPublication {
            value,
            permissions,
            revision: None,
        })
    }

    pub(crate) fn read_message_history(
        &self,
        session_id: &str,
    ) -> Result<JournalEventPublication, LocalAgentStoreError> {
        let mut revision = 0;
        let mut gap = false;
        let mut created = false;
        // Validate every original payload with the same decoder, including rows
        // outside the selected view. Keep syntax errors ahead of replay errors.
        let value =
            self.select_event_rows(session_id, 0, false, |sequence, kind, payload, _| {
                revision += 1;
                gap |= sequence != revision;
                if revision == 1 {
                    created = kind == "session.created";
                }
                // Session owns editing and approval visibility in activeConversationEvents.
                if kind == "provider.turn.settled" {
                    return message_audience(payload);
                }
                if matches!(
                    kind,
                    "session.created"
                        | "run.started"
                        | "conversation.revised"
                        | "message.committed"
                        | "narrative.committed"
                        | "approval.requested"
                        | "approval.resolved"
                        | "approval.revoked"
                ) {
                    return serde_json::from_str(payload).map(Some);
                }
                // Keep corruption diagnostics even for rows outside this view.
                serde_json::from_str::<&serde_json::value::RawValue>(payload).map(|_| None)
            })?;
        let failure = if gap {
            Some("session_event_sequence_gap")
        } else if revision == 0 {
            Some("session_not_found")
        } else if !created {
            Some("session_creation_event_missing")
        } else {
            None
        };
        if let Some(code) = failure {
            return Err(LocalAgentStoreError::new(code, code));
        }
        let permissions = self.permission_model()?.publication(session_id, true);
        Ok(JournalEventPublication {
            value,
            permissions,
            revision: Some(revision),
        })
    }

    fn select_event_rows<Payload>(
        &self,
        session_id: &str,
        after: u64,
        include_contexts: bool,
        mut select: impl FnMut(i64, &str, &str, Option<String>) -> serde_json::Result<Option<Payload>>,
    ) -> Result<Vec<JournalEvent<Payload>>, LocalAgentStoreError> {
        validate_id("sessionId", session_id)?;
        let connection = self.lock()?;
        let exists: bool = connection
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM sessions WHERE session_id=?1)",
                params![session_id],
                |row| row.get(0),
            )
            .map_err(sql_error("session_read_failed"))?;
        if !exists {
            return Err(LocalAgentStoreError::new(
                "session_not_found",
                "Session not found.",
            ));
        }
        let mut statement = connection
            .prepare(
                "SELECT sequence, event_id, event_type, occurred_at, run_id, call_id, payload_json
                 FROM session_events
                 WHERE session_id=?1 AND sequence>?2 ORDER BY sequence ASC",
            )
            .map_err(sql_error("session_event_read_prepare_failed"))?;
        let after = i64::try_from(after).unwrap_or(i64::MAX);
        let read_error = |error| sql_error("session_event_read_failed")(error);
        let mut rows = statement
            .query(params![session_id, after])
            .map_err(&read_error)?;
        let mut contexts = context_storage::Reader::new(&self.context_snapshots);
        let mut events = Vec::new();
        while let Some(row) = rows.next().map_err(&read_error)? {
            // Borrow the payload from the active SQLite row. In particular, an ignored
            // context receipt need not allocate either a String or an owned RawValue.
            let payload = row
                .get_ref(6)
                .and_then(|value| Ok(value.as_str()?))
                .map_err(&read_error)?;
            let sequence = row.get(0).map_err(&read_error)?;
            let event_id = row.get(1).map_err(&read_error)?;
            let event_type: String = row.get(2).map_err(&read_error)?;
            let occurred_at = row.get(3).map_err(&read_error)?;
            let run_id = row.get(4).map_err(&read_error)?;
            let call_id = row.get(5).map_err(&read_error)?;
            let restored = if event_type == "context.composed" {
                contexts.restore(&connection, session_id, sequence, payload, include_contexts)?
            } else {
                None
            };
            let corrupt = |error: serde_json::Error| {
                decode_json(payload, "session_event_corrupt")
                    .err()
                    .unwrap_or_else(|| {
                        LocalAgentStoreError::new(
                            "session_event_corrupt",
                            format!("JSON decoding failed: {error}"),
                        )
                    })
            };
            let Some(payload) =
                select(sequence, &event_type, payload, restored).map_err(corrupt)?
            else {
                continue;
            };
            events.push(JournalEvent {
                schema_version: EVENT_VERSION,
                event_id,
                session_id: session_id.to_owned(),
                sequence,
                occurred_at,
                event_type,
                run_id,
                call_id,
                payload,
            });
        }
        Ok(events)
    }
}
