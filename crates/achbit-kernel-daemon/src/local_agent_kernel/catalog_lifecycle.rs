use super::*;

impl LocalAgentKernel {
    pub(crate) fn prepare_run_containers(
        &self,
        session_id: &str,
        run_id: &str,
        execution_path: &str,
    ) -> Result<Arc<crate::container_tools::Containers>, LocalAgentKernelError> {
        let key = (session_id.to_owned(), run_id.to_owned());
        if let Some(adapter) = self.lock_generations()?.run_containers.get(&key) {
            return Ok(Arc::clone(adapter));
        }
        // Publish ownership only when bind_run_catalog succeeds. A failed preparation
        // cannot have executed container tools and must not leave a run registry entry.
        crate::container_tools::Containers::new(execution_path)
            .map(Arc::new)
            .map_err(|error| LocalAgentKernelError::new("container_plugin_unavailable", error))
    }

    fn release_run_containers(
        &self,
        session_id: &str,
        run_id: &str,
    ) -> Result<(), LocalAgentKernelError> {
        let key = (session_id.to_owned(), run_id.to_owned());
        let adapter = self.lock_generations()?.run_containers.get(&key).cloned();
        if let Some(adapter) = adapter {
            // Docker I/O runs outside the registry lock. Failed cleanup retains the
            // owner and its remaining containers so release/shutdown can retry.
            adapter
                .dispose()
                .map_err(|error| LocalAgentKernelError::new("container_cleanup_failed", error))?;
            self.lock_generations()?.run_containers.remove(&key);
        }
        Ok(())
    }

    pub(crate) fn prepare_generation(
        extension_generation_ref: &str,
        executor_config: KernelExecutorConfig,
        secret_provider: Arc<dyn SecretProvider>,
        mcp: McpRuntime,
        permissions: LocalAgentPermissionPolicy,
        selection: &crate::local_agent_recipe::ToolSelection,
        enable_web_search: bool,
        product: Arc<crate::local_agent_product_tools::ProductTools>,
    ) -> Result<PreparedKernelGeneration, LocalAgentKernelError> {
        let catalog = ToolCatalogSnapshot::prepare(
            extension_generation_ref,
            executor_config.clone(),
            secret_provider,
            mcp,
            enable_web_search,
            product,
            selection,
        )
        .map_err(catalog_error)?;
        Ok(PreparedKernelGeneration {
            generation: Arc::new(KernelGeneration {
                catalog,
                executor_config,
                permissions,
            }),
        })
    }

    pub(crate) fn bind_run_catalog(
        &self,
        request: PrepareToolCatalogRequest,
        prepared: PreparedKernelGeneration,
    ) -> Result<Value, LocalAgentKernelError> {
        for (field, value) in [
            ("sessionId", request.session_id.as_str()),
            ("runId", request.run_id.as_str()),
            (
                "extensionGenerationRef",
                request.extension_generation_ref.as_str(),
            ),
        ] {
            validate_id(field, value)?;
        }
        let generation = prepared.generation;
        let key = RunCatalogKey {
            session_id: request.session_id.clone(),
            run_id: request.run_id.clone(),
            snapshot_ref: generation.catalog.snapshot_ref().to_string(),
        };
        {
            let mut state = self.lock_generations()?;
            if state.released_run_bindings.contains_key(&key) {
                return Err(LocalAgentKernelError::new(
                    "tool_catalog_run_already_released",
                    "The released catalog lease cannot be reacquired for this run.",
                ));
            }
            if let Some(existing) = state.run_bindings.get(&key) {
                if existing.catalog.extension_generation_ref() != request.extension_generation_ref
                    || existing.catalog.snapshot_ref() != generation.catalog.snapshot_ref()
                {
                    return Err(LocalAgentKernelError::new(
                        "tool_catalog_run_identity_conflict",
                        "The run is pinned to a different ExtensionGenerationRef or catalog snapshot.",
                    ));
                }
            } else {
                if generation.catalog.extension_generation_ref() != request.extension_generation_ref
                {
                    return Err(LocalAgentKernelError::new(
                        "extension_generation_identity_conflict",
                        "Prepared generation differs from the requested ExtensionGenerationRef.",
                    ));
                }
                if let Some(adapter) = generation.catalog.container_runtime() {
                    let run_key = (request.session_id.clone(), request.run_id.clone());
                    if let Some(existing) = state.run_containers.get(&run_key) {
                        if !Arc::ptr_eq(existing, &adapter) {
                            return Err(LocalAgentKernelError::new(
                                "container_runtime_identity_conflict",
                                "All tool views in this run must share a container owner.",
                            ));
                        }
                    } else {
                        state.run_containers.insert(run_key, adapter);
                    }
                }
                state.run_bindings.insert(key, Arc::clone(&generation));
            }
        }
        Ok(catalog_prepare_reply(&request, &generation.catalog))
    }

