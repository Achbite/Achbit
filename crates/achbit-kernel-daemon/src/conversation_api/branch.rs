//! Branching is a user operation. Host snapshots only message-owned resources,
//! and publishes the destination catalog, provenance and ownership together.
use super::attachments::{reference_storage_segment, valid_reference_logical_path};
use super::sessions::create_registered_session;
use super::*;
use crate::local_agent_store::branch::{BranchSource, Delivery};
use crate::session_deletion::private_root::{access, Action};
use rusqlite::{params, Transaction};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Request {
    message_id: String,
}

pub(crate) struct PreparedBranch {
    pub(super) origin: BranchSource,
    copied: Vec<ConversationWorkspaceRecord>,
    staged: Option<StagedAttachments>,
}

struct StagedAttachments {
    runtime: PathBuf,
    bucket: PathBuf,
    identity: String,
    published: std::sync::atomic::AtomicBool,
}

impl Drop for StagedAttachments {
    fn drop(&mut self) {
        if !self.published.load(std::sync::atomic::Ordering::Acquire) {
            if let Err(error) = access(
                &self.runtime,
                &self.bucket,
                Action::Remove(Some(&self.identity)),
            ) {
                eprintln!("[conversation-branch-rollback] {error}");
            }
        }
    }
}

impl PreparedBranch {
    pub(crate) fn record_lineage(&self, tx: &Transaction<'_>, id: &str) -> Result<(), String> {
        self.origin.record_lineage(tx, id)?;
        if let Some(files) = &self.staged {
            if access(&files.runtime, &files.bucket, Action::Identify)
                .map_err(|e| e.to_string())?
                .as_deref()
                != Some(files.identity.as_str())
            {
                return Err("branch_attachment_changed".into());
            }
            tx.execute(
                "INSERT INTO storage_private_roots(session_id,kind,path,file_key)
                        VALUES (?1,'attachments',?2,?3)",
                params![id, files.bucket.to_string_lossy(), files.identity],
            )
            .map_err(|e| e.to_string())?;
        }
        Ok(())
    }

    pub(super) fn publish(
        &self,
        gui: &mut crate::GuiState,
        session: ConversationSessionRecord,
    ) -> Result<(), String> {
        check_session_write(gui, &self.origin.session_id).map_err(|e| e.message)?;
        let source = gui
            .conversation_catalog
            .session(&self.origin.session_id)
            .ok_or("branch_source_unavailable")?;
        if source.project_id != session.project_id {
            return Err("branch_source_project_changed".into());
        }
        gui.conversation_catalog.write_rows_with_branch(
            &gui.paths.catalog_store_path,
            self.copied.clone(),
            None,
            Some(session),
            Some(self),
        )?;
        if let Some(files) = &self.staged {
            files
                .published
                .store(true, std::sync::atomic::Ordering::Release);
        }
        Ok(())
    }
}

pub(crate) async fn create(
    ReadyState(state): ReadyState,
    Path(id): Path<String>,
    Json(request): Json<Request>,
) -> Json<ApiResponse> {
    let destination = match random_id("session") {
        Ok(id) => id,
        Err(error) => return session_service_error(error),
    };
    let preparation = state.clone();
    let result = tokio::task::spawn_blocking(move || {
        prepare(&preparation, &id, &request.message_id, destination)
    })
    .await;
    let (session, branch, recipe, settings) = match result {
        Ok(Ok(prepared)) => prepared,
        Ok(Err(error)) => return session_service_error(error),
        Err(error) => return ApiResponse::error("branch_prepare_failed", error.to_string()),
    };
    create_registered_session(&state, session, None, recipe, Some(settings), Some(&branch)).await
}

