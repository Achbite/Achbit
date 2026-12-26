use super::*;

pub(crate) struct SelectedFile {
    pub sequence: i64,
    pub reference_id: String,
    pub workspace_id: String,
    pub logical_path: String,
    pub directory: bool,
}

impl LocalAgentJournal {
    /// Look up only the selected messages. A caller cannot supply its own filesystem path.
    pub(crate) fn selected_files(
        &self,
        session: &str,
        sequences: &[i64],
    ) -> Result<Vec<SelectedFile>, LocalAgentStoreError> {
        let connection = self.lock()?;
        let mut statement = connection.prepare(
            "SELECT e.sequence, r.value->>'$.referenceId', r.value->>'$.workspaceId', r.value->>'$.logicalPath', r.value->>'$.kind'='directory'
             FROM session_events e, json_each(e.payload_json,'$.filesystemReferences') r
             WHERE e.session_id=?1 AND e.sequence IN (SELECT value FROM json_each(?2))
             AND e.event_type='message.committed' AND (e.payload_json->>'$.role'='user'
               OR (e.payload_json->>'$.role'='system' AND EXISTS (SELECT 1 FROM session_events run
                 WHERE run.session_id=e.session_id AND run.event_type='run.started'
                 AND run.payload_json->>'$.inputMessageId'=e.payload_json->>'$.messageId'
                 AND run.payload_json->>'$.runtimeSnapshot.projectAssignment'=1)))
             AND r.value->>'$.kind' IN ('file','directory') AND r.value->>'$.source' IS NULL
             AND NOT EXISTS (SELECT 1 FROM session_events revision WHERE revision.session_id=e.session_id
                 AND revision.event_type='conversation.revised' AND e.sequence BETWEEN revision.payload_json->>'$.fromSequence' AND revision.payload_json->>'$.throughSequence')"
        ).map_err(sql_error("selected_files_read_failed"))?;
        let rows = statement
            .query_map(params![session, json!(sequences).to_string()], |row| {
                Ok(SelectedFile {
                    sequence: row.get(0)?,
                    reference_id: row.get(1)?,
                    workspace_id: row.get(2)?,
                    logical_path: row.get(3)?,
                    directory: row.get(4)?,
                })
            })
            .map_err(sql_error("selected_files_read_failed"))?;
        rows.collect::<Result<_, _>>()
            .map_err(sql_error("selected_files_read_failed"))
    }

    pub(crate) fn run_workspace_binding_ids(
        &self,
        session_id: &str,
        run_id: &str,
    ) -> Result<Vec<String>, LocalAgentStoreError> {
        self.run_workspace_binding_ids_at(session_id, run_id, i64::MAX)
    }

    fn run_workspace_start(
        &self,
        session_id: &str,
        run_id: &str,
    ) -> Result<(i64, Vec<String>), LocalAgentStoreError> {
        validate_id("sessionId", session_id)?;
        validate_id("runId", run_id)?;
        let connection = self.lock()?;
        let (sequence, encoded): (i64, String) = connection
            .prepare(
                "SELECT sequence, payload_json FROM session_events
                 WHERE session_id=?1 AND run_id=?2 AND event_type='run.started'",
            )
            .map_err(sql_error("session_run_workspace_snapshot_read_failed"))?
            .query_row(params![session_id, run_id], |row| {
                Ok((row.get(0)?, row.get(1)?))
            })
            .optional()
            .map_err(sql_error("session_run_workspace_snapshot_read_failed"))?
            .ok_or_else(|| {
                LocalAgentStoreError::new(
                    "session_run_workspace_snapshot_missing",
                    "Missing initial workspace bindings in run.started.",
                )
            })?;
        drop(connection);
        let payload = permission_replay::selected_fields(
            &encoded,
            &["workspaceBindings"],
            "session_run_workspace_snapshot_corrupt",
        )?;
        let bindings =
            validate_workspace_bindings(payload.get("workspaceBindings").ok_or_else(|| {
                LocalAgentStoreError::new(
                    "session_run_workspace_snapshot_corrupt",
                    "No workspaceBindings in run.started.",
                )
            })?)?;
        Ok((
            sequence,
            bindings
                .into_iter()
                .filter_map(|binding| binding["workspaceId"].as_str().map(str::to_string))
                .collect(),
        ))
    }

