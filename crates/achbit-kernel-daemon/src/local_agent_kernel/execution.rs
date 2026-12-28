use super::*;

impl LocalAgentKernel {
    #[cfg(test)]
    pub(crate) fn execute(
        &self,
        request: LocalToolExecutionRequest,
    ) -> Result<Value, LocalAgentKernelError> {
        self.execute_with_progress(request, Default::default())
    }

    pub(crate) fn execute_with_progress(
        &self,
        request: LocalToolExecutionRequest,
        progress: achbit_kernel_runtime::executors::KernelProgressSink,
    ) -> Result<Value, LocalAgentKernelError> {
        let accepted = Instant::now();
        validate_request(&request)?;
        self.validate_session_snapshot(&request)?;
        if let Some(record) = self.records.read(&request.call_id)? {
            validate_record_replay(&record, &request)?;
            return Ok(execution_reply(&request, &record));
        }

        let prepared = match self.prepare_tool(&request) {
            Ok(prepared) => prepared,
            Err(error) if error.input_issues.is_some() => {
                return Ok(input_rejection_reply(&request, error));
            }
            Err(error) => return Err(error),
        };
        if let Some(targets) = prepared.file_mutation_targets() {
            self.validate_prepared_file_call(&request, &targets)?;
        }
        let admission = self.admit(&request, &prepared)?;
        match admission {
            Admission::ApprovalRequired => approval_reply(self, &request, &prepared),
            Admission::Denied { authority, error } => {
                let now = crate::now_text();
                let record = tool_record(
                    &request,
                    &prepared,
                    authority,
                    &now,
                    &now,
                    "denied",
                    None,
                    Some(error),
                )?;
                self.records.insert(&record)?;
                Ok(execution_reply(&request, &record))
            }
            Admission::Allowed(authority) => {
                let started_at = crate::now_text();
                let control = AttemptControl::default();
                {
                    let mut active = self.lock_active()?;
                    if active.contains_key(&request.call_id) {
                        return Err(LocalAgentKernelError::new(
                            "tool_call_in_progress",
                            "A tool call with the same callId is still running.",
                        ));
                    }
                    active.insert(
                        request.call_id.clone(),
                        ActiveCall {
                            request: request.clone(),
                            control: control.clone(),
                        },
                    );
                }
                self.jobs.notify_activity_changed();

                let final_result = (|| {
                    let mut prepared = prepared;
                    let mut authority = authority;
                    let targets = prepared.file_mutation_targets();
                    let _file_guard = targets
                        .as_ref()
                        .map(|targets| {
                            self.file_mutations.acquire(
                                &request.call_id,
                                targets.clone(),
                                &control.cancellation(),
                            )
                        })
                        .transpose()?
                        .flatten();
                    if _file_guard.is_some() {
                        // Preparation fixes target identity, never an authorization.
                        // Refresh only after ownership of the complete read/modify/write
                        // interval is available, including change snapshots.
                        let fresh = match self.prepare_tool(&request) {
                            Ok(fresh) => fresh,
                            Err(error) if error.input_issues.is_some() => {
                                return Ok(input_rejection_reply(&request, error));
                            }
                            Err(error) => return Err(error),
                        };
                        if fresh.file_mutation_targets() != targets {
                            return Err(LocalAgentKernelError::new(
                                "file_preparation_changed",
                                "The resolved file target changed while waiting for the lock.",
                            ));
                        }
                        self.validate_prepared_file_call(&request, targets.as_ref().unwrap())?;
                        prepared = fresh;
                        match self.admit(&request, &prepared)? {
                            Admission::Allowed(fresh_authority) => authority = fresh_authority,
                            Admission::ApprovalRequired => {
                                if control.claim_outcome().is_none() {
                                    return approval_reply(self, &request, &prepared);
                                }
                            }
                            Admission::Denied {
                                authority: denied_authority,
                                error,
                            } => {
                                if control.claim_outcome().is_none() {
                                    let now = crate::now_text();
                                    let record = tool_record(
                                        &request,
                                        &prepared,
                                        denied_authority,
                                        &started_at,
                                        &now,
                                        "denied",
                                        None,
                                        Some(error),
                                    )?;
                                    self.records.insert(&record)?;
                                    return Ok(execution_reply(&request, &record));
                                }
                            }
                        }
                    }
                    // An explicit connection decision is final. Publish the retry's
                    // start immediately, even if the plugin fails authentication again.
                    let github = prepared.is_direct_github();
                    let check_connection = github
                        && match &request.non_workspace_authority {
                            Some(grant) => !self.journal.github_connection_decided(
                                &request.session_id,
                                &grant.authority_id,
                            )?,
                            None => true,
                        };
                    let start_execution = control.start_execution();
                    if start_execution && (github || is_shell_tool(&prepared.operation)) {
                        // Session progress may follow the spawn. A Host crash must
                        // leave proof of the process even during authentication.
                        self.records
                            .track_process_launch(&request, github || prepared.is_host_process())?;
                    }
                    let result = start_execution.then(|| {
                        if !check_connection && !is_shell_tool(&prepared.operation)
                            && !matches!(&prepared.input, PreparedToolInput::Container { input, .. } if input.action != "inspect")
                        {
                            progress.started();
                        }
                        self.execute_prepared(
                            &prepared,
                            &request,
                            &authority,
                            control.cancellation(),
                            progress.clone(),
                        )
                    });
                    let cancel_phase = control.claim_outcome();
                    let completed_at = crate::now_text();
                    let timing = self.take_execution_timing(&request.attempt_id)?;
                    if check_connection && start_execution {
                        if let Some(reply) = tool_receipts::github_connection_reply(
                            &request,
                            &prepared,
                            result.as_ref().and_then(|r| r.as_ref().ok()),
                        )? {
                            if self.records.finish_github_probe(&request)? {
                                control.mark_approval_pending();
                                return Ok(reply);
                            }
                        }
                        progress.emit(
                            achbit_kernel_runtime::executors::KernelToolProgress::Started {
                                started_at: started_at.clone(),
                            },
                        );
                    }
                    let record_result = match (cancel_phase, result) {
                        (Some(ActivePhase::Prepared), _) => tool_record(
                            &request,
                            &prepared,
                            authority,
                            &started_at,
                            &completed_at,
                            "cancelled",
                            None,
                            None,
                        ),
                        (Some(ActivePhase::Executing), Some(Ok(result)))
                            if is_confirmed_workspace_shell_cancellation(&prepared, &result) =>
                        {
                            tool_record(
                                &request,
                                &prepared,
                                authority,
                                &started_at,
                                &completed_at,
                                "cancelled",
                                Some(result.output),
                                None,
                            )
                        }
                        (Some(ActivePhase::Executing), Some(Ok(result)))
                            if prepared.is_plugin_setup()
                                && result.output["status"] == "cancelled" =>
                        {
                            tool_record(
                                &request,
                                &prepared,
                                authority,
                                &started_at,
                                &completed_at,
                                "cancelled",
                                Some(result.output),
                                None,
                            )
                        }
                        (Some(ActivePhase::Executing), Some(Ok(result)))
                            if prepared.is_plugin_setup()
                                && result.output["status"] == "succeeded" =>
                        {
                            tool_record_from_execution_result(
                                &request,
                                &prepared,
                                authority,
                                &started_at,
                                &completed_at,
                                result,
                            )
                        }
                        (Some(ActivePhase::Executing), result) => {
                            let output = result
                                .as_ref()
                                .and_then(|value| value.as_ref().ok())
                                .map(|value| value.output.clone());
                            let failure = match result {
                                Some(Err(message)) => Some(message),
                                Some(Ok(result)) => result
                                    .error
                                    .map(|error| format!("{}: {}", error.code, error.message)),
                                None => None,
                            };
                            let mut message =
                                "Cancellation reached an executing tool effect. The outcome is unknown.".to_string();
                            if let Some(failure) = failure {
                                message
                                    .push_str(&format!(" Original execution failure: {failure}"));
                            }
                            tool_record(
                                &request,
                                &prepared,
                                authority,
                                &started_at,
                                &completed_at,
                                "indeterminate",
                                output,
                                Some(json!({
                                    "code": "tool_effect_outcome_unknown",
                                    "message": message,
                                })),
                            )
                        }
                        (None, Some(Ok(result))) => tool_record_from_execution_result(
                            &request,
                            &prepared,
                            authority,
                            &started_at,
                            &completed_at,
                            result,
                        ),
                        (None, Some(Err(message))) => {
                            let (outcome, code) = if prepared.is_github_write() {
                                ("indeterminate", "github_write_unconfirmed")
                            } else {
                                ("failed", "tool_execution_failed")
                            };
                            tool_record(
                                &request,
                                &prepared,
                                authority,
                                &started_at,
                                &completed_at,
                                outcome,
                                None,
                                Some(json!({"code":code,"message":message})),
                            )
                        }
                        (None, None) => Err(LocalAgentKernelError::new(
                            "tool_call_state_lost",
                            "The tool call lost its definitive state before execution.",
                        )),
                    };
                    record_result.and_then(|mut record| {
                        record["timing"] = json!({"owner":"kernel", "source":"sessionRun", "clockDomain":self.clock.domain,
                            "acceptToResultUs":accepted.elapsed().as_micros(),
                            "executor":timing,
                            "resultStore":{"coverage":"notMeasured"}});
                        self.records.insert(&record)?;
                        Ok(execution_reply(&request, &record))
                    })
                })();
                let remove_result = self
                    .lock_active()
                    .map(|mut active| active.remove(&request.call_id));
                control.finish();
                self.jobs.notify_activity_changed();
                remove_result?;
                final_result
            }
        }
    }

