//! Cross-check the previous owner's Kernel records against its Session feed.
//! Missing evidence blocks release; only identities and reasons survive deletion.
use super::*;

const SCHEMA: &str =
    include_str!("../../../../contracts/agent-runtime/unconfirmed-runtime-resources.sql");
const SHELL: &str = "workspace_shell_unconfirmed";

fn read_error(error: rusqlite::Error) -> LocalAgentKernelError {
    LocalAgentKernelError::new("tool_record_read_failed", error.to_string())
}

fn may_use_shared_cache(operation: &str, execution_scope: &str) -> bool {
    // A missing record can leave just the outer process.start request. A
    // Provider asking for host execution is not evidence of the granted scope.
    matches!(operation, "" | "process") || (is_shell_tool(operation) && execution_scope != "host")
}

impl LocalToolRecordStore {
    pub(super) fn initialize_cleanup_evidence(
        connection: &Connection,
    ) -> Result<(), LocalAgentKernelError> {
        connection
            .execute_batch(SCHEMA)
            .map_err(|e| LocalAgentKernelError::new("tool_record_schema_failed", e.to_string()))
    }

    // Register before spawning, never on approval. The tool record replaces
    // this evidence atomically unless a login probe confirms no dispatch.
    pub(super) fn track_process_launch(
        &self,
        request: &LocalToolExecutionRequest,
        host_process: bool,
    ) -> Result<(), LocalAgentKernelError> {
        let reason = if host_process {
            "process_unconfirmed"
        } else {
            SHELL
        };
        let count = self
            .lock_records()?
            .execute(
                "INSERT INTO unconfirmed_runtime_resources
                (session_id,run_id,call_id,attempt_id,job_id,reason)
             SELECT ?1,?2,?3,?4,'',?5 WHERE NOT EXISTS (
                SELECT 1 FROM unconfirmed_runtime_resources
                WHERE session_id=?1 AND run_id=?2 AND call_id=?3
             ) AND NOT EXISTS (SELECT 1 FROM tool_records WHERE call_id=?3)",
                params![
                    request.session_id,
                    request.run_id,
                    request.call_id,
                    request.attempt_id,
                    reason
                ],
            )
            .map_err(|e| {
                LocalAgentKernelError::new("tool_execution_registration_failed", e.to_string())
            })?;
        if count != 1 {
            return Err(LocalAgentKernelError::new(
                "tool_execution_registration_failed",
                "Could not register a unique process execution identity.",
            ));
        }
        Ok(())
    }