type Prepared = (
    ConversationSessionRecord,
    PreparedBranch,
    Option<Value>,
    Value,
);
fn prepare(
    state: &AppState,
    id: &str,
    message: &str,
    destination: String,
) -> Result<Prepared, SessionServiceError> {
    let unavailable = |e: String| SessionServiceError::new("branch_source_unavailable", e);
    let invalid = |e: crate::local_agent_store::LocalAgentStoreError| {
        SessionServiceError::new(e.code, e.message)
    };
    let journal = &state.local_agent.journal;
    if journal.agent_context(id).map_err(invalid)?.is_some() {
        return Err(unavailable("Select a main conversation.".into()));
    }
    let (origin, refs, title, deliveries) =
        journal.branch_references(id, message).map_err(invalid)?;
    let mut prepared = PreparedBranch {
        origin,
        copied: Vec::new(),
        staged: None,
    };
    let now = crate::now_text();
    let (session, store, root, files, recipe, settings) = {
        let gui = state.gui.lock().expect("gui state lock");
        check_session_write(&gui, id)?;
        let catalog = &gui.conversation_catalog;
        let source = catalog
            .session(id)
            .ok_or_else(|| unavailable("Conversation not found.".into()))?;
        let bindings = if let Some(project) = source.project_id.as_deref() {
            catalog
                .project_binding_snapshot(project)
                .map_err(|e| unavailable(e.into()))?
        } else {
            source
                .workspace_bindings
                .iter()
                .filter(|b| {
                    catalog
                        .workspace(&b.workspace_id)
                        .is_some_and(|w| w.owner_session_id.is_none())
                })
                .cloned()
                .collect()
        };
        let label = if gui.user_settings["workbench.language"] == "en-US" {
            "Branch"
        } else {
            "分支"
        };
        let session = ConversationSessionRecord {
            id: destination,
            project_id: source.project_id.clone(),
            workspace_bindings: bindings,
            title: format!("{label} · {title}"),
            title_source: Some(ConversationTitleSource::Manual),
            profile_id: source.profile_id.clone(),
            created_at: now.clone(),
            updated_at: now,
        };
        let mut files = Vec::new();
        for reference in refs {
            let workspace = reference["workspaceId"]
                .as_str()
                .and_then(|w| catalog.workspace(w))
                .ok_or_else(|| unavailable("An attachment is no longer registered.".into()))?;
            // User-owned project files keep their existing external reference.
            if workspace.owner_session_id.is_some() {
                if workspace.owner_session_id.as_deref() != Some(id) || workspace.session_workdir {
                    return Err(unavailable("Attachment owner changed.".into()));
                }
                files.push((workspace.clone(), reference));
            }
        }
        let recipe = (gui.user_settings["agent.minimalMode"] == true)
            .then(|| json!(crate::local_agent_recipe::AgentRecipe::minimal_coding()));
        let settings = crate::local_agent_api::subagent_defaults(&gui.user_settings)
            .map_err(|e| SessionServiceError::new(e.code, e.message))?;
        (
            session,
            gui.paths.catalog_store_path.clone(),
            gui.paths.attachment_store_root.clone(),
            files,
            recipe,
            settings,
        )
    };
    if sidebar_member_sessions(&store)
        .map_err(unavailable)?
        .contains(id)
        || crate::storage_management::archived_ids(&store)
            .map_err(unavailable)?
            .contains(id)
    {
        return Err(unavailable("Select an active main conversation.".into()));
    }
    if !files.is_empty() || !deliveries.is_empty() {
        prepared
            .copy_files(&session.id, &store, &root, files, state, deliveries)
            .map_err(|e| SessionServiceError::new("branch_attachment_copy_failed", e))?;
    }
    Ok((session, prepared, recipe, settings))
}

