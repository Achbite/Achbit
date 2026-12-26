use super::*;
use achbit_kernel_runtime::file_access::process_visible_path;

#[derive(Clone, Debug)]
pub(crate) struct ExternalJob {
    pub(crate) independent_report: bool,
    pub(crate) inbox_wake: bool,
    pub(crate) owner_session: Option<String>,
    pub(crate) project_id: String,
    pub(crate) member_id: String,
    pub(crate) task_id: String,
    pub(crate) attempt_id: String,
    pub(crate) registration_id: String,
    pub(crate) storage_key: String,
    #[cfg(unix)]
    pub(crate) account_profile: String,
    pub(crate) kind: String,
    pub(crate) provider_profile: Option<String>,
    pub(crate) expected_endpoint: Option<String>,
    pub(crate) official_subagents: Option<bool>,
    pub(crate) transport: String,
    pub(crate) args: Vec<String>,
    pub(crate) timeout_ms: u64,
    pub(crate) executable: String,
    pub(crate) model: String,
    pub(crate) effort: String,
    pub(crate) prompt: String,
    pub(crate) workspace: PathBuf,
    pub(crate) reference_paths: Vec<PathBuf>,
    pub(crate) network_access: bool,
    pub(crate) vendor_execution: bool,
    pub(crate) revision: i64,
}

pub(crate) fn claimed_external(
    catalog_path: &FsPath,
    journal_path: &FsPath,
) -> Result<Option<ExternalJob>, String> {
    transaction(catalog_path, journal_path, claim_external_job).map_err(|e| e.to_string())
}