    /// Session calls only after old logical requests and approvals have settled.
    /// Physical attempts/jobs retain their existing lease; this never cancels them.
    pub(crate) fn retire_tool_views(
        &self,
        session_id: &str,
        run_id: &str,
        keep_catalog_ref: &str,
    ) -> Result<(), LocalAgentKernelError> {
        validate_id("sessionId", session_id)?;
        validate_id("runId", run_id)?;
        validate_id("keepKernelCatalogSnapshotRef", keep_catalog_ref)?;
        let mut state = self.lock_generations()?;
        let keep = RunCatalogKey {
            session_id: session_id.to_owned(),
            run_id: run_id.to_owned(),
            snapshot_ref: keep_catalog_ref.to_owned(),
        };
        if !state.run_bindings.contains_key(&keep) {
            return Err(LocalAgentKernelError::new(
                "tool_catalog_keep_binding_missing",
                "The tool view retained for this request is missing or retired.",
            ));
        }
        let keys: Vec<_> = state
            .run_bindings
            .keys()
            .filter(|key| key.session_id == session_id && key.run_id == run_id && **key != keep)
            .cloned()
            .collect();
        for key in keys {
            let generation = state
                .run_bindings
                .remove(&key)
                .expect("selected binding exists");
            let still_pinned = state
                .run_bindings
                .values()
                .any(|candidate| Arc::ptr_eq(candidate, &generation));
            let retirement = (!still_pinned).then(|| generation.catalog.retirement());
            state.released_run_bindings.insert(
                key,
                ReleasedRunBinding {
                    retirement,
                    recovered_after_restart: false,
                },
            );
        }
        let mut errors = Vec::new();
        for (key, released) in &state.released_run_bindings {
            if key.session_id == session_id && key.run_id == run_id {
                if let Some(retirement) = &released.retirement {
                    if let Err(error) = retirement.retire() {
                        errors.push(format!("{}: {}", error.code, error.message));
                    }
                }
            }
        }
        if errors.is_empty() {
            Ok(())
        } else {
            Err(LocalAgentKernelError::new(
                "tool_view_retire_failed",
                errors.join("; "),
            ))
        }
    }

