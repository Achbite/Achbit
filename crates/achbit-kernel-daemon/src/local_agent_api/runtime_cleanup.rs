use super::*;

impl LocalAgentRuntime {
    pub(super) fn retire_tool_views(
        &self,
        request: RetireToolViewsRequest,
    ) -> Result<Value, RunPreparationError> {
        let key = PreparedRunKey {
            session_id: request.session_id.clone(),
            run_id: request.run_id.clone(),
        };
        let run_transition = self.run_transition(&key)?;
        let _run_transition = run_transition.lock().map_err(|_| {
            RunPreparationError::new(
                "run_transition_lock_failed",
                "Run transition lock poisoned.",
            )
        })?;
        let _transition = self.runtime_transition().map_err(|message| {
            RunPreparationError::new("runtime_transition_lock_failed", message)
        })?;
        let mut prepared_runs = self.prepared_runs.lock().map_err(|_| {
            RunPreparationError::new(
                "prepared_run_registry_lock_failed",
                "Prepared run registry lock poisoned.",
            )
        })?;
        let views = prepared_runs.get_mut(&key).ok_or_else(|| {
            RunPreparationError::new(
                "prepared_run_missing",
                "No prepared tool view for this run.",
            )
        })?;
        if !views.iter().any(|view| {
            view.mcp.is_some()
                && view.kernel_catalog_snapshot_ref == request.keep_kernel_catalog_snapshot_ref
        }) {
            return Err(RunPreparationError::new(
                "tool_catalog_keep_binding_missing",
                "Retained tool view missing or retired.",
            ));
        }
        let result = self.kernel.retire_tool_views(
            &request.session_id,
            &request.run_id,
            &request.keep_kernel_catalog_snapshot_ref,
        );
        // Kernel has accepted retirement even when a disposer reports failure. Never reuse
        // those physical views; keep their original response identities for final release.
        if result
            .as_ref()
            .err()
            .is_none_or(|error| error.code == "tool_view_retire_failed")
        {
            for view in views.iter_mut().filter(|view| {
                view.kernel_catalog_snapshot_ref != request.keep_kernel_catalog_snapshot_ref
            }) {
                view.mcp = None;
            }
        }
        result.map_err(RunPreparationError::from)?;
        Ok(
            json!({ "sessionId": request.session_id, "runId": request.run_id,
            "keepKernelCatalogSnapshotRef": request.keep_kernel_catalog_snapshot_ref }),
        )
    }

    pub(super) fn rollback_run_preparation(
        &self,
        mut failure: RunPreparationError,
        session_id: &str,
        run_id: &str,
        catalog_ref: &str,
        release_provider: bool,
    ) -> RunPreparationError {
        if let Err(error) = self.kernel.release_catalog(ReleaseToolCatalogRequest::new(
            session_id,
            run_id,
            catalog_ref,
        )) {
            failure.message.push_str(&format!(
                ". Initialization rollback cleanup failed {}: {}",
                error.code, error.message
            ));
        }
        if release_provider {
            if let Err(message) = self.provider_runtimes.release(session_id, run_id) {
                failure.message.push_str(&format!(
                    ". Initialization rollback cleanup failed provider_runtime_release_failed: {message}"
                ));
            }
        }
        failure
    }