    fn cancel_recorded_call(
        &self,
        call_id: &str,
        attempt_id: &str,
        record: Value,
    ) -> Result<Value, LocalAgentKernelError> {
        if record.get("attemptId").and_then(Value::as_str) != Some(attempt_id) {
            return Err(LocalAgentKernelError::new(
                "tool_call_identity_conflict",
                "callId is bound to a different attemptId.",
            ));
        }
        if let Some(job_id) = record["output"]["job"]["jobId"].as_str() {
            self.jobs
                .control(
                    required_record_string(&record, "sessionId")?,
                    required_record_string(&record, "runId")?,
                    job_id,
                    "cancel",
                    None,
                    &KernelCancellationToken::default(),
                )
                .map_err(|message| {
                    LocalAgentKernelError::new("managed_process_cancel_failed", message)
                })?;
        }
        let outcome = required_record_string(&record, "outcome")?.to_string();
        Ok(cancel_reply(call_id, attempt_id, &outcome, Some(record)))
    }

    pub(crate) fn cancel(
        &self,
        call_id: &str,
        attempt_id: &str,
    ) -> Result<Value, LocalAgentKernelError> {
        validate_id("callId", call_id)?;
        validate_id("attemptId", attempt_id)?;
        if let Some(record) = self.records.read(call_id)? {
            return self.cancel_recorded_call(call_id, attempt_id, record);
        }
        let active = self.lock_active()?.get(call_id).cloned();
        let Some(active) = active else {
            // The attempt may have settled between the record read and the active lookup.
            if let Some(record) = self.records.read(call_id)? {
                return self.cancel_recorded_call(call_id, attempt_id, record);
            }
            return Ok(cancel_reply(call_id, attempt_id, "notFound", None));
        };
        if active.request.attempt_id != attempt_id {
            return Err(LocalAgentKernelError::new(
                "tool_call_identity_conflict",
                "callId is bound to a different attemptId.",
            ));
        }
        active.control.request_cancel();
        if !active.control.wait_complete(ATTEMPT_CLEANUP_TIMEOUT) {
            return Err(LocalAgentKernelError::new(
                "tool_cancel_cleanup_timeout",
                "Physical resource cleanup timed out after tool cancellation.",
            ));
        }
        let record = match self.records.read(call_id)? {
            Some(record) => record,
            None if active.control.completed_without_effect() => {
                return Ok(cancel_reply(call_id, attempt_id, "notFound", None));
            }
            None => return Err(LocalAgentKernelError::new(
                "tool_call_state_lost",
                "The tool execution owner did not write a unique terminal record after cleanup.",
            )),
        };
        validate_record_replay(&record, &active.request)?;
        let outcome = required_record_string(&record, "outcome")?.to_string();
        Ok(cancel_reply(call_id, attempt_id, &outcome, Some(record)))
    }