impl PreparedBranch {
    fn copy_files(
        &mut self,
        destination: &str,
        store: &FsPath,
        root: &FsPath,
        files: Vec<(ConversationWorkspaceRecord, Value)>,
        state: &AppState,
        deliveries: Vec<Delivery>,
    ) -> Result<(), String> {
        let io = |e: std::io::Error| e.to_string();
        let runtime = store.parent().ok_or("Missing runtime root")?.to_owned();
        let source_bucket = session_attachment_root(root, &self.origin.session_id);
        if !files.is_empty() {
            crate::storage_management::prepare_root(
                store,
                &self.origin.session_id,
                "attachments",
                &source_bucket,
                false,
            )?;
        }
        let mut builder = fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        match builder.create(root) {
            Ok(()) => (),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => (),
            Err(e) => return Err(io(e)),
        }
        if !fs::symlink_metadata(root).map_err(io)?.is_dir()
            || root.parent() != Some(runtime.as_path())
        {
            return Err("Invalid branch attachment store.".into());
        }
        let bucket = session_attachment_root(root, destination);
        builder.create(&bucket).map_err(io)?;
        let identity = access(&runtime, &bucket, Action::Identify)
            .map_err(io)?
            .ok_or("Missing branch attachment directory")?;
        self.staged = Some(StagedAttachments {
            runtime,
            bucket: bucket.clone(),
            identity,
            published: false.into(),
        });
        for (source, reference) in files {
            let logical = reference["logicalPath"]
                .as_str()
                .ok_or("Attachment path missing")?;
            if !valid_reference_logical_path(logical)
                || logical == "."
                || logical.contains('/')
                || logical.contains(':')
                || reference["kind"] != "file"
            {
                return Err("Invalid attachment path.".into());
            }
            let folder = FsPath::new(&source.canonical_root);
            let file = folder.join(logical);
            if folder.parent() != Some(fs::canonicalize(&source_bucket).map_err(io)?.as_path())
                || !fs::symlink_metadata(folder).map_err(io)?.is_dir()
                || !fs::symlink_metadata(&file).map_err(io)?.is_file()
                || fs::canonicalize(&file).map_err(io)? != file
            {
                return Err("Attachment identity changed.".into());
            }
            if self.origin.workspaces.contains_key(&source.workspace_id) {
                continue;
            }
            let expected = reference["byteLength"]
                .as_u64()
                .ok_or("Attachment length missing")?;
            let workspace_id =
                self.copy_one(destination, &bucket, &file, expected, source.display_name)?;
            self.origin
                .workspaces
                .insert(source.workspace_id, workspace_id);
        }
        if !deliveries.is_empty() {
            let outputs = state
                .local_agent
                .kernel
                .session_output_directory(&self.origin.session_id);
            crate::storage_management::prepare_root(
                store,
                &self.origin.session_id,
                "outputs",
                &outputs,
                false,
            )?;
            for delivery in deliveries {
                if self.origin.deliveries.contains_key(&delivery.artifact) {
                    continue;
                }
                let record = state
                    .local_agent
                    .kernel
                    .read_record(&delivery.call)
                    .map_err(|e| e.message)?
                    .ok_or("Missing delivery record.")?;
                let (path, media) =
                    delivery_path(&self.origin.session_id, &delivery, &record, &outputs)?;
                let name = path
                    .file_name()
                    .and_then(|v| v.to_str())
                    .ok_or("Invalid delivery filename.")?;
                let bytes = fs::metadata(&path).map_err(io)?.len();
                let workspace =
                    self.copy_one(destination, &bucket, &path, bytes, delivery.label.clone())?;
                self.origin.deliveries.insert(
                    delivery.artifact,
                    json!({
                        "referenceId":random_id("ref").map_err(|e|e.message)?,
                        "workspaceId":workspace,"logicalPath":name,"displayName":delivery.label,
                        "byteLength":bytes,"mediaType":media,"kind":"file"
                    }),
                );
            }
        }
        Ok(())
    }

    fn copy_one(
        &mut self,
        destination: &str,
        bucket: &FsPath,
        file: &FsPath,
        expected: u64,
        display_name: String,
    ) -> Result<String, String> {
        let io = |e: std::io::Error| e.to_string();
        let logical = file
            .file_name()
            .and_then(|s| s.to_str())
            .ok_or("Invalid source filename.")?;
        if !valid_reference_logical_path(logical) || logical.contains(':') {
            return Err("Invalid file path.".into());
        }
        let workspace_id = random_id("workspace").map_err(|e| e.message)?;
        let target = bucket.join(reference_storage_segment(&workspace_id));
        fs::create_dir(&target).map_err(io)?;
        let input = fs::File::open(file).map_err(io)?;
        let metadata = input.metadata().map_err(io)?;
        if expected > MAX_REFERENCE_FILE_BYTES || !metadata.is_file() || metadata.len() != expected
        {
            return Err("Attachment changed or exceeds the 32 MiB limit.".into());
        }
        let mut output = fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(target.join(logical))
            .map_err(io)?;
        if std::io::copy(&mut input.take(expected + 1), &mut output).map_err(io)? != expected {
            return Err("Attachment changed while copying.".into());
        }
        output.sync_all().map_err(io)?;
        self.copied.push(ConversationWorkspaceRecord {
            workspace_id: workspace_id.clone(),
            display_name,
            canonical_root: fs::canonicalize(&target)
                .map_err(io)?
                .to_string_lossy()
                .into_owned(),
            owner_session_id: Some(destination.to_owned()),
            session_workdir: false,
            created_at: crate::now_text(),
        });
        Ok(workspace_id)
    }
}

