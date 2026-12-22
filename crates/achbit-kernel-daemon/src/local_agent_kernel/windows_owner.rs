//! A managed native workspace Shell has a dedicated execution owner. Losing
//! the Host closes its control pipe. The owner can still drain the process
//! tree, archive the output and remove scratch before publishing evidence.
use super::*;
use achbit_kernel_runtime::executors::KernelToolExecutionFailure;

#[cfg(windows)]
mod pipe;
#[cfg(test)]
mod tests;
#[cfg(windows)]
pub(crate) use pipe::{run, Launch};

pub(super) fn initialize(db: &Connection) -> Result<(), LocalAgentKernelError> {
    db.execute_batch(include_str!(
        "../../../../contracts/agent-runtime/windows-workspace-owner.sql"
    ))
    .map_err(|e| LocalAgentKernelError::new("tool_record_schema_failed", e.to_string()))
}

fn matches_cleanup(result: &KernelToolExecutionResult, attempt: &str, backend: &str) -> bool {
    let output = &result.output;
    let facts = &output["details"]["sandbox"];
    if result.invocation_id != attempt || facts["selectedBackend"] != backend || facts["v"] != 1 {
        return false;
    }
    if facts["commandStarted"] == "no" {
        // Only a failed, explicitly pre-launch path can lack an archive. A
        // suspended process or terminal helper still needs a confirmed reap.
        let Some(error) = &result.error else {
            return false;
        };
        return result.outcome == KernelToolExecutionOutcome::Failed
            && facts["reasonCode"] == error.code
            && confirmed_before_launch(facts, backend)
            && facts
                .get("actualBackend")
                .is_none_or(|actual| actual == backend)
            && output
                .get("executionScope")
                .is_none_or(|scope| scope == "workspace")
            && output
                .get("sandboxBackend")
                .is_none_or(|actual| actual == backend)
            && facts.get("outputArchived").is_none()
            && output.get("exitCode").is_none()
            && output.get("stdout").is_none()
            && output.get("stderr").is_none()
            && output.get("fullOutput").is_none();
    }
    // A launched interpreter has no handshake from user code.
    output["executionScope"] == "workspace"
        && output["sandboxBackend"] == backend
        && facts["actualBackend"] == backend
        && facts["commandStarted"] == "unknown"
        && facts["phase"] == "run"
        && facts["operation"] == "wait"
        && output["fullOutput"]["stdout"]["bytes"].is_u64()
        && facts["processReaped"] == true
        && facts["outputArchived"] == true
        && facts["tempCleanup"] == "removed"
}

fn confirmed_before_launch(facts: &Value, backend: &str) -> bool {
    let Some(operation) = facts["operation"].as_str() else {
        return false;
    };
    let no_child = facts.get("processReaped").is_none();
    // A missing reap is meaningful only at a boundary known to precede
    // CreateProcess. Unknown operations, cleanup errors and partial receipts
    // must not retire an owner.
    let expected_child = match (backend, facts["phase"].as_str(), operation) {
        (_, Some("resolve"), "ownerSetup" | "healthCheck" | "resolveBackend" | "createScratch") => {
            return no_child && facts.get("tempCleanup").is_none()
        }
        (_, Some("launch"), "prepare" | "initializeScratch")
        | (_, Some("policy"), "writeScope") => false,
        ("windows-lpac", Some("launch"), "ledger" | "profile" | "spawn")
        | ("windows-lpac", Some("policy"), "capabilities")
        | ("windows-mxc", Some("policy"), "mxcProbe" | "mxcNetwork" | "mxcTagProbe")
        | ("windows-mxc", Some("launch"), "mxcTerminal" | "mxcSpawn") => false,
        ("windows-lpac", Some("launch"), "job" | "resume")
        | ("windows-lpac", Some("policy"), "token" | "acl")
        | ("windows-mxc", Some("launch"), "mxcHandshake") => true,
        _ => return false,
    };
    facts["tempCleanup"] == "removed"
        && if expected_child {
            facts["processReaped"] == true
        } else {
            no_child
        }
}