    /// Read the startup identity under the generation lock, then release the
    /// lock before consulting durable stop and resource evidence on demand.
    pub(crate) fn previous_approval_state(
        &self,
        session_id: String,
        run_id: String,
        snapshot_ref: String,
        check_evidence: bool,
    ) -> Result<&'static str, LocalAgentKernelError> {
        let key = RunCatalogKey {
            session_id,
            run_id,
            snapshot_ref,
        };
        {
            let state = self.lock_generations()?;
            if state.previous_owner_bindings.get(&key) != Some(&false)
                || state.run_bindings.contains_key(&key)
                || state.released_run_bindings.contains_key(&key)
            {
                return Ok("missing");
            }
        }
        if self
            .journal
            .has_stop_or_finish(&key.session_id, &key.run_id)?
            || check_evidence
                && !self
                    .missing_cleanup(&key.session_id, &key.run_id)?
                    .is_empty()
        {
            return Ok("blocked");
        }
        Ok("previous")
    }

    pub(crate) fn release_catalog(
        &self,
        request: ReleaseToolCatalogRequest,
    ) -> Result<Value, LocalAgentKernelError> {
        for (field, value) in [
            ("sessionId", request.session_id.as_str()),
            ("runId", request.run_id.as_str()),
            (
                "kernelCatalogSnapshotRef",
                request.kernel_catalog_snapshot_ref.as_str(),
            ),
        ] {
            validate_id(field, value)?;
        }
        let key = RunCatalogKey {
            session_id: request.session_id.clone(),
            run_id: request.run_id.clone(),
            snapshot_ref: request.kernel_catalog_snapshot_ref.clone(),
        };
        let missing_binding = || {
            LocalAgentKernelError::new(
                "tool_catalog_run_binding_not_found",
                "Physical catalog binding lost. Cannot confirm release of the previous instance.",
            )
        };
        let previous = {
            let state = self.lock_generations()?;
            let bound = state.run_bindings.contains_key(&key)
                || state.released_run_bindings.contains_key(&key);
            match state.previous_owner_bindings.get(&key).copied() {
                Some(true) => Some(true),
                Some(false) if !bound => Some(false),
                _ if bound => None,
                _ => return Err(missing_binding()),
            }
        };
        if let Some(was_finishing) = previous {
            if !was_finishing
                && !self
                    .journal
                    .has_finishing_stop(&key.session_id, &key.run_id)
                    .map_err(|error| LocalAgentKernelError::new(error.code, error.message))?
            {
                return Err(missing_binding());
            }
            if !self
                .missing_cleanup(&key.session_id, &key.run_id)?
                .is_empty()
            {
                return Err(LocalAgentKernelError::new(
                    "run_runtime_cleanup_unconfirmed",
                    "Previous tool execution or external resource release remains unconfirmed. Restart cannot replace a cleanup receipt.",
                ));
            }
        }
        // Final run cleanup still drains jobs even when the requested initial view retired earlier.
        self.cancel_and_drain_attempts(Some((&request.session_id, &request.run_id)))?;
        self.release_prepared_file_calls(Some((&request.session_id, &request.run_id)))?;
        self.jobs
            .release_run(&request.session_id, &request.run_id)
            .map_err(|e| LocalAgentKernelError::new("managed_process_cleanup_failed", e))?;
        #[cfg(windows)]
        self.records
            .release_windows_owners(&request.session_id, &request.run_id)?;
        self.release_run_containers(&request.session_id, &request.run_id)?;
        self.desktop
            .release_run(&request.session_id, &request.run_id)
            .map_err(|e| LocalAgentKernelError::new("computer_sharing_cleanup_failed", e))?;
        if previous.is_none()
            && self
                .records
                .has_unconfirmed_cli_cleanup(&key.session_id, &key.run_id)?
        {
            return Err(LocalAgentKernelError::new(
                "run_runtime_cleanup_unconfirmed",
                "CLI process tree cleanup could not be confirmed.",
            ));
        }
        let mut state = self.lock_generations()?;
        let already_released = state.released_run_bindings.contains_key(&key);
        if let Some(generation) = state.run_bindings.remove(&key) {
            let still_pinned = state
                .run_bindings
                .values()
                .any(|candidate| Arc::ptr_eq(candidate, &generation));
            let retirement = (!still_pinned).then(|| generation.catalog.retirement());
            state.released_run_bindings.insert(
                key.clone(),
                ReleasedRunBinding {
                    retirement,
                    recovered_after_restart: false,
                },
            );
        }
        if previous.is_some() {
            // Cleanup is per run. A previous Host may have prepared several
            // views, but Session sends only its initial view after a restart.
            // Keep a separate idempotent receipt for each known snapshot.
            let KernelGenerationState {
                previous_owner_bindings,
                released_run_bindings,
                ..
            } = &mut *state;
            previous_owner_bindings.retain(|view, _| {
                if view.session_id != key.session_id || view.run_id != key.run_id {
                    return true;
                }
                released_run_bindings
                    .entry(view.clone())
                    .or_insert(ReleasedRunBinding {
                        retirement: None,
                        recovered_after_restart: true,
                    });
                false
            });
        }
        let released = state
            .released_run_bindings
            .get(&key)
            .expect("validated run binding exists");
        if let Some(retirement) = &released.retirement {
            retirement.finish().map_err(catalog_error)?;
        }
        let mut reply = catalog_release_reply(&request, already_released);
        if released.recovered_after_restart {
            reply["recoveredAfterRestart"] = json!(true);
        }
        Ok(reply)
    }

    fn missing_cleanup(
        &self,
        session: &str,
        run: &str,
    ) -> Result<Vec<UnconfirmedResource>, LocalAgentKernelError> {
        let facts = self.journal.run_cleanup_facts(session, run)?;
        self.records.missing_cleanup(session, run, facts)
    }

    // Archive admission fences execution. Transfer only pending identities in
    // the deletion transaction, then retire every binding to the deleted journal.
    pub(crate) fn delete_cold_archive<T>(
        &self,
        session: &str,
        delete: impl FnOnce(&[UnconfirmedResource]) -> Result<T, LocalAgentStoreError>,
    ) -> Result<T, LocalAgentStoreError> {
        let runs: HashSet<_> = self
            .lock_generations()
            .map_err(|e| LocalAgentStoreError::new(e.code, e.message))?
            .previous_owner_bindings
            .keys()
            .filter(|view| view.session_id == session)
            .map(|view| view.run_id.clone())
            .collect();
        let mut pending = Vec::new();
        for run in runs {
            pending.extend(
                self.missing_cleanup(session, &run)
                    .map_err(|e| LocalAgentStoreError::new(e.code, e.message))?,
            );
        }
        let result = delete(&pending)?;
        let mut state = self
            .lock_generations()
            .map_err(|e| LocalAgentStoreError::new(e.code, e.message))?;
        state
            .previous_owner_bindings
            .retain(|view, _| view.session_id != session);
        state
            .released_run_bindings
            .retain(|view, _| view.session_id != session);
        Ok(result)
    }

    pub(crate) fn current_archive_owner(
        &self,
        ids: &std::collections::HashSet<&str>,
    ) -> Result<Option<(String, String)>, LocalAgentKernelError> {
        let state = self.lock_generations()?;
        let owner = state
            .run_bindings
            .keys()
            .map(|key| (&key.session_id, &key.run_id))
            .chain(
                state
                    .run_containers
                    .keys()
                    .map(|(session, run)| (session, run)),
            )
            .find(|(session, _)| ids.contains(session.as_str()));
        Ok(owner.map(|(session, run)| (session.clone(), run.clone())))
    }

    pub(crate) fn shutdown_plugins(&self) -> Result<(), LocalAgentKernelError> {
        #[cfg(feature = "debug-control")]
        self.shutdown_debug_operations()?;
        self.cancel_and_drain_attempts(None)?;
        self.release_prepared_file_calls(None)?;
        self.jobs
            .shutdown()
            .map_err(|e| LocalAgentKernelError::new("managed_process_cleanup_failed", e))?;
        let (generations, runs) = {
            let state = self.lock_generations()?;
            let mut generations = Vec::new();
            for generation in state.run_bindings.values() {
                if !generations
                    .iter()
                    .any(|candidate| Arc::ptr_eq(candidate, generation))
                {
                    generations.push(Arc::clone(generation));
                }
            }
            let mut runs: std::collections::HashSet<_> = state
                .run_bindings
                .keys()
                .map(|key| (key.session_id.clone(), key.run_id.clone()))
                .collect();
            runs.extend(state.run_containers.keys().cloned());
            (generations, runs)
        };
        let mut errors = Vec::new();
        for (session_id, run_id) in runs {
            if let Err(error) = self.release_run_containers(&session_id, &run_id) {
                errors.push(format!("{}: {}", error.code, error.message));
            }
            if let Err(error) = self.desktop.release_run(&session_id, &run_id) {
                errors.push(format!("computer_sharing_cleanup_failed: {error}"));
            }
        }
        if let Err(error) = self.desktop.stop() {
            errors.push(format!("computer_host_cleanup_failed: {error}"));
        }
        if let Err(error) = dispose_generations(generations) {
            errors.push(format!("{}: {}", error.code, error.message));
        }
        let state = self.lock_generations()?;
        for released in state.released_run_bindings.values() {
            if let Some(retirement) = &released.retirement {
                if let Err(error) = retirement.finish() {
                    errors.push(format!("{}: {}", error.code, error.message));
                }
            }
        }
        if errors.is_empty() {
            Ok(())
        } else {
            Err(LocalAgentKernelError::new(
                "tool_provider_dispose_failed",
                errors.join("; "),
            ))
        }
    }

    fn cancel_and_drain_attempts(
        &self,
        target_run: Option<(&str, &str)>,
    ) -> Result<(), LocalAgentKernelError> {
        let matches_target = |call: &ActiveCall| {
            target_run.map_or(true, |(session_id, run_id)| {
                call.request.session_id == session_id && call.request.run_id == run_id
            })
        };
        let attempts = {
            let active = self.lock_active()?;
            active
                .values()
                .filter(|call| matches_target(call))
                .map(|call| call.control.clone())
                .collect::<Vec<_>>()
        };
        for control in &attempts {
            control.request_cancel();
        }
        let deadline = Instant::now() + ATTEMPT_CLEANUP_TIMEOUT;
        for control in attempts {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() || !control.wait_complete(remaining) {
                return Err(LocalAgentKernelError::new(
                    "tool_runtime_cleanup_timeout",
                    "Kernel attempt cleanup timed out.",
                ));
            }
        }
        if self
            .lock_active()?
            .values()
            .any(|call| matches_target(call))
        {
            return Err(LocalAgentKernelError::new(
                "tool_runtime_cleanup_incomplete",
                "The kernel attempt still has an active call after cleanup.",
            ));
        }
        Ok(())
    }

    // Quarantine is just an atomic rename. Recursive reclamation runs after
    // releasing the admission lock, against the detached generation only.
    pub(crate) fn while_cache_idle<T>(
        &self,
        quarantine: impl FnOnce() -> Result<T, String>,
    ) -> Result<T, String> {
        let bindings = self.lock_generations().map_err(|e| e.message)?;
        if !bindings.run_bindings.is_empty()
            || !bindings.previous_owner_bindings.is_empty()
            || !bindings.run_containers.is_empty()
            || self.jobs.has_active_work()?
        {
            return Err("storage_cache_in_use".into());
        }
        // Hold admission across this indexed lookup: an archive may have
        // atomically transferred its last binding to the evidence store.
        if self
            .records
            .unresolved_cache_user()
            .map_err(|e| e.message)?
        {
            return Err("storage_cache_cleanup_unconfirmed".into());
        }
        quarantine()
    }
}