fn delivery_path(
    session: &str,
    delivery: &Delivery,
    record: &Value,
    outputs: &FsPath,
) -> Result<(PathBuf, String), String> {
    if record["sessionId"] != session
        || record["recordId"] != delivery.record
        || record["callId"] != delivery.call
    {
        return Err("Archived delivery owner changed.".into());
    }
    let source = record["output"]["artifacts"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|a| a["artifactId"] == delivery.artifact && a["contentMode"] == "fixed")
        .ok_or("Archived delivery is unavailable.")?;
    let path = FsPath::new(
        source["contentRef"]
            .as_str()
            .ok_or("Delivery content missing.")?,
    );
    let media = source["contentType"]
        .as_str()
        .ok_or("Missing delivery content type.")?;
    let directory = outputs.join(crate::local_agent_kernel::output_directory_key(
        record["attemptId"]
            .as_str()
            .ok_or("Missing delivery attempt.")?,
    ));
    let io = |e: std::io::Error| e.to_string();
    if path.parent() != Some(directory.as_path())
        || !fs::symlink_metadata(&directory).map_err(io)?.is_dir()
        || !fs::symlink_metadata(path).map_err(io)?.is_file()
    {
        return Err(format!("Invalid archive path for {}.", delivery.id));
    }
    Ok((path.to_owned(), media.to_owned()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn branch_uses_only_its_sources_fixed_delivery_and_keeps_its_own_bytes() {
        let dir = tempfile::tempdir().unwrap();
        let outputs = dir.path().join("outputs");
        let archive = outputs.join(crate::local_agent_kernel::output_directory_key(
            "attempt:one",
        ));
        fs::create_dir_all(&archive).unwrap();
        let file = archive.join("report.txt");
        fs::write(&file, "first").unwrap();
        let delivery = Delivery {
            id: "delivery:a".into(),
            artifact: "artifact:a".into(),
            call: "call:one".into(),
            record: "record:one".into(),
            label: "Report".into(),
            after: 9,
        };
        let mut record = json!({"sessionId":"source","recordId":"record:one","callId":"call:one","attemptId":"attempt:one",
            "output":{"artifacts":[{"artifactId":"artifact:a","contentType":"text/plain","contentMode":"fixed","contentRef":file}]}});
        let (path, media) = delivery_path("source", &delivery, &record, &outputs).unwrap();
        assert_eq!(media, "text/plain");
        let mut prepared = PreparedBranch {
            origin: BranchSource {
                session_id: "source".into(),
                message_id: "m".into(),
                sequence: 9,
                workspaces: Default::default(),
                deliveries: Default::default(),
            },
            copied: vec![],
            staged: None,
        };
        let destination = dir.path().join("branch");
        fs::create_dir(&destination).unwrap();
        let workspace = prepared
            .copy_one("next", &destination, &path, 5, "Report".into())
            .unwrap();
        let copy = &prepared.copied[0];
        assert_eq!(copy.workspace_id, workspace);
        assert_eq!(copy.owner_session_id.as_deref(), Some("next"));
        fs::write(&file, "modified").unwrap();
        assert_eq!(
            fs::read_to_string(FsPath::new(&copy.canonical_root).join("report.txt")).unwrap(),
            "first"
        );
        assert!(delivery_path("other", &delivery, &record, &outputs).is_err());
        assert!(prepared
            .copy_one("next", &destination, &path, 5, "Report".into())
            .is_err());
        record["output"]["artifacts"][0]["contentRef"] = json!(dir.path().join("outside.txt"));
        assert!(delivery_path("source", &delivery, &record, &outputs).is_err());
    }
}