fn claim(db: &Connection, ticket: &str, digest: &[u8]) -> Result<(), String> {
    let rows = db
        .execute(
            "UPDATE windows_workspace_owners SET phase='running'
        WHERE ticket=?1 AND request_digest=?2 AND phase='issued'",
            params![ticket, digest],
        )
        .map_err(|e| e.to_string())?;
    if rows != 1 {
        return Err("workspace_owner_claim_rejected".into());
    }
    Ok(())
}

fn publish(
    db: &Connection,
    ticket: &str,
    result: &KernelToolExecutionResult,
) -> Result<(), String> {
    let rows = db
        .execute(
            "UPDATE windows_workspace_owners SET phase='finished', result_json=?2,finished_at=?3
        WHERE ticket=?1 AND phase='running' AND attempt_id=?4",
            params![
                ticket,
                serde_json::to_string(result).map_err(|e| e.to_string())?,
                crate::now_text(),
                result.invocation_id
            ],
        )
        .map_err(|e| e.to_string())?;
    if rows != 1 {
        return Err("workspace_owner_publish_rejected".into());
    }
    Ok(())
}

impl LocalToolRecordStore {
    pub(super) fn release_windows_owners(
        &self,
        session: &str,
        run: &str,
    ) -> Result<(), LocalAgentKernelError> {
        let db = self
            .connection
            .lock()
            .map_err(|_| LocalAgentKernelError::new("tool_record_lock_failed", "Owner store"))?;
        let read_error = |e: rusqlite::Error| {
            LocalAgentKernelError::new("tool_record_read_failed", e.to_string())
        };
        let mut query = db.prepare(
            "SELECT attempt_id,backend,CASE WHEN phase='finished' THEN result_json END FROM windows_workspace_owners
             WHERE session_id=?1 AND run_id=?2"
        ).map_err(read_error)?;
        let owners = query
            .query_map(params![session, run], |row| {
                let attempt: String = row.get(0)?;
                let backend: String = row.get(1)?;
                let result: Option<String> = row.get(2)?;
                Ok(result
                    .and_then(|json| serde_json::from_str(&json).ok())
                    .is_some_and(|result| matches_cleanup(&result, &attempt, &backend)))
            })
            .map_err(read_error)?;
        for confirmed in owners {
            if !confirmed.map_err(read_error)? {
                return Err(LocalAgentKernelError::new(
                    "managed_process_cleanup_unconfirmed",
                    "The native execution owner has not confirmed cleanup.",
                ));
            }
        }
        db.execute(
            "DELETE FROM windows_workspace_owners WHERE session_id=?1 AND run_id=?2",
            params![session, run],
        )
        .map_err(|e| LocalAgentKernelError::new("tool_record_write_failed", e.to_string()))?;
        Ok(())
    }