    /// Session directory facts update the active Run, never its historical requests.
    pub(super) fn run_workspace_binding_ids_at(
        &self,
        session_id: &str,
        run_id: &str,
        through_sequence: i64,
    ) -> Result<Vec<String>, LocalAgentStoreError> {
        Ok(self
            .run_workspace_scopes(session_id, run_id, through_sequence)?
            .0)
    }

    pub(crate) fn run_workspace_scopes(
        &self,
        session_id: &str,
        run_id: &str,
        through_sequence: i64,
    ) -> Result<(Vec<String>, Vec<String>), LocalAgentStoreError> {
        let start = self.run_workspace_start(session_id, run_id)?;
        self.workspace_scopes_from_start(session_id, run_id, start, through_sequence)
    }

    fn workspace_scopes_from_start(
        &self,
        session_id: &str,
        run_id: &str,
        (started, mut bindings): (i64, Vec<String>),
        through_sequence: i64,
    ) -> Result<(Vec<String>, Vec<String>), LocalAgentStoreError> {
        let connection = self.lock()?;
        let base: String = connection.prepare(
            "SELECT payload_json FROM session_events WHERE session_id=?1 AND sequence<=?2
             AND event_type IN ('session.created','session.workspaces.updated') ORDER BY sequence DESC LIMIT 1",
        ).map_err(sql_error("session_run_workspace_snapshot_read_failed"))?.query_row(
            params![session_id, started], |row| row.get(0),
        ).map_err(sql_error("session_run_workspace_snapshot_read_failed"))?;
        let base = decode_json(&base, "session_run_workspace_snapshot_corrupt")?;
        let mut base_ids = validate_workspace_bindings(
            base.get("baseBindings")
                .unwrap_or(&base["workspaceBindings"]),
        )?
        .into_iter()
        .map(|binding| {
            binding["workspaceId"]
                .as_str()
                .expect("validated binding")
                .to_string()
        })
        .collect::<Vec<_>>();
        let mut statement = connection.prepare(
            "SELECT event_type, payload_json FROM session_events
             WHERE session_id=?1 AND sequence>?2 AND sequence<=?3
               AND event_type IN ('session.directory-index.attached','session.directory-index.detached','session.workspaces.updated')
               AND sequence<COALESCE((SELECT MIN(sequence) FROM (
                 SELECT sequence FROM session_events WHERE session_id=?1 AND run_id=?4 AND event_type='run.finishing'
                 UNION ALL
                 SELECT sequence FROM session_events WHERE session_id=?1 AND run_id=?4 AND event_type='run.settled'
               )),9223372036854775807)
             ORDER BY sequence",
        ).map_err(sql_error("session_run_workspace_snapshot_read_failed"))?;
        let events = statement
            .query_map(
                params![session_id, started, through_sequence, run_id],
                |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
            )
            .map_err(sql_error("session_run_workspace_snapshot_read_failed"))?;
        for event in events {
            let (kind, encoded) =
                event.map_err(sql_error("session_run_workspace_snapshot_read_failed"))?;
            let payload = decode_json(&encoded, "session_run_workspace_snapshot_corrupt")?;
            if kind == "session.workspaces.updated" {
                base_ids = validate_workspace_bindings(&payload["baseBindings"])?
                    .into_iter()
                    .map(|binding| {
                        binding["workspaceId"]
                            .as_str()
                            .expect("validated binding")
                            .to_string()
                    })
                    .collect();
                bindings = validate_workspace_bindings(&payload["workspaceBindings"])?
                    .into_iter()
                    .map(|binding| {
                        binding["workspaceId"]
                            .as_str()
                            .expect("validated binding")
                            .to_string()
                    })
                    .collect();
            } else if kind == "session.directory-index.attached" {
                let id = required_string(&payload["workspaceBinding"], "workspaceId")?.to_string();
                if !bindings.contains(&id) {
                    bindings.push(id);
                }
            } else {
                let id = required_string(&payload, "workspaceId")?;
                if !base_ids.iter().any(|base| base == id) {
                    bindings.retain(|binding| binding != id);
                }
            }
        }
        Ok((bindings, base_ids))
    }

