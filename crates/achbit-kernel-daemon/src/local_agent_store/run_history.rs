use super::*;

#[derive(Eq, PartialEq, Hash)]
pub(crate) struct ManagedJobIdentity {
    pub(crate) job_id: String,
    pub(crate) call_id: String,
    pub(crate) attempt_id: String,
}

pub(crate) struct RunCleanupFacts {
    pub(crate) attempts: Vec<(String, String, Option<String>)>,
    pub(crate) job_is_terminal: std::collections::HashMap<ManagedJobIdentity, bool>,
}

pub(crate) struct UnconfirmedResource {
    run_id: String,
    identity: ManagedJobIdentity,
    reason: String,
}

impl UnconfirmedResource {
    pub(crate) fn new(run_id: &str, identity: ManagedJobIdentity, reason: &str) -> Self {
        Self {
            run_id: run_id.to_owned(),
            identity,
            reason: reason.to_owned(),
        }
    }

    pub(super) fn preserve(
        &self,
        transaction: &Transaction<'_>,
        session: &str,
    ) -> Result<(), LocalAgentStoreError> {
        let job = &self.identity;
        let values = params![
            session,
            self.run_id,
            job.call_id,
            job.attempt_id,
            job.job_id,
            self.reason
        ];
        let written = transaction
            .execute(
                "INSERT INTO tool_archive.unconfirmed_runtime_resources
                (session_id,run_id,call_id,attempt_id,job_id,reason) VALUES (?,?,?,?,?,?)
                ON CONFLICT(session_id,run_id,call_id,attempt_id,job_id,reason) DO NOTHING",
                values,
            )
            .map_err(sql_error("session_cleanup_evidence_write_failed"))?;
        // A write ignored by SQLite only counts if this exact launch intent
        // already survives the transaction.
        if written == 0 && !transaction.query_row(
            "SELECT EXISTS(SELECT 1 FROM tool_archive.unconfirmed_runtime_resources
             WHERE session_id=? AND run_id=? AND call_id=? AND attempt_id=? AND job_id=? AND reason=?)",
            values, |row| row.get::<_,bool>(0),
        ).map_err(sql_error("session_cleanup_evidence_write_failed"))? {
            return Err(LocalAgentStoreError::new("session_cleanup_evidence_write_failed", "Cannot save execution identity pending verification."));
        }
        Ok(())
    }
}

impl LocalAgentJournal {
    /// A cold process feed can have an empty revision map. Only the latest
    /// durable snapshot of this exact launch may supply its next revision.
    #[cfg(any(windows, test))]
    pub(crate) fn active_workspace_revisions(
        &self,
        session: &str,
        run: &str,
    ) -> Result<std::collections::HashMap<ManagedJobIdentity, u64>, LocalAgentStoreError> {
        let db = self.lock()?;
        let mut query=db.prepare(
            "WITH snapshots AS (
                SELECT sequence,call_id,CASE event_type
                    WHEN 'process.updated' THEN json_extract(payload_json,'$.job')
                    ELSE json_extract(payload_json,'$.record.output.job') END AS job
                FROM session_events WHERE session_id=?1 AND run_id=?2
                  AND event_type IN ('tool.completed','process.updated')
             ), latest AS (
                SELECT job,call_id,row_number() OVER (PARTITION BY job->>'jobId' ORDER BY sequence DESC) AS n
                FROM snapshots WHERE json_valid(job)
             )
             SELECT job->>'jobId',call_id,job->>'attemptId',job->>'revision' FROM latest
             WHERE n=1 AND job->>'status'='active' AND job->>'sessionId'=?1 AND job->>'runId'=?2
               AND job->>'callId'=call_id AND job->>'attemptId' IS NOT NULL
               AND json_type(job,'$.revision')='integer' AND job->>'revision'>0")
            .map_err(sql_error("session_cleanup_facts_read_failed"))?;
        let rows = query
            .query_map(params![session, run], |row| {
                Ok((
                    ManagedJobIdentity {
                        job_id: row.get(0)?,
                        call_id: row.get(1)?,
                        attempt_id: row.get(2)?,
                    },
                    row.get::<_, i64>(3)? as u64,
                ))
            })
            .map_err(sql_error("session_cleanup_facts_read_failed"))?;
        rows.collect::<Result<_, _>>()
            .map_err(sql_error("session_cleanup_facts_read_failed"))
    }