    fn execute_prepared(
        &self,
        prepared: &PreparedEffect,
        request: &LocalToolExecutionRequest,
        authority: &Value,
        cancellation: KernelCancellationToken,
        progress: achbit_kernel_runtime::executors::KernelProgressSink,
    ) -> Result<KernelToolExecutionResult, String> {
        let lease = prepared
            .binding
            .begin_attempt()
            .map_err(|error| format!("{}: {}", error.code, error.message))?;
        if let Some(output) = self.reuse_batch_search(prepared, request, authority)? {
            return Ok(KernelToolExecutionResult {
                invocation_id: request.attempt_id.clone(),
                outcome: KernelToolExecutionOutcome::Completed,
                output,
                error: None,
            });
        }
        self.execute_with_lease(prepared, request, authority, cancellation, progress, lease)
    }

    /// Admission and the binding lease belong to each attempt. Only discovery
    /// has a shareable observation here. Other local reads may run code or see edits.
    fn reuse_batch_search(
        &self,
        prepared: &PreparedEffect,
        request: &LocalToolExecutionRequest,
        authority: &Value,
    ) -> Result<Option<Value>, String> {
        let Some(candidate) = &request.same_batch_read_of else {
            return Ok(None);
        };
        if request.tool_name != "plugin.search"
            || prepared.binding.origin() != "coreBuiltin"
            || prepared.operation != request.tool_name
            || authority["source"] != "localRead"
            || request.non_workspace_authority.is_some()
            || !request.input.as_object().is_some_and(|o| o.len() == 1)
            || !request.input["query"]
                .as_str()
                .is_some_and(|q| !q.trim().is_empty())
        {
            return Ok(None);
        }
        let Some((id, attempt)) = self
            .journal
            .earlier_batch_call(
                &request.session_id,
                &request.run_id,
                &request.call_id,
                &request.attempt_id,
                &request.tool_name,
                &request.input,
            )
            .map_err(|e| e.message)?
        else {
            return Ok(None);
        };
        if &id != candidate {
            return Ok(None);
        }
        let Some(mut record) = self.records.read(&id).map_err(|e| e.message)? else {
            return Ok(None);
        };
        let effect = &record["preparedEffect"];
        if record["outcome"] != "completed"
            || !tool_receipts::record_matches_call(&record, request, &id, &attempt)
            || record["authority"] != *authority
            || record["timing"]["clockDomain"] != self.clock.domain
            || record["timing"]["executor"]["coverage"] != "measured"
            || effect["origin"] != "coreBuiltin"
            || effect["operation"] != prepared.operation
            || effect["providerRef"] != prepared.binding.provider_ref()
            || effect["canonicalInvocation"] != prepared.canonical_invocation
        {
            return Ok(None);
        }
        let page = &record["output"];
        if page.get("details").is_some()
            || page.get("related").is_some()
            || page.get("nextOffset") != Some(&Value::Null)
            || !page["plugins"]
                .as_array()
                .is_some_and(|items| !items.is_empty() && page["total"] == items.len())
        {
            return Ok(None);
        }
        let mut output = record["output"].take();
        output["reusedFromCallId"] = Value::String(id);
        Ok(Some(output))
    }