pub(super) fn catalog_prepare_reply(
    request: &PrepareToolCatalogRequest,
    catalog: &ToolCatalogSnapshot,
) -> Value {
    json!({
        "schemaVersion": KERNEL_REPLY_VERSION,
        "type": "tool.catalog.prepared",
        "sessionId": request.session_id,
        "runId": request.run_id,
        "extensionGenerationRef": catalog.extension_generation_ref(),
        "kernelCatalogSnapshotRef": catalog.snapshot_ref(),
        "tools": catalog.provider_view(),
    })
}

pub(super) fn catalog_release_reply(
    request: &ReleaseToolCatalogRequest,
    already_released: bool,
) -> Value {
    json!({
        "schemaVersion": KERNEL_REPLY_VERSION,
        "type": "tool.catalog.released",
        "sessionId": request.session_id,
        "runId": request.run_id,
        "kernelCatalogSnapshotRef": request.kernel_catalog_snapshot_ref,
        "released": true,
        "alreadyReleased": already_released,
    })
}

pub(super) fn dispose_generations(
    generations: Vec<Arc<KernelGeneration>>,
) -> Result<(), LocalAgentKernelError> {
    let mut errors = Vec::new();
    for generation in generations {
        if let Err(error) = generation.catalog.dispose() {
            errors.push(format!("{}: {}", error.code, error.message));
        }
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(LocalAgentKernelError::new(
            "tool_provider_dispose_failed",
            errors.join("; "),
        ))
    }
}

pub(super) fn catalog_error(error: ToolCatalogError) -> LocalAgentKernelError {
    let input_issues = error.input_issues.or_else(|| {
        (error.code == "tool_input_invalid")
            .then(|| vec![ToolInputIssue::new("$", "toolInput", &error.message, None)])
    });
    LocalAgentKernelError {
        code: error.code,
        message: error.message,
        input_issues,
    }
}