    pub(super) fn release_run_runtime(
        &self,
        request: ReleaseToolCatalogRequest,
    ) -> Result<Value, RunPreparationError> {
        let key = PreparedRunKey {
            session_id: request.session_id().to_string(),
            run_id: request.run_id().to_string(),
        };
        let run_transition = self.run_transition(&key)?;
        let _run_transition = run_transition.lock().map_err(|_| {
            RunPreparationError::new(
                "run_transition_lock_failed",
                "Run transition lock poisoned.",
            )
        })?;
        let _transition = self.runtime_transition().map_err(|message| {
            RunPreparationError::new("runtime_transition_lock_failed", message)
        })?;
        let mut prepared_runs = self.prepared_runs.lock().map_err(|_| {
            RunPreparationError::new(
                "prepared_run_registry_lock_failed",
                "Prepared run registry lock poisoned.",
            )
        })?;
        if let Some(prepared) = prepared_runs.get(&key) {
            if !prepared.iter().any(|view| {
                view.kernel_catalog_snapshot_ref == request.kernel_catalog_snapshot_ref()
            }) {
                return Err(RunPreparationError::new(
                    "tool_catalog_release_identity_conflict",
                    "KernelCatalogSnapshotRef differs from the prepared run.",
                ));
            }
        }
        let mut failures = Vec::new();
        if let Some(views) = prepared_runs.get(&key) {
            for view in views.iter().filter(|view| {
                view.kernel_catalog_snapshot_ref != request.kernel_catalog_snapshot_ref()
            }) {
                if let Err(error) = self.kernel.release_catalog(ReleaseToolCatalogRequest::new(
                    &key.session_id,
                    &key.run_id,
                    &view.kernel_catalog_snapshot_ref,
                )) {
                    failures.push(RunPreparationError::from(error));
                }
            }
        }
        let response = self
            .kernel
            .release_catalog(request)
            .map_err(RunPreparationError::from);
        if let Err(message) = self.provider_runtimes.release(&key.session_id, &key.run_id) {
            failures.push(RunPreparationError::new(
                "provider_runtime_release_failed",
                message,
            ));
        }
        if let Err(error) = &response {
            failures.push(RunPreparationError::new(error.code, error.message.clone()));
        }
        if !failures.is_empty() {
            let mut failure = failures.remove(0);
            for error in failures {
                failure
                    .message
                    .push_str(&format!("; {}: {}", error.code, error.message));
            }
            return Err(failure);
        }
        let response = response?;
        prepared_runs.remove(&key);
        Ok(response)
    }

    /// The Session has claimed these IDs; do not open an Actor or ask any resource to stop.
    pub(super) fn with_deletable_archives<'a, T>(
        &self,
        session_ids: impl IntoIterator<Item = &'a str>,
        operation: impl FnOnce() -> Result<T, LocalAgentStoreError>,
    ) -> Result<T, LocalAgentStoreError> {
        let ids: std::collections::HashSet<_> = session_ids.into_iter().collect();
        if ids.is_empty() || ids.iter().any(|id| !crate::conversation_api::valid_id(id)) {
            return Err(LocalAgentStoreError::new(
                "local_agent_identity_invalid",
                "Invalid sessionId for archive deletion",
            ));
        }
        // Never wait for an individual run while holding the transition registry. Other
        // paths take its short registration lock *before* any run/prepare/Kernel locks.
        let prepared = self.prepared_runs.lock().map_err(|_| {
            LocalAgentStoreError::new(
                "prepared_run_registry_lock_failed",
                "Prepared run registry lock poisoned.",
            )
        })?;
        let admission = self.run_transitions.lock().map_err(|_| {
            LocalAgentStoreError::new(
                "run_transition_lock_failed",
                "Run transition registry lock poisoned.",
            )
        })?;
        let retained = prepared
            .keys()
            .chain(
                admission
                    .iter()
                    .filter_map(|(key, owner)| (owner.strong_count() > 0).then_some(key)),
            )
            .find(|key| ids.contains(key.session_id.as_str()));
        // A failed preparation rollback may leave a Kernel binding before publication
        // to prepared_runs. Previous-Host identities and completed receipts are not leases.
        let owner = match retained {
            Some(key) => Some((key.session_id.clone(), key.run_id.clone())),
            None => self
                .kernel
                .current_archive_owner(&ids)
                .map_err(|error| LocalAgentStoreError::new(error.code, error.message))?,
        };
        if let Some((session, run)) = owner {
            return Err(LocalAgentStoreError::new(
                "session_delete_active_run",
                format!("This Host still owns run {run} in {session}. Finish its cleanup before deleting the conversation."),
            ));
        }
        drop(prepared);
        let result = operation(); // Hold admission (not the Kernel locks) through the actual DELETE.
        drop(admission);
        result
    }

    pub(super) fn delete_session_archive(
        &self,
        session_id: &str,
    ) -> Result<usize, LocalAgentStoreError> {
        self.with_deletable_archives([session_id], || {
            self.kernel.delete_cold_archive(session_id, |resources| {
                self.journal.delete_archive(
                    self.session_store_path.as_ref(),
                    self.tool_record_store_path.as_ref(),
                    session_id,
                    resources,
                )
            })
        })
    }
}