    // A receipt can only complete a matching prior Host's active ToolRecord.
    // Never adopt a PID, reopen a command or trust a path supplied by the job.
    fn recover_windows_jobs(
        &self,
        request: &crate::managed_processes::ReadRequest,
        active: &std::collections::HashMap<ManagedJobIdentity, u64>,
    ) -> Result<(Vec<Value>, bool), String> {
        let db = self.connection.lock().map_err(|_| "Owner store poisoned")?;
        let mut query=db.prepare("SELECT w.call_id,w.attempt_id,w.job_id,w.backend,w.phase,w.result_json,w.finished_at,
            r.operation,json_extract(r.record_json,'$.output.job')
            FROM windows_workspace_owners w JOIN tool_records r
              ON r.session_id=w.session_id AND r.run_id=w.run_id AND r.call_id=w.call_id AND r.attempt_id=w.attempt_id
            WHERE w.host_id<>?1 AND w.session_id=?2 AND w.run_id=?3
              AND r.operation IN ('bash','powershell')
              AND json_extract(r.record_json,'$.preparedEffect.processExecutionScope')='workspace'
              AND json_extract(r.record_json,'$.output.job.jobId')=w.job_id
              AND json_extract(r.record_json,'$.output.job.status')='active'")
            .map_err(|e|e.to_string())?;
        let rows = query
            .query_map(
                params![self.incarnation, request.session_id, request.run_id],
                |row| {
                    Ok((
                        ManagedJobIdentity {
                            call_id: row.get(0)?,
                            attempt_id: row.get(1)?,
                            job_id: row.get(2)?,
                        },
                        row.get::<_, String>(3)?,
                        row.get::<_, String>(4)?,
                        row.get::<_, Option<String>>(5)?,
                        row.get::<_, Option<String>>(6)?,
                        row.get::<_, String>(7)?,
                        row.get::<_, String>(8)?,
                    ))
                },
            )
            .map_err(|e| e.to_string())?;
        let mut recovered = Vec::new();
        let mut pending = false;
        for row in rows {
            let (id, backend, phase, result, finished, tool, record) =
                row.map_err(|e| e.to_string())?;
            let Some(revision) = active.get(&id) else {
                continue;
            };
            if request
                .revisions
                .get(&id.job_id)
                .is_some_and(|seen| seen != revision)
            {
                continue;
            }
            if phase != "finished" {
                pending = true;
                continue;
            }
            let (Some(result), Some(finished)) = (result, finished) else {
                continue;
            };
            let result: KernelToolExecutionResult =
                serde_json::from_str(&result).map_err(|e| e.to_string())?;
            let mut job: Value = serde_json::from_str(&record).map_err(|e| e.to_string())?;
            if !matches_cleanup(&result, &id.attempt_id, &backend)
                || job["sessionId"] != request.session_id
                || job["runId"] != request.run_id
                || job["callId"] != id.call_id
                || job["attemptId"] != id.attempt_id
                || job["toolName"] != tool
                || job["jobId"] != id.job_id
                || job["revision"].as_u64().is_none_or(|v| v > *revision)
            {
                continue;
            }
            job["revision"] = json!(revision.checked_add(1).ok_or("Invalid process revision")?);
            job["completedAt"] = json!(finished);
            job["status"] = json!(match &result.error {
                Some(KernelToolExecutionFailure { code, .. })
                    if code == "tool_execution_cancelled" =>
                    "cancelled",
                Some(_) => "failed",
                None => "completed",
            });
            if let Some(error) = result.error {
                job["error"] = json!(error)
            }
            let mut truncated = result.output["truncated"] == true;
            for stream in ["stdout", "stderr"] {
                if let Some(text) = result.output[stream].as_str() {
                    let bytes = text.as_bytes();
                    let start = bytes.len().saturating_sub(32 * 1024);
                    truncated |= start != 0;
                    job["output"][stream] = json!(String::from_utf8_lossy(&bytes[start..]));
                    job["output"][format!("{stream}Bytes")] = json!(result.output["fullOutput"]
                        [stream]["bytes"]
                        .as_u64()
                        .unwrap_or(0));
                }
            }
            job["output"]["truncated"] = json!(truncated);
            job["result"] = result.output;
            recovered.push(job);
        }
        Ok((recovered, pending))
    }
}

#[cfg(windows)]
impl LocalAgentKernel {
    pub(crate) fn recover_cancelled_jobs(
        &self,
        request: &crate::managed_processes::ReadRequest,
    ) -> Result<Vec<Value>, String> {
        if !request.cancel
            || !self
                .journal
                .has_finishing_stop(&request.session_id, &request.run_id)
                .map_err(|e| e.message)?
        {
            return Ok(Vec::new());
        }
        let active = self
            .journal
            .active_workspace_revisions(&request.session_id, &request.run_id)
            .map_err(|e| e.message)?;
        if active.is_empty() {
            return Ok(Vec::new());
        }
        let deadline = Instant::now() + Duration::from_secs(3);
        loop {
            let (jobs, pending) = self.records.recover_windows_jobs(request, &active)?;
            if !pending || Instant::now() >= deadline {
                return Ok(jobs);
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}
