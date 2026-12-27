use super::*;

impl LocalAgentJournal {
    pub(crate) fn active_plan_authorities(
        &self,
        session_id: &str,
    ) -> Result<Option<Vec<Value>>, LocalAgentStoreError> {
        validate_id("sessionId", session_id)?;
        let model = self.permission_model()?;
        let mut authorities = model.authorities.active_plan(session_id);
        if let Some(authorities) = &mut authorities {
            retain_authorities(authorities, &model);
        }
        Ok(authorities)
    }

    pub(crate) fn delegated_plan_authorities(
        &self,
        session_id: &str,
        run_id: &str,
    ) -> Result<Vec<Value>, LocalAgentStoreError> {
        validate_id("sessionId", session_id)?;
        validate_id("runId", run_id)?;
        delegated_authorities(&*self.permission_model()?, session_id, run_id)
    }

    /// Inspect the committed grant and its revocation at the same model revision.
    pub(crate) fn inspect_call_grant<T>(
        &self,
        session_id: &str,
        run_id: &str,
        call_id: &str,
        authority_id: &str,
        decision: &str,
        inspect: impl FnOnce(&crate::local_agent_authorities::Grant, bool) -> T,
    ) -> Result<Option<T>, LocalAgentStoreError> {
        let model = self.permission_model()?;
        Ok(model
            .authorities
            .grant(session_id, authority_id)
            .filter(|grant| {
                grant.run == run_id
                    && grant.call == call_id
                    && matches!(decision, "allow" | "deny")
                    && grant.payload["decision"] == decision
            })
            .map(|grant| inspect(grant, model.revoked(session_id, authority_id))))
    }

    pub(crate) fn session_browser_authority(
        &self,
        session_id: &str,
    ) -> Result<Option<String>, LocalAgentStoreError> {
        validate_id("sessionId", session_id)?;
        Ok(self.permission_model()?.authorities.browser(session_id))
    }

    /// Attach the owner's current publication at a write/bootstrap boundary.
    /// Transport can reorder responses; each view carries the producer revision.
    pub(crate) fn publication(
        &self,
        value: Value,
        session_id: &str,
        descendants: bool,
    ) -> Result<Value, LocalAgentStoreError> {
        let permissions = self
            .permission_model()?
            .publication(session_id, descendants);
        // Move the journal result into its envelope; do not deep-copy large
        // event arrays through json!'s Serialize implementation for Value.
        Ok(Value::Object(Map::from_iter([
            ("value".into(), value),
            ("permissions".into(), permissions),
        ])))
    }

    pub(crate) fn event_publication(
        &self,
        value: Value,
        events: &[Value],
    ) -> Result<Value, LocalAgentStoreError> {
        if let Some(event) = events.iter().find(|event| {
            matches!(
                event["type"].as_str(),
                Some("session.created" | "run.started" | "session.permissions.updated")
            )
        }) {
            return self.publication(value, required_string(event, "sessionId")?, true);
        }
        Ok(Value::Object(Map::from_iter([
            ("value".into(), value),
            ("permissions".into(), Value::Object(Map::new())),
        ])))
    }

    pub(crate) fn effective_permissions(
        &self,
        session_id: &str,
    ) -> Result<Arc<crate::local_agent_kernel::LocalAgentPermissionPolicy>, LocalAgentStoreError>
    {
        self.permission_model()?.effective(session_id)
    }

    pub(crate) fn run_permissions(
        &self,
        session_id: &str,
        run_id: &str,
    ) -> Result<crate::local_agent_kernel::LocalAgentPermissionPolicy, LocalAgentStoreError> {
        self.permission_model()?.run_permissions(session_id, run_id)
    }

    pub(crate) fn permissions_for_run(
        &self,
        session_id: &str,
        defaults: &Value,
    ) -> Result<Value, LocalAgentStoreError> {
        self.permission_model()?.for_run(session_id, defaults)
    }

    /// Publish Kernel-owned fields at the projection boundary. The Session's
    /// historical run snapshot is not the current inherited permission model.
    pub(crate) fn project_permissions(
        &self,
        session_id: &str,
        projection: &mut Value,
    ) -> Result<(), LocalAgentStoreError> {
        let model = self.permission_model()?;
        if projection["run"].is_object() {
            projection["effectivePermissions"] = match model.effective(session_id) {
                Ok(policy) => policy.settings.clone(),
                Err(mut error) if error.code == "kernel_permission_model_invalid" => {
                    // Deletion can commit after the snapshot. It locks the journal
                    // before the model, so release the model before checking SQLite.
                    drop(model);
                    match self.has_archive(session_id) {
                        Ok(false) => {
                            return Err(LocalAgentStoreError::new(
                                "session_not_found",
                                "Session not found.",
                            ))
                        }
                        Ok(true) => {}
                        Err(check) => error.message.push_str(&format!(
                            " Archive check failed ({}): {}",
                            check.code, check.message
                        )),
                    }
                    return Err(error);
                }
                Err(error) => return Err(error),
            };
        }
        if let Some(grants) = projection["shellAuthorizations"].as_array_mut() {
            grants.retain(|grant| {
                !grant["authorityId"]
                    .as_str()
                    .is_some_and(|id| model.revoked(session_id, id))
            });
        }
        Ok(())
    }