    /// File effects use only references selected for a user or delegated input. A private
    /// snapshot must also match the immutable reference recorded by its owner.
    pub(crate) fn attached_read_paths(
        &self,
        session: &str,
        workspace: &str,
        private_owner: Option<&str>,
    ) -> Result<Vec<String>, LocalAgentStoreError> {
        let connection = self.lock()?;
        let mut statement = connection.prepare(
            "SELECT DISTINCT r.value->>'$.logicalPath' FROM session_events e, json_each(e.payload_json,'$.filesystemReferences') r
             WHERE e.session_id=?1 AND e.event_type='message.committed' AND r.value->>'$.workspaceId'=?2
             AND ((e.payload_json->>'$.role'='user' AND (?3 IS NULL OR e.payload_json->>'$.assignmentTaskId' IS NOT NULL))
               OR (?3 IS NULL AND e.payload_json->>'$.role'='assistant' AND json_type(e.payload_json,'$.branchOrigin')='object')
               OR (e.payload_json->>'$.role'='system' AND EXISTS (SELECT 1 FROM session_events run
                 WHERE run.session_id=e.session_id AND run.event_type='run.started'
                 AND run.payload_json->>'$.inputMessageId'=e.payload_json->>'$.messageId'
                 AND run.payload_json->>'$.runtimeSnapshot.projectAssignment'=1)))
             AND NOT EXISTS (SELECT 1 FROM session_events revision WHERE revision.session_id=e.session_id
                 AND revision.event_type='conversation.revised' AND e.sequence BETWEEN revision.payload_json->>'$.fromSequence' AND revision.payload_json->>'$.throughSequence')
             AND (?3 IS NULL OR (r.value->>'$.kind'='file' AND EXISTS (SELECT 1 FROM session_events owner,
                 json_each(owner.payload_json,'$.filesystemReferences') original WHERE owner.session_id=?3
                 AND owner.event_type='message.committed' AND owner.payload_json->>'$.role'='user'
                 AND original.value->>'$.referenceId'=r.value->>'$.referenceId' AND original.value->>'$.workspaceId'=?2
                 AND original.value->>'$.logicalPath'=r.value->>'$.logicalPath' AND original.value->>'$.kind'='file')))"
        ).map_err(sql_error("delegated_reference_read_failed"))?;
        let rows = statement
            .query_map(params![session, workspace, private_owner], |row| row.get(0))
            .map_err(sql_error("delegated_reference_read_failed"))?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(sql_error("delegated_reference_read_failed"))
    }