    fn execute_with_lease(
        &self,
        prepared: &PreparedEffect,
        request: &LocalToolExecutionRequest,
        authority: &Value,
        cancellation: KernelCancellationToken,
        progress: achbit_kernel_runtime::executors::KernelProgressSink,
        lease: PhysicalAttemptLease,
    ) -> Result<KernelToolExecutionResult, String> {
        if prepared.source_binding.is_some()
            || (prepared.generation.catalog.has_process_control()
                && (is_shell_tool(&prepared.operation)
                    || matches!(&prepared.input, PreparedToolInput::Container { input, .. } if input.action != "inspect")))
        {
            let kernel = self.clone();
            let mut inner = prepared.clone();
            inner.source_binding = None;
            let invocation_id = request.attempt_id.clone();
            let request = request.clone();
            let authority = authority.clone();
            // Transfer the already acquired lease; retirement cannot interrupt this owned job.
            let explicit_start = prepared.source_binding.is_some();
            let command = match &inner.input {
                PreparedToolInput::Builtin(
                    KernelCanonicalInvocation::ProcessShell { command, .. }
                    | KernelCanonicalInvocation::ProcessPowerShell { command, .. },
                ) => Some(command.clone()),
                PreparedToolInput::Container { input, .. } => {
                    Some(input.command.clone().unwrap_or_else(|| {
                        format!(
                            "container {} {}",
                            input.action,
                            input.image.as_deref().unwrap_or("")
                        )
                    }))
                }
                _ if inner.binding.uses_external_runtime() => Some(inner.operation.clone()),
                _ => None,
            }
            .ok_or("Managed command missing")?;
            let snapshot = json!({
                "jobId": random_id("job").map_err(|e| e.message)?,
                "sessionId": request.session_id, "runId": request.run_id, "callId": request.call_id,
                "toolName": inner.operation, "attemptId": invocation_id,
                "command": command,
                "targets": inner.logical_targets,
            });
            let job_id = snapshot["jobId"]
                .as_str()
                .ok_or("Missing job identity")?
                .to_owned();
            let execute = move |cancellation, progress| {
                kernel.execute_owned(
                    &inner,
                    &request,
                    &authority,
                    cancellation,
                    progress,
                    lease,
                    Some(&job_id),
                )
            };
            if !explicit_start {
                return self
                    .jobs
                    .foreground(snapshot, cancellation, progress, execute);
            }
            let job = self.jobs.start(snapshot, execute)?;
            return Ok(KernelToolExecutionResult {
                invocation_id,
                outcome: KernelToolExecutionOutcome::Completed,
                output: json!({ "job": job }),
                error: None,
            });
        }
        if let PreparedToolInput::Process(input) = &prepared.input {
            let job = self.jobs.control(
                &request.session_id,
                &request.run_id,
                input.job_id.as_deref().ok_or("jobId missing")?,
                if input.action == "wait" {
                    "status"
                } else {
                    &input.action
                },
                input.wait_seconds,
                &cancellation,
            )?;
            return Ok(KernelToolExecutionResult {
                invocation_id: request.attempt_id.clone(),
                outcome: KernelToolExecutionOutcome::Completed,
                output: if input.action == "wait" {
                    json!({ "job": job, "wait": {
                    "jobId": input.job_id, "timeoutSeconds": input.wait_seconds } })
                } else {
                    json!({ "job": job })
                },
                error: None,
            });
        }
        self.execute_owned(
            prepared,
            request,
            authority,
            cancellation,
            progress,
            lease,
            None,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn execute_owned(
        &self,
        prepared: &PreparedEffect,
        request: &LocalToolExecutionRequest,
        authority: &Value,
        cancellation: KernelCancellationToken,
        progress: achbit_kernel_runtime::executors::KernelProgressSink,
        lease: PhysicalAttemptLease,
        job_id: Option<&str>,
    ) -> Result<KernelToolExecutionResult, String> {
        let workspace_authority = if authority["source"] == "composite" {
            &authority["workspaceAuthority"]
        } else {
            authority
        };
        let workspace_write_targets = if is_shell_tool(&prepared.operation)
            && prepared.process_execution_scope.as_deref() == Some("workspace")
            && workspace_authority["source"] == "plan"
        {
            let root = prepared
                .workspace_policy
                .as_ref()
                .map(|policy| policy.root.as_path())
                .ok_or("workspace root missing")?;
            let boundary = WorkspaceBoundary::new(root);
            let paths = workspace_authority["writablePaths"]
                .as_array()
                .ok_or("Plan writablePaths missing")?;
            Some(
                paths
                    .iter()
                    .map(|target| {
                        let path = target["path"]
                            .as_str()
                            .ok_or("Plan writable path missing")?;
                        let resolved = boundary.resolve_mutation(path).map_err(|error| error.to_string())?;
                        if target["kind"] != "directory" || resolved == std::fs::canonicalize(root).map_err(|e| e.to_string())? {
                            return Err("Shell writablePaths must name test/output directories, not project files or the workspace root".into());
                        }
                        Ok(achbit_kernel_runtime::executors::WorkspaceWriteTarget { path: resolved, directory: true })
                    })
                    .collect::<Result<Vec<_>, String>>()?,
            )
        } else {
            None
        };
        let result = self.invoke_measured(
            prepared,
            &request.attempt_id,
            Some((request, job_id)),
            KernelToolExecutionContext {
                output_directory: Some(
                    self.session_output_directory(&request.session_id)
                        .join(output_directory_key(&request.attempt_id)),
                ),
                workspace_root: prepared.workspace_root.clone(),
                workspace_id: prepared.workspace_id.clone(),
                private_resolved_targets: prepared.private_resolved_targets.clone(),
                workspace_write_targets,
                file_access: prepared.execution_file_access(),
                cancellation,
                progress,
            },
        );
        drop(lease);
        result
    }

    pub(super) fn invoke_measured(
        &self,
        prepared: &PreparedEffect,
        attempt_id: &str,
        owner: Option<(&LocalToolExecutionRequest, Option<&str>)>,
        context: KernelToolExecutionContext,
    ) -> Result<KernelToolExecutionResult, String> {
        let started_at = crate::now_text();
        let start_offset_us = self.clock.origin.elapsed().as_micros();
        let start = Instant::now();
        let result = (|| {
            // The unit-test harness cannot re-enter the packaged kernel CLI.
            #[cfg(windows)]
            if let Some((request, Some(job_id))) = owner.filter(|_| !cfg!(test)) {
                if let Some(owner) =
                    windows_owner::Launch::native(prepared, request, job_id, &context)
                {
                    return owner.execute(&self.records, context);
                }
            }
            let invoke = |cleanup: &mut Option<crate::local_agent_cli::StopFailure>| {
                prepared
                    .binding
                    .invoke(attempt_id, prepared.input.clone(), context, cleanup)
            };
            if let Some((request, job_id)) = owner.filter(|_| prepared.binding.uses_cli()) {
                return self.records.with_cli_cleanup(request, job_id, invoke);
            }
            let mut cleanup = None;
            let result = invoke(&mut cleanup);
            if let Some(error) = cleanup {
                eprintln!("CLI attempt {attempt_id}: {error}");
            }
            result.map_err(|error| format!("{}: {}", error.code, error.message))
        })();
        let elapsed = start.elapsed();
        let timing = json!({
            "owner":"kernel", "phase":"executor", "clockDomain":self.clock.domain,
            "threadId":format!("{:?}", std::thread::current().id()),
            "startedAt":started_at, "completedAt":crate::now_text(),
            "startOffsetUs":start_offset_us, "endOffsetUs":start_offset_us + elapsed.as_micros(),
            "durationUs":elapsed.as_micros(), "coverage":"measured",
        });
        self.measurements
            .lock()
            .map_err(|_| "tool_timing_lock_failed".to_owned())?
            .insert(attempt_id.to_owned(), timing);
        result
    }

    pub(super) fn take_execution_timing(
        &self,
        attempt_id: &str,
    ) -> Result<Value, LocalAgentKernelError> {
        Ok(self
            .measurements
            .lock()
            .map_err(|_| {
                LocalAgentKernelError::new("tool_timing_lock_failed", "Tool timing lock poisoned")
            })?
            .remove(attempt_id)
            .unwrap_or_else(|| json!({"phase":"executor","coverage":"notApplicable"})))
    }
}