fn claim_external_job(db: &Transaction<'_>) -> R<Option<ExternalJob>> {
    source::all_projects(db)?;
    supervision::dispatch_idle(db)?;
    let mut statement = db.prepare(
        "SELECT t.project,t.id FROM collab_tasks t JOIN collab_attempts a ON a.project=t.project
            AND a.task=t.id WHERE t.status='queued' AND a.status='queued'
            AND json_extract(a.data,'$.registration.kind')!='native' AND coalesce(json_extract(a.data,'$.registration.launchMode'),'managed')='managed' ORDER BY a.rowid",
    )?;
    let ids = statement
        .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?
        .collect::<Result<Vec<_>, _>>()?;
    for (project_id, task_id) in ids {
        let task_data = task(db, &project_id, &task_id)?;
        let assigned_member_id = id(&task_data, "memberId")?;
        let Ok(mem) = enabled_member(db, &project_id, assigned_member_id) else {
            continue;
        };
        let attempt_data = current_attempt(&task_data)?.clone();
        // A resumed inbox task has already acknowledged its original input.
        // Revalidate the reply to its checkpoint before admitting the continuation.
        let accepted = if let Some(delivery) = opt(&attempt_data, "acceptedReplyDeliveryId") {
            let found = mail::accepted_answer(
                db,
                &project_id,
                &task_data,
                id(&attempt_data, "replyTo")?,
                Some(delivery),
            )?;
            if found.is_none() {
                set_status(
                    db,
                    &project_id,
                    &task_data,
                    attempt_data.clone(),
                    "waiting",
                    &json!({"reason":"Previous answer no longer available"}),
                )?;
                continue;
            }
            found
        } else {
            None
        };
        if attempt_data["checkpoint"].is_string() && accepted.is_none() {
            let replies = mail::resume_deliveries(db, &project_id, &mem, &attempt_data)?;
            if !external_inbox::reserve_checkpoint(
                db,
                &project_id,
                &task_id,
                id(&attempt_data, "id")?,
                &replies,
            )? {
                set_status(
                    db,
                    &project_id,
                    &task_data,
                    attempt_data.clone(),
                    "waiting",
                    &json!({"reason":"Matching delivery no longer visible"}),
                )?;
                continue;
            }
        }
        let admitted = if accepted.is_some() {
            task_data["inboxWake"] != true || supervision::planner_mandate(db, &mem)?
        } else {
            external_inbox::admitted(db, &project_id, &task_data, &mem)?
        };
        if !admitted {
            settle(
                db,
                &project_id,
                &task_data,
                attempt_data,
                "cancelled",
                "Inbox activation no longer has eligible pending mail",
            )?;
            continue;
        }
        let reg = &attempt_data["registration"];
        if mem["registrationId"] != reg["id"] || !ready(db, &project_id, &task_data)? {
            continue;
        }
        if let Some(sender) = opt(&task_data, "requestedBy") {
            if !enabled_member(db, &project_id, sender)
                .is_ok_and(|actor| entities::may_delegate(&actor, &mem))
            {
                continue;
            }
        }
        let active:bool=db.query_row("SELECT EXISTS(SELECT 1 FROM collab_tasks WHERE project=? AND member=? AND status='running')",params![project_id,assigned_member_id],|row|row.get(0))?;
        if active {
            continue;
        }
        let workspace = match attempt_data.get("workspaceSnapshot") {
            Some(snapshot) => snapshot.clone(),
            None => scope_domain::workspace(db, &project_id, opt(&task_data, "ownerSessionId"))?,
        };
        let Some(root) = opt(&workspace, "cwd") else {
            settlement::reject_external_launch(
                db,
                &project_id,
                &task_data,
                "Project has no bound workspace",
            )?;
            continue;
        };
        let base = id(reg, "id")?;
        let independent_report = workflow::independent(&task_data);
        if independent_report && review::current_evidence(db, &project_id, &task_data)?.is_none() {
            settlement::reject_external_launch(
                db,
                &project_id,
                &task_data,
                "Original user request no longer available",
            )?;
            continue;
        }
        let mut prompt = String::new();
        if let Some(role) = opt(&attempt_data, "roleDescription").filter(|_| !independent_report) {
            prompt.push_str(role);
            prompt.push_str("\n\n");
        }
        prompt.push_str(&workflow::assignment(
            db,
            &project_id,
            &task_data,
            &attempt_data,
        )?);
        if !independent_report {
            let choices = vendor_inputs::confirmed_choices(db, &project_id, &task_data, reg)?;
            if !choices.is_empty() {
                prompt.push_str("\n\nYour confirmed user choices for this order, in chronological order. Use them in this task unless the user requests a change:\n");
                prompt.push_str(&json!(choices).to_string());
            }
            prompt.push_str(&supervision::external_experience(
                db,
                &project_id,
                &task_data,
            )?);
        }
        let materials = match task_materials::external_paths(db, &project_id, &task_data) {
            Ok(items) => items,
            Err(task_materials::ExternalPathError::Storage(error)) => return Err(error),
            Err(task_materials::ExternalPathError::Unavailable(reason)) => {
                settlement::reject_external_launch(db, &project_id, &task_data, &reason.0)?;
                continue;
            }
        };
        if !materials.is_empty() {
            let manifest: Vec<Value> = materials.iter().map(|(item,path)| json!({
                "referenceId":item["referenceId"],"kind":item["kind"],"name":item["displayName"],
                "path":process_visible_path(path)
            })).collect();
            prompt.push_str("\n\nRead the resources selected for this assignment: ");
            prompt.push_str(&json!(manifest).to_string());
        }
        if let Some(checkpoint) = opt(&attempt_data, "checkpoint").filter(|_| !independent_report) {
            prompt.push_str("\n\nResume this task from its saved checkpoint:\n");
            prompt.push_str(checkpoint);
            if attempt_data["handoffDeliveryId"].is_string() {
                prompt.push_str("\nA new peer handoff for this order resumed your formal assignment. Read the incoming work and finish this assignment if its requirements are met. The earlier reply remains a separate dependency if you still need it.");
            }
            if let Some(answer) = accepted {
                prompt.push_str(
                    "\nPreviously acknowledged answer to this checkpoint in this task:\n",
                );
                prompt.push_str(&model_message(&answer).to_string());
            }
        }
        let mut running = attempt_data.clone();
        running["externalProcessRelease"] = json!("pending");
        set_status(
            db,
            &project_id,
            &task_data,
            running,
            "running",
            &json!({"registrationRevision":reg["revision"]}),
        )?;
        let owner_session = opt(&task_data, "ownerSessionId").map(str::to_owned);
        let vendor_execution = cfg!(target_os = "macos")
            && !independent_report
            && owner_session.is_some()
            && reg["executionMode"] == "vendor";
        if independent_report {
            prompt.push_str("\n\nRead-only project workspace: ");
            prompt.push_str(&process_visible_path(FsPath::new(root)).to_string_lossy());
        } else if owner_session.is_some() && req(reg, "kind")? != "custom" {
            prompt.push_str(concat!(
                "\n\nFor text and mailbox assignments, the assignment, incoming messages and checkpoint supply your working materials. ",
                "Use project_mailbox with member.contacts to find teammates, message.send for handoffs and message.wait for a needed reply. ",
                "Keep drafts, checklists, edits and reviews in the message text. Use workspace tools only for requested file work or attached files. ",
                "For text-only work, skip directory listings, file reads and writes, and shell commands, including on a resumed turn."
            ));
            prompt.push_str(if vendor_execution {
                "\n\nProject workspace: "
            } else {
                "\n\nProject workspace (read-only): "
            });
            prompt.push_str(&process_visible_path(FsPath::new(root)).to_string_lossy());
        }
        return Ok(Some(ExternalJob {
            independent_report,
            inbox_wake: task_data["inboxWake"] == true,
            owner_session,
            project_id: project_id,
            member_id: assigned_member_id.to_owned(),
            task_id: task_id,
            attempt_id: id(&attempt_data, "id")?.into(),
            registration_id: base.into(),
            storage_key: crate::external_agent::registration_storage_key(reg).map_err(Failure)?,
            #[cfg(unix)]
            account_profile: opt(reg, "accountProfile").unwrap_or("managed").into(),
            kind: req(reg, "kind")?.into(),
            provider_profile: opt(reg, "providerProfile").map(str::to_owned),
            expected_endpoint: opt(reg, "expectedEndpoint").map(str::to_owned),
            official_subagents: if independent_report {
                Some(false)
            } else {
                opt(reg, "officialSubagents").map(|policy| policy == "allowed")
            },
            transport: opt(reg, "transport").unwrap_or("native-protocol").into(),
            args: reg["args"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect(),
            timeout_ms: reg["timeoutMs"].as_u64().unwrap_or(0),
            executable: req(reg, "executable")?.into(),
            model: reg["model"].as_str().unwrap_or("").into(),
            effort: reg["effort"].as_str().unwrap_or("").into(),
            prompt,
            workspace: PathBuf::from(root),
            reference_paths: materials.into_iter().map(|(_, path)| path).collect(),
            network_access: !independent_report && reg["networkAccess"] == true,
            vendor_execution,
            revision: reg["revision"].as_i64().unwrap_or(1),
        }));
    }
    Ok(None)
}
pub(crate) fn record_external_commands(
    catalog_path: &FsPath,
    journal_path: &FsPath,
    job: &ExternalJob,
    evidence: Vec<Value>,
) -> Result<(), String> {
    transaction(catalog_path, journal_path, |db| {
        let encoded = serde_json::to_string(&evidence)?;
        let changed = db.execute(
            "UPDATE collab_attempts SET data=json_set(data,'$.commandEvidence',json(?))
            WHERE project=? AND task=? AND id=? AND json_type(data,'$.commandEvidence') IS NULL",
            params![encoded, job.project_id, job.task_id, job.attempt_id],
        )?;
        if changed != 1 {
            let same: bool = db.query_row(
                "SELECT EXISTS(SELECT 1 FROM collab_attempts WHERE project=? AND task=? AND id=?
                AND json_extract(data,'$.commandEvidence')=?)",
                params![job.project_id, job.task_id, job.attempt_id, encoded],
                |row| row.get(0),
            )?;
            return if same {
                Ok(())
            } else {
                fail("External command evidence does not match the recorded attempt")
            };
        }
        Ok(())
    })
    .map_err(|error| error.to_string())
}