    // A connection challenge has no ToolRecord. Only the process that
    // returned it can relinquish this launch, before Session sees the gate.
    pub(super) fn finish_github_probe(
        &self,
        request: &LocalToolExecutionRequest,
    ) -> Result<bool, LocalAgentKernelError> {
        let db = self.lock_records()?;
        let identity = params![
            request.session_id,
            request.run_id,
            request.call_id,
            request.attempt_id
        ];
        let pending: bool = db
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM unconfirmed_runtime_resources
                WHERE session_id=?1 AND run_id=?2 AND call_id=?3 AND attempt_id=?4
                  AND job_id='' AND reason='attempt_unconfirmed')",
                identity,
                |row| row.get(0),
            )
            .map_err(read_error)?;
        if pending {
            return Ok(false);
        }
        let removed = db
            .execute(
                "DELETE FROM unconfirmed_runtime_resources
             WHERE session_id=?1 AND run_id=?2 AND call_id=?3 AND attempt_id=?4
               AND job_id='' AND reason='process_unconfirmed'",
                identity,
            )
            .map_err(|error| {
                LocalAgentKernelError::new("tool_execution_cleanup_failed", error.to_string())
            })?;
        if removed != 1 {
            return Err(LocalAgentKernelError::new(
                "tool_execution_cleanup_failed",
                "Could not confirm the GitHub login probe's process identity.",
            ));
        }
        Ok(true)
    }

    // A ToolRecord settles a call, not the CLI tree. A managed job may even
    // publish its record before spawning. Keep physical ownership until stop.
    pub(super) fn with_cli_cleanup(
        &self,
        request: &LocalToolExecutionRequest,
        job_id: Option<&str>,
        invoke: impl FnOnce(
            &mut Option<crate::local_agent_cli::StopFailure>,
        ) -> Result<KernelToolExecutionResult, ToolCatalogError>,
    ) -> Result<KernelToolExecutionResult, String> {
        let update = |sql: &str| -> Result<(), String> {
            let count = self
                .lock_records()
                .map_err(|error| error.message)?
                .execute(
                    sql,
                    params![
                        request.session_id,
                        request.run_id,
                        request.call_id,
                        request.attempt_id,
                        job_id.unwrap_or_default()
                    ],
                )
                .map_err(|error| error.to_string())?;
            if count != 1 {
                return Err("Expected one matching CLI process owner.".into());
            }
            Ok(())
        };
        update(
            "INSERT INTO unconfirmed_runtime_resources
               (session_id,run_id,call_id,attempt_id,job_id,reason)
               VALUES (?1,?2,?3,?4,?5,'attempt_unconfirmed')",
        )
        .map_err(|error| format!("CLI process registration failed: {error}"))?;
        let mut cleanup = None;
        let mut result =
            invoke(&mut cleanup).map_err(|error| format!("{}: {}", error.code, error.message));
        if let Some(failure) = cleanup {
            eprintln!("CLI attempt {}: {failure}", request.attempt_id);
            if let Err(original) = &mut result {
                original.push_str(&format!("; {failure}"));
            }
            if failure.retry.is_some() {
                return result;
            }
        }
        if let Err(error) = update(
            "DELETE FROM unconfirmed_runtime_resources
                   WHERE session_id=?1 AND run_id=?2 AND call_id=?3 AND attempt_id=?4
                     AND job_id=?5 AND reason='attempt_unconfirmed'",
        ) {
            // Keep any completed effect. The retained identity blocks release.
            eprintln!("CLI cleanup receipt failed: {error}");
            if let Err(original) = &mut result {
                original.push_str(&format!("; CLI cleanup receipt failed: {error}"));
            }
        }
        result
    }

    pub(super) fn has_unconfirmed_cli_cleanup(
        &self,
        session: &str,
        run: &str,
    ) -> Result<bool, LocalAgentKernelError> {
        self.lock_records()?.query_row(
            "SELECT EXISTS(SELECT 1 FROM unconfirmed_runtime_resources WHERE session_id=?1 AND run_id=?2 AND reason='attempt_unconfirmed')",
            params![session, run], |row| row.get(0),
        ).map_err(read_error)
    }

    pub(super) fn unresolved_cache_user(&self) -> Result<bool, LocalAgentKernelError> {
        self.lock_records()?
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM unconfirmed_runtime_resources WHERE reason=?1)",
                [SHELL],
                |row| row.get(0),
            )
            .map_err(read_error)
    }

    pub(super) fn missing_cleanup(
        &self,
        session: &str,
        run: &str,
        facts: RunCleanupFacts,
    ) -> Result<Vec<UnconfirmedResource>, LocalAgentKernelError> {
        let attempts = serde_json::to_string(&facts.attempts).map_err(|error| {
            LocalAgentKernelError::new("tool_record_encode_failed", error.to_string())
        })?;
        let db = self.lock_records()?;
        let mut missing = Vec::new();
        // A committed active ToolRecord can precede the first process.updated.
        // A status/wait control observes another call and owns no new job.
        let mut launches = db.prepare(
            "SELECT json_extract(record_json,'$.output.job.jobId'),call_id,attempt_id,
                COALESCE(operation,''),COALESCE(json_extract(record_json,'$.preparedEffect.processExecutionScope'),'')
             FROM tool_records WHERE session_id=?1 AND run_id=?2
               AND (operation IN ('bash','powershell','container')
                    OR (tool_name='process' AND operation IS NOT 'process'))
               AND json_extract(record_json,'$.output.job.status')='active'"
        ).map_err(read_error)?;
        let mut jobs = facts.job_is_terminal;
        let mut rows = launches.query(params![session, run]).map_err(read_error)?;
        while let Some(row) = rows.next().map_err(read_error)? {
            let (identity, cache) = identity_and_cache(row).map_err(read_error)?;
            if jobs.remove(&identity) != Some(true) {
                missing.push(UnconfirmedResource::new(
                    run,
                    identity,
                    if cache { SHELL } else { "process_unconfirmed" },
                ));
            }
        }
        // An active job without a matching Kernel record has unknown physical scope.
        for (identity, terminal) in jobs {
            if !terminal {
                missing.push(UnconfirmedResource::new(run, identity, SHELL));
            }
        }

        // Only inspect and exec are known not to acquire persistent containers.
        // An absent prepared action cannot be replaced by the model's input.
        let mut unresolved = db.prepare(
            "SELECT '',a.value->>0,a.value->>1,COALESCE(r.operation,a.value->>2,''),
                COALESCE(json_extract(r.record_json,'$.preparedEffect.processExecutionScope'),''),NULL
             FROM json_each(?3) a LEFT JOIN tool_records r
               ON r.call_id=a.value->>0 AND r.attempt_id=a.value->>1
                 AND r.session_id=?1 AND r.run_id=?2
             WHERE r.record_id IS NULL
               AND NOT EXISTS (SELECT 1 FROM unconfirmed_runtime_resources
                 WHERE session_id=?1 AND run_id=?2 AND call_id=a.value->>0
                   AND attempt_id=a.value->>1 AND job_id='')
             UNION ALL
             SELECT '',call_id,attempt_id,COALESCE(operation,''),
               COALESCE(json_extract(record_json,'$.preparedEffect.processExecutionScope'),''),NULL
             FROM tool_records WHERE session_id=?1 AND run_id=?2 AND outcome='indeterminate'
             UNION ALL
             SELECT job_id,call_id,attempt_id,'','',reason FROM unconfirmed_runtime_resources
             WHERE session_id=?1 AND run_id=?2
             UNION ALL
             SELECT '',call_id,attempt_id,operation,'','container_unconfirmed' FROM tool_records WHERE session_id=?1 AND run_id=?2
               AND operation='container' AND outcome<>'denied'
               AND COALESCE(json_extract(record_json,'$.preparedEffect.canonicalInvocation.arguments.request.action'),'')
                   NOT IN ('inspect','exec')"
        ).map_err(read_error)?;
        let mut rows = unresolved
            .query(params![session, run, attempts])
            .map_err(read_error)?;
        while let Some(row) = rows.next().map_err(read_error)? {
            let (identity, cache) = identity_and_cache(row).map_err(read_error)?;
            let reason = row.get::<_, Option<String>>(5).map_err(read_error)?;
            let fallback = if cache { SHELL } else { "attempt_unconfirmed" };
            missing.push(UnconfirmedResource::new(
                run,
                identity,
                reason.as_deref().unwrap_or(fallback),
            ));
        }
        Ok(missing)
    }
}

fn identity_and_cache(row: &rusqlite::Row<'_>) -> rusqlite::Result<(ManagedJobIdentity, bool)> {
    let identity = ManagedJobIdentity {
        job_id: row.get(0)?,
        call_id: row.get(1)?,
        attempt_id: row.get(2)?,
    };
    let operation: String = row.get(3)?;
    let scope: String = row.get(4)?;
    Ok((identity, may_use_shared_cache(&operation, &scope)))
}