    pub(crate) fn run_permission_settings(
        &self,
        session_id: &str,
        run_id: &str,
    ) -> Result<Value, LocalAgentStoreError> {
        let exists = self
            .permission_model()?
            .authorities
            .has_run(session_id, run_id);
        if !exists {
            return Err(LocalAgentStoreError::new(
                "session_run_fact_missing",
                "Delegating run is missing.",
            ));
        }
        Ok(self.effective_permissions(session_id)?.settings.clone())
    }

    pub(super) fn permission_model(
        &self,
    ) -> Result<std::sync::RwLockReadGuard<'_, KernelPermissionModel>, LocalAgentStoreError> {
        self.permissions.read().map_err(|_| {
            LocalAgentStoreError::new(
                "kernel_permission_model_poisoned",
                "Kernel permission model lock is poisoned.",
            )
        })
    }

    pub(super) fn commit_with_permissions(
        &self,
        transaction: Transaction<'_>,
        events: &[Value],
        code: &'static str,
    ) -> Result<(), LocalAgentStoreError> {
        if !events.iter().any(KernelPermissionModel::observes) {
            transaction.commit().map_err(sql_error(code))?;
            crate::collaboration::journal_committed(&self.path, events);
            return Ok(());
        }
        // Lock order is journal connection -> model. Admission reads only the model.
        // Keep readers out until both the durable facts and their projection agree.
        let mut model = self.permissions.write().map_err(|_| {
            LocalAgentStoreError::new(
                "kernel_permission_model_poisoned",
                "Kernel permission model lock is poisoned.",
            )
        })?;
        let mut next = model.clone();
        for event in events {
            if event["type"] == "plan.confirmed"
                && event["payload"]["source"] == "agent"
                && !delegated_authorities(
                    &next,
                    required_string(event, "sessionId")?,
                    required_string(event, "runId")?,
                )?
                .is_empty()
            {
                return Err(LocalAgentStoreError::new(
                    "plan_delegation_missing",
                    "An inherited Plan must retain its original parent authority.",
                ));
            }
            next.apply(event)?;
        }
        transaction.commit().map_err(sql_error(code))?;
        *model = next;
        crate::collaboration::journal_committed(&self.path, events);
        Ok(())
    }

    pub(crate) fn delete_archive(
        &self,
        session_store_path: &Path,
        tool_record_store_path: &Path,
        session_id: &str,
        resources: &[UnconfirmedResource],
    ) -> Result<usize, LocalAgentStoreError> {
        let _connection = self.lock()?;
        let mut model = self.permissions.write().map_err(|_| {
            LocalAgentStoreError::new(
                "kernel_permission_model_poisoned",
                "Kernel permission model lock is poisoned.",
            )
        })?;
        let mut next = model.clone();
        next.remove(session_id)?;
        let count = delete_session_archive(
            session_store_path,
            tool_record_store_path,
            session_id,
            resources,
        )?;
        self.context_snapshots.forget(session_id);
        *model = next;
        Ok(count)
    }

    pub(crate) fn file_authorizations(
        &self,
        session_id: &str,
        run_id: &str,
        environment: &Value,
    ) -> Result<Vec<Value>, LocalAgentStoreError> {
        Ok(self
            .permission_model()?
            .authorities
            .files(session_id, run_id, environment))
    }

    pub(crate) fn github_connection_decided(
        &self,
        session_id: &str,
        authority_id: &str,
    ) -> Result<bool, LocalAgentStoreError> {
        Ok(self
            .permission_model()?
            .authorities
            .grant(session_id, authority_id)
            .is_some_and(|grant| {
                grant.requested["preview"]["reviewPolicy"]["githubConnection"] == true
            }))
    }

    pub(crate) fn execution_authority(
        &self,
        session_id: &str,
        run_id: &str,
        scope: &str,
        context: &Value,
    ) -> Result<Option<Value>, LocalAgentStoreError> {
        validate_id("sessionId", session_id)?;
        validate_id("runId", run_id)?;
        Ok(self
            .permission_model()?
            .authorities
            .execution(session_id, run_id, scope, context))
    }
}