#[cfg(test)]
pub(crate) fn finish_external(
    catalog_path: &FsPath,
    journal_path: &FsPath,
    job: &ExternalJob,
    outcome: &str,
    result: &str,
) -> Result<(), String> {
    finish_external_with_release(catalog_path, journal_path, job, outcome, result, true)
}

pub(crate) fn finish_external_with_release(
    catalog_path: &FsPath,
    journal_path: &FsPath,
    job: &ExternalJob,
    outcome: &str,
    result: &str,
    released: bool,
) -> Result<(), String> {
    transaction(catalog_path, journal_path, |db| {
        // A parked or superseded attempt keeps its logical status. Its worker
        // still owns process teardown and settles that receipt on this attempt.
        let status: Option<String> = db
            .query_row(
                "SELECT status FROM collab_attempts WHERE project=?1 AND task=?2 AND id=?3",
                params![job.project_id, job.task_id, job.attempt_id],
                |row| row.get(0),
            )
            .optional()?;
        let Some(status) = status else {
            return Ok(());
        };
        let updated = db.execute(
            "UPDATE collab_attempts SET data=json_set(data,'$.externalProcessRelease',?1)
            WHERE project=?2 AND task=?3 AND id=?4 AND data->>'$.externalProcessRelease'='pending'",
            params![
                if released { "released" } else { "unconfirmed" },
                job.project_id,
                job.task_id,
                job.attempt_id
            ],
        )?;
        if status != "running" {
            if updated != 0 && released {
                retirement::advance(db, &job.project_id, &job.member_id)?;
            }
            return Ok(());
        }
        let task_data = task(db, &job.project_id, &job.task_id)?;
        let attempt_data = current_attempt(&task_data)?;
        if task_data["status"] == "waiting" {
            return Ok(());
        }
        if opt(attempt_data, "id") != Some(&job.attempt_id) || task_data["status"] == "cancelled" {
            return Ok(());
        }
        settle(
            db,
            &job.project_id,
            &task_data,
            attempt_data.clone(),
            outcome,
            result,
        )?;
        Ok(())
    })
    .map_err(|e| e.to_string())
}
pub(crate) fn external_cancelled(catalog_path: &FsPath, job: &ExternalJob) -> Result<bool, String> {
    let db = Connection::open(catalog_path).map_err(|e| e.to_string())?;
    db.busy_timeout(Duration::from_secs(5))
        .map_err(|e| e.to_string())?;
    let active:bool=db.query_row("SELECT EXISTS(SELECT 1 FROM collab_attempts a JOIN collab_tasks t ON a.project=t.project
        AND a.task=t.id JOIN collab_members m ON t.project=m.project AND t.member=m.id
        JOIN collab_registry r ON r.id=json_extract(m.data,'$.registrationId') WHERE a.project=?
        AND a.id=? AND t.status='running' AND a.status='running'
        AND coalesce(json_extract(t.data,'$.cancelRequested'),0)=0 AND json_extract(m.data,'$.enabled')
        AND json_extract(r.data,'$.enabled')
        AND json_extract(a.data,'$.registration.id')=r.id
        AND (NOT json_extract(a.data,'$.registration.networkAccess') OR json_extract(r.data,'$.networkAccess')))",params![job.project_id,job.attempt_id],|r|r.get(0)).map_err(|e|e.to_string())?;
    Ok(!active)
}
pub(crate) fn recover_external(catalog_path: &FsPath, journal_path: &FsPath) -> Result<(), String> {
    transaction(catalog_path, journal_path, |db| {
        let mut statement = db.prepare(
            "SELECT project,task FROM collab_attempts WHERE status='running'
            AND json_extract(data,'$.registration.kind')!='native' AND coalesce(json_extract(data,'$.registration.launchMode'),'managed')='managed'",
        )?;
        let ids = statement
            .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?
            .collect::<Result<Vec<_>, _>>()?;
        for (project_id, id) in ids {
            let task_data = task(db, &project_id, &id)?;
            settle(
                db,
                &project_id,
                &task_data,
                current_attempt(&task_data)?.clone(),
                "failed",
                "Host restarted before the external driver recorded an outcome",
            )?;
        }
        Ok(())
    })
    .map_err(|e| e.to_string())
}