    /// Validate the exact address view at the original Provider request boundary.
    pub(crate) fn provider_workspace_binding_ids(
        &self,
        session_id: &str,
        run_id: &str,
        provider_request_id: &str,
    ) -> Result<Vec<String>, LocalAgentStoreError> {
        let (started, mut expected) = self.run_workspace_start(session_id, run_id)?;
        let connection = self.lock()?;
        let (sequence, encoded): (i64, String) = connection
            .prepare(
                "SELECT sequence, payload_json FROM session_events
             WHERE session_id=?1 AND run_id=?2 AND event_type='context.composed'
             AND json_extract(payload_json, '$.providerRequestId')=?3 ORDER BY sequence LIMIT 1",
            )
            .map_err(sql_error("session_request_workspace_read_failed"))?
            .query_row(params![session_id, run_id, provider_request_id], |row| {
                Ok((row.get(0)?, row.get(1)?))
            })
            .optional()
            .map_err(sql_error("session_request_workspace_read_failed"))?
            .ok_or_else(|| {
                LocalAgentStoreError::new(
                    "session_request_workspace_missing",
                    "Missing committed resource view for provider request.",
                )
            })?;
        drop(connection);
        let (mut available, _) = self.workspace_scopes_from_start(
            session_id,
            run_id,
            (started, expected.clone()),
            sequence,
        )?;
        let connection = self.lock()?;
        let mut statement = connection
            .prepare(
                "SELECT input.event_type, input.payload_json FROM session_events input
             WHERE input.session_id=?1 AND input.sequence<?2 AND (
               (input.event_type IN ('session.directory-index.attached','session.workspaces.updated') AND input.sequence>?3)
               OR (input.event_type='message.committed' AND (input.payload_json->>'$.role'='user'
                 OR (input.payload_json->>'$.role'='assistant' AND json_type(input.payload_json,'$.branchOrigin')='object')
                 OR (input.payload_json->>'$.role'='system' AND EXISTS (SELECT 1 FROM session_events assignment
                   WHERE assignment.session_id=input.session_id AND assignment.event_type='run.started' AND assignment.sequence<?2
                   AND assignment.payload_json->>'$.inputMessageId'=input.payload_json->>'$.messageId'
                   AND assignment.payload_json->>'$.runtimeSnapshot.projectAssignment'=1)))
                 AND NOT EXISTS (SELECT 1 FROM session_events revision
                   WHERE revision.session_id=input.session_id AND revision.event_type='conversation.revised'
                   AND revision.sequence<?2
                   AND input.sequence BETWEEN json_extract(revision.payload_json, '$.fromSequence')
                     AND json_extract(revision.payload_json, '$.throughSequence'))))
             ORDER BY input.sequence",
            )
            .map_err(sql_error("session_input_resources_read_failed"))?;
        let inputs = statement
            .query_map(params![session_id, sequence, started], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })
            .map_err(sql_error("session_input_resources_read_failed"))?;
        for input in inputs {
            let (kind, encoded) =
                input.map_err(sql_error("session_input_resources_read_failed"))?;
            let input = decode_json(&encoded, "session_input_resources_invalid")?;
            if kind == "session.workspaces.updated" {
                for binding in validate_workspace_bindings(&input["workspaceBindings"])? {
                    let id = required_string(&binding, "workspaceId")?.to_string();
                    if !expected.contains(&id) {
                        expected.push(id);
                    }
                }
            } else if kind == "session.directory-index.attached" {
                let id = required_string(&input["workspaceBinding"], "workspaceId")?.to_string();
                if !expected.contains(&id) {
                    expected.push(id);
                }
            } else if let Some(references) = input["filesystemReferences"].as_array() {
                for reference in references {
                    let id = required_string(reference, "workspaceId")?.to_string();
                    if !available.contains(&id) {
                        available.push(id.clone());
                    }
                    if !expected.contains(&id) {
                        expected.push(id);
                    }
                }
            }
        }
        drop(statement);
        drop(connection);
        expected.retain(|id| available.contains(id));
        let receipt = permission_replay::selected_fields(
            &encoded,
            &["workspaceBindings"],
            "session_request_workspace_invalid",
        )?;
        let bindings = receipt["workspaceBindings"].as_array().ok_or_else(|| {
            LocalAgentStoreError::new(
                "session_request_workspace_invalid",
                "Invalid request resource view.",
            )
        })?;
        let actual = bindings
            .iter()
            .map(|binding| required_string(binding, "itemId").map(str::to_owned))
            .collect::<Result<Vec<_>, _>>()?;
        if actual != expected {
            return Err(LocalAgentStoreError::new(
                "session_request_workspace_mismatch",
                "Request resource view differs from project directories and accepted resource references.",
            ));
        }
        Ok(actual)
    }

    /// Saved message references survive replay. A directory index survives only
    /// until its matching detach. Read just the addresses, never message bodies.
    pub(crate) fn visit_directory_references(
        &self,
        family: &std::collections::HashSet<String>,
        mut visit: impl FnMut(&str, &str, &str),
    ) -> Result<(), LocalAgentStoreError> {
        let connection = self.lock()?;
        // Include the index's invalid-JSON bucket so damaged references still fail validation.
        let inputs = "'message.committed','input.queued'";
        let bases = "'session.created','session.workspaces.updated'";
        let changes = "'session.directory-index.attached','session.directory-index.detached'";
        let mut statement = connection.prepare(&format!(
            "WITH family(id) AS (SELECT value FROM json_each(?1)), indexed AS (
               SELECT session_id,event_type,
                 COALESCE(json_extract(payload_json,'$.workspaceBinding.workspaceId'),
                          json_extract(payload_json,'$.workspaceId')) AS workspace_id,
                 row_number() OVER (PARTITION BY session_id, COALESCE(
                     json_extract(payload_json,'$.workspaceBinding.workspaceId'),
                     json_extract(payload_json,'$.workspaceId')) ORDER BY sequence DESC) AS latest
               FROM session_events
               WHERE session_id NOT IN (SELECT id FROM family)
                 AND ({INDEXED_EVENT_TYPE}) IN ({changes},'') AND event_type IN ({changes})
             ), bases AS (
               SELECT session_id, max(sequence) AS sequence FROM session_events
               WHERE session_id NOT IN (SELECT id FROM family)
                 AND ({INDEXED_EVENT_TYPE}) IN ({bases},'') AND event_type IN ({bases})
               GROUP BY session_id
             )
             SELECT b.session_id, json_extract(w.value,'$.workspaceId'), '.'
             FROM bases b JOIN session_events e USING(session_id, sequence),
               json_each(COALESCE(json_extract(e.payload_json,'$.baseBindings'),
                                  json_extract(e.payload_json,'$.workspaceBindings'))) w
             UNION
             SELECT session_id,workspace_id,'.' FROM indexed
               WHERE latest=1 AND event_type='session.directory-index.attached'
             UNION
             SELECT e.session_id,json_extract(r.value,'$.workspaceId'), json_extract(r.value,'$.logicalPath')
               FROM session_events e, json_each(e.payload_json,'$.filesystemReferences') r
               WHERE e.session_id NOT IN (SELECT id FROM family)
                 AND ({INDEXED_EVENT_TYPE}) IN ({inputs},'') AND e.event_type IN ({inputs})"
        )).map_err(sql_error("session_directory_reference_read_failed"))?;
        let mut rows = statement
            .query([json!(family).to_string()])
            .map_err(sql_error("session_directory_reference_read_failed"))?;
        while let Some(row) = rows
            .next()
            .map_err(sql_error("session_directory_reference_read_failed"))?
        {
            let read = |col| {
                row.get::<_, String>(col)
                    .map_err(sql_error("session_directory_reference_read_failed"))
            };
            visit(&read(0)?, &read(1)?, &read(2)?);
        }
        Ok(())
    }

    pub(crate) fn latest_workspace_addresses(
        &self,
        session_id: &str,
        run_id: &str,
    ) -> Result<Vec<String>, LocalAgentStoreError> {
        let request: Option<String> = self
            .lock()?
            .query_row(
                "SELECT json_extract(payload_json,'$.providerRequestId') FROM session_events
             WHERE session_id=?1 AND run_id=?2 AND event_type='context.composed'
             AND json_extract(payload_json,'$.purpose')='agent' ORDER BY sequence DESC LIMIT 1",
                params![session_id, run_id],
                |row| row.get(0),
            )
            .optional()
            .map_err(sql_error("session_request_workspace_read_failed"))?;
        match request {
            Some(request) => self.provider_workspace_binding_ids(session_id, run_id, &request),
            None => Ok(Vec::new()),
        }
    }

    /// Current formal scope and each committed request scope remain valid independently.
    pub(crate) fn has_workspace_binding_view(
        &self,
        session_id: &str,
        run_id: &str,
        bindings: &[String],
    ) -> Result<bool, LocalAgentStoreError> {
        if self.run_workspace_binding_ids(session_id, run_id)? == bindings {
            return Ok(true);
        }
        let request_ids = {
            let connection = self.lock()?;
            let mut statement = connection.prepare(
                "SELECT json_extract(payload_json, '$.providerRequestId') FROM session_events
                 WHERE session_id=?1 AND run_id=?2 AND event_type='context.composed' ORDER BY sequence DESC",
            ).map_err(sql_error("session_request_workspace_read_failed"))?;
            let rows = statement
                .query_map(params![session_id, run_id], |row| row.get::<_, String>(0))
                .map_err(sql_error("session_request_workspace_read_failed"))?;
            rows.collect::<Result<Vec<_>, _>>()
                .map_err(sql_error("session_request_workspace_read_failed"))?
        };
        for request_id in request_ids {
            if self.provider_workspace_binding_ids(session_id, run_id, &request_id)? == bindings {
                return Ok(true);
            }
        }
        Ok(false)
    }
}