    /// Snapshot exact previous-owner identities under the Host root lease. The last
    /// field distinguishes runs already finishing from runs that still need an admitted stop.
    pub(crate) fn unfinished_catalogs(
        &self,
    ) -> Result<Vec<(String, String, String, bool)>, LocalAgentStoreError> {
        let connection = self.lock()?;
        let mut statement = connection.prepare(&format!(
            "WITH pending AS (
               SELECT session_id, run_id, max(event_type='run.finishing') AS was_finishing
               FROM session_events
               WHERE ({INDEXED_EVENT_TYPE}) IN ('run.started','run.finishing','run.runtime.released','run.settled')
               GROUP BY session_id,run_id
               HAVING count(*) FILTER (WHERE event_type IN ('run.runtime.released','run.settled'))=0
             )
             SELECT e.session_id, e.run_id,
               CASE e.event_type WHEN 'run.started'
                 THEN json_extract(e.payload_json, '$.runtimeSnapshot.kernelCatalogSnapshotRef')
                 ELSE json_extract(e.payload_json, '$.toolView.kernelCatalogSnapshotRef') END,
               pending.was_finishing
             FROM session_events e JOIN pending USING(session_id,run_id)
             WHERE ({INDEXED_EVENT_TYPE}) IN ('run.started','run.tools.prepared')"
        )).map_err(sql_error("session_unfinished_catalogs_read_failed"))?;
        let rows = statement
            .query_map([], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
            })
            .map_err(sql_error("session_unfinished_catalogs_read_failed"))?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(sql_error("session_unfinished_catalogs_read_failed"))
    }

    pub(crate) fn has_finishing_stop(
        &self,
        session_id: &str,
        run_id: &str,
    ) -> Result<bool, LocalAgentStoreError> {
        let (finishing, stopped) = self.run_stop_facts(session_id, run_id)?;
        Ok(finishing && stopped)
    }

    /// A stop receipt can precede run.finishing. Either blocks approval and
    /// reassessment, while releasing a previously waiting run requires both.
    pub(crate) fn has_stop_or_finish(
        &self,
        session_id: &str,
        run_id: &str,
    ) -> Result<bool, LocalAgentStoreError> {
        let (finishing, stopped) = self.run_stop_facts(session_id, run_id)?;
        Ok(finishing || stopped)
    }

    fn run_stop_facts(
        &self,
        session_id: &str,
        run_id: &str,
    ) -> Result<(bool, bool), LocalAgentStoreError> {
        self.lock()?
            .query_row(
                &format!(
                    "SELECT EXISTS(SELECT 1 FROM session_events
               WHERE session_id=?1 AND run_id=?2 AND event_type='run.finishing'),
             EXISTS(SELECT 1 FROM session_commands WHERE session_id=?1
               AND json_extract(command_json,'$.runId')=?2 AND {ACCEPTED_STOP})"
                ),
                params![session_id, run_id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .map_err(sql_error("session_cleanup_facts_read_failed"))
    }

    /// Raw attempt identities and latest resource status, without loading tool output bodies.
    pub(crate) fn run_cleanup_facts(
        &self,
        session_id: &str,
        run_id: &str,
    ) -> Result<RunCleanupFacts, LocalAgentStoreError> {
        let connection = self.lock()?;
        let mut statement = connection
            .prepare(
                "SELECT s.call_id,s.payload_json->>'attemptId',q.payload_json->>'toolName'
             FROM session_events s LEFT JOIN session_events q
               ON q.session_id=s.session_id AND q.run_id=s.run_id AND q.call_id=s.call_id
              AND q.event_type='tool.requested' AND q.payload_json->>'attemptId'=s.payload_json->>'attemptId'
             WHERE s.session_id=?1 AND s.run_id=?2 AND s.event_type='tool.started'
               -- Older Hosts started the login probe. Only a lone, unanswered connection
               -- request proves it stopped there. Cold cancellation can add tool.not-executed.
               AND NOT EXISTS (
                 SELECT count(*) FROM session_events e
                 WHERE q.sequence<s.sequence AND q.payload_json->>'toolName' GLOB 'github.?*'
                   AND e.session_id=s.session_id AND e.run_id=s.run_id AND e.call_id=s.call_id
                   AND e.sequence>s.sequence AND e.event_type<>'tool.not-executed'
                 HAVING count(*)=1 AND count(*) FILTER (
                   WHERE e.event_type='approval.requested'
                     AND json_type(e.payload_json,'$.preview.reviewPolicy.githubConnection')='true'
                     AND e.payload_json->>'$.preview.operation.toolName'=q.payload_json->>'toolName'
                 )=1
               )",
            )
            .map_err(sql_error("session_cleanup_facts_read_failed"))?;
        let attempts = statement
            .query_map(params![session_id, run_id], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?))
            })
            .map_err(sql_error("session_cleanup_facts_read_failed"))?
            .collect::<Result<Vec<_>, _>>()
            .map_err(sql_error("session_cleanup_facts_read_failed"))?;
        // Only a later fact for the very same physical attempt supersedes
        // its active state. Older journal formats may omit the attempt ID.
        let mut statement = connection
            .prepare(
                "SELECT json_extract(payload_json,'$.job.jobId'), call_id,
                COALESCE(json_extract(payload_json,'$.job.attemptId'), ''),
                json_extract(payload_json,'$.job.status') IN ('completed','failed','cancelled')
             FROM session_events WHERE session_id=?1 AND run_id=?2 AND event_type='process.updated'
             ORDER BY sequence",
            )
            .map_err(sql_error("session_cleanup_facts_read_failed"))?;
        let jobs = statement
            .query_map(params![session_id, run_id], |row| {
                Ok((
                    ManagedJobIdentity {
                        job_id: row.get(0)?,
                        call_id: row.get(1)?,
                        attempt_id: row.get(2)?,
                    },
                    row.get::<_, bool>(3)?,
                ))
            })
            .map_err(sql_error("session_cleanup_facts_read_failed"))?
            .collect::<Result<std::collections::HashMap<_, _>, _>>()
            .map_err(sql_error("session_cleanup_facts_read_failed"))?;
        Ok(RunCleanupFacts {
            attempts,
            job_is_terminal: jobs,
        })
    }

    /// Project journal fields only. Run status semantics belong to Session.
    pub(crate) fn read_run_lifecycle(
        &self,
        session_id: &str,
        after: u64,
    ) -> Result<Value, LocalAgentStoreError> {
        let cursor = RunLifecycleCursor {
            session_id: session_id.to_owned(),
            after,
        };
        let mut reads = self.read_run_lifecycles(&[cursor])?;
        Ok(reads.pop().expect("one lifecycle cursor"))
    }

    pub(crate) fn read_run_lifecycles(
        &self,
        cursors: &[RunLifecycleCursor],
    ) -> Result<Vec<Value>, LocalAgentStoreError> {
        if cursors.is_empty() {
            return Ok(vec![]);
        }
        let mut parameters = Vec::with_capacity(cursors.len());
        for cursor in cursors {
            validate_id("sessionId", &cursor.session_id)?;
            parameters.push(json!([
                cursor.session_id,
                i64::try_from(cursor.after).unwrap_or(i64::MAX)
            ]));
        }
        let bound = encode_json(&json!(parameters), "session_lifecycle_read_failed")?;
        let connection = self.lock()?;
        // The snapshot covers both current revisions and the events after each
        // caller's cursor. An empty event range still returns its session/revision.
        let mut statement = connection.prepare(
            "WITH requested AS (
               SELECT key AS slot, json_extract(value,'$[0]') AS id, json_extract(value,'$[1]') AS cursor FROM json_each(?1)
             ), targets AS MATERIALIZED (
               SELECT r.*,s.session_id AS present,
                 (SELECT COALESCE(MAX(sequence),0) FROM session_events WHERE session_id=r.id) AS revision
               FROM requested r LEFT JOIN sessions s ON s.session_id=r.id
             )
             SELECT t.slot,t.present,t.revision,e.sequence,e.event_type,e.run_id,e.call_id,
             CASE
               WHEN event_type='run.waiting' THEN json_object('reason', json_extract(payload_json, '$.reason'))
               WHEN event_type='run.settled' THEN json_object('outcome', json_extract(payload_json, '$.outcome'))
               WHEN event_type='interaction.requested' THEN
                 CASE WHEN json_type(payload_json, '$.mode') IS NULL
                 THEN json_object('interactionId', json_extract(payload_json, '$.interactionId'))
                 ELSE json_object('interactionId', json_extract(payload_json, '$.interactionId'), 'mode', json_extract(payload_json, '$.mode')) END
               WHEN event_type='interaction.resolved' THEN json_object('interactionId', json_extract(payload_json, '$.interactionId'))
               WHEN event_type IN ('plan.published','plan.review.requested','plan.confirmed','plan.revision.requested','plan.cancelled','plan.invalidated')
                 THEN json_object('planId', json_extract(payload_json, '$.planId'), 'revision', json_extract(payload_json, '$.revision'))
               WHEN event_type='approval.requested' THEN json_object('approvalId', json_extract(payload_json, '$.approvalId'))
               WHEN event_type='approval.resolved' THEN
                 json_patch(json_object('approvalId', json_extract(payload_json, '$.approvalId'),
                   'decision', json_extract(payload_json, '$.decision'), 'authorityId', json_extract(payload_json, '$.authorityId')),
                   CASE WHEN json_type(payload_json, '$.authorizationScope') IS NULL THEN '{}'
                   ELSE json_object('authorizationScope', json_extract(payload_json, '$.authorizationScope')) END)
               WHEN event_type='approval.revoked' THEN json_object('authorityId', json_extract(payload_json, '$.authorityId'))
               WHEN event_type='conversation.revised' THEN json_object('fromSequence', json_extract(payload_json, '$.fromSequence'), 'throughSequence', json_extract(payload_json, '$.throughSequence'))
               ELSE '{}'
             END
             FROM targets t LEFT JOIN session_events e ON e.session_id=t.id AND e.sequence>t.cursor AND e.sequence<=t.revision
             AND event_type IN ('run.started','run.waiting','run.finishing','run.runtime.release_failed','run.runtime.released','run.settled',
               'interaction.requested','interaction.resolved','plan.published','plan.review.requested','plan.confirmed','plan.revision.requested','plan.cancelled','plan.invalidated',
               'approval.requested','approval.resolved','approval.revoked','tool.completed','tool.input-rejected','tool.not-executed','session.permissions.updated','conversation.revised')
             ORDER BY t.slot,e.sequence",
        ).map_err(sql_error("session_lifecycle_read_prepare_failed"))?;
        let rows = statement
            .query_map([bound], |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, Option<String>>(1)?,
                    row.get::<_, i64>(2)?,
                    row.get::<_, Option<i64>>(3)?,
                    row.get::<_, Option<String>>(4)?,
                    row.get::<_, Option<String>>(5)?,
                    row.get::<_, Option<String>>(6)?,
                    row.get::<_, String>(7)?,
                ))
            })
            .map_err(sql_error("session_lifecycle_read_failed"))?;
        let mut groups: Vec<(i64, Vec<Value>)> = cursors.iter().map(|_| (0, Vec::new())).collect();
        for row in rows {
            let (slot, present, revision, sequence, kind, run_id, call_id, payload) =
                row.map_err(sql_error("session_lifecycle_read_failed"))?;
            let session_id = present.ok_or_else(|| {
                LocalAgentStoreError::new("session_not_found", "Session not found.")
            })?;
            let (current, events) = &mut groups[slot as usize];
            *current = revision;
            if let Some(sequence) = sequence {
                let mut event = json!({"sessionId":session_id, "sequence":sequence,
                    "type":kind, "payload":decode_json(&payload, "session_event_corrupt")?});
                if let Some(run_id) = run_id {
                    event["runId"] = json!(run_id);
                }
                if let Some(call_id) = call_id {
                    event["callId"] = json!(call_id);
                }
                events.push(event);
            }
        }
        Ok(groups.into_iter().zip(cursors).map(|((revision, events), cursor)|
            json!({"sessionId":cursor.session_id, "revision":revision, "events":events})).collect())
    }

    /// Read compact Provider receipts only; Session owns aggregation and cache coverage.
    pub(crate) fn read_provider_usage(
        &self,
        session_id: &str,
    ) -> Result<Value, LocalAgentStoreError> {
        validate_id("sessionId", session_id)?;
        let connection = self.lock()?;
        let revision: i64 = connection
            .query_row(
                "SELECT (SELECT COALESCE(MAX(sequence), 0) FROM session_events WHERE session_id=?1)
             FROM sessions WHERE session_id=?1",
                params![session_id],
                |row| row.get(0),
            )
            .optional()
            .map_err(sql_error("session_read_failed"))?
            .ok_or_else(|| LocalAgentStoreError::new("session_not_found", "Session not found."))?;
        let mut statement = connection.prepare(
            "SELECT sequence, event_type, run_id,
             CASE WHEN event_type='provider.turn.settled'
               THEN json_object('providerRequestId', json_extract(payload_json, '$.providerRequestId'))
               ELSE payload_json END
             FROM session_events WHERE session_id=?1 AND sequence<=?2
               AND event_type IN ('provider.turn.settled','context.updated') ORDER BY sequence ASC",
        ).map_err(sql_error("session_usage_read_prepare_failed"))?;
        let rows = statement
            .query_map(params![session_id, revision], |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, Option<String>>(2)?,
                    row.get::<_, String>(3)?,
                ))
            })
            .map_err(sql_error("session_usage_read_failed"))?;
        let mut events = Vec::new();
        for row in rows {
            let (sequence, event_type, run_id, payload) =
                row.map_err(sql_error("session_usage_read_failed"))?;
            events.push(
                json!({"sessionId":session_id,"sequence":sequence,"type":event_type,
                "runId":run_id,"payload":decode_json(&payload, "session_event_corrupt")?}),
            );
        }
        Ok(json!({"sessionId":session_id,"revision":revision,"events":events}))
    }
}
