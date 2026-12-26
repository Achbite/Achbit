pub(crate) mod directory_references;
mod schema;
#[cfg(test)]
mod schema_tests;
use crate::prelude::*;
use rusqlite::{params, Connection};

const CATALOG_SCHEMA: &str = include_str!("../../../contracts/agent-runtime/catalog.sql");
const CATALOG_VERSION: u32 = 2;
const TITLE_LIMIT: usize = 120;
const CONVERSATION_TITLES_SCHEMA: &str =
    include_str!("../../../contracts/agent-runtime/conversation-titles.sql");
const SESSION_WORKDIR_SCHEMA: &str =
    include_str!("../../../contracts/agent-runtime/session-workdirs.sql");

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct WorkspaceBindingDisplayRecord {
    pub(crate) workspace_id: String,
    pub(crate) display_name: String,
}

#[derive(Debug, Clone)]
pub(crate) struct ConversationWorkspaceRecord {
    pub(crate) workspace_id: String,
    pub(crate) display_name: String,
    pub(crate) canonical_root: String,
    /// Present for Host-owned input snapshots and session working directories.
    pub(crate) owner_session_id: Option<String>,
    pub(crate) session_workdir: bool,
    pub(crate) created_at: String,
}

#[derive(Debug, Clone)]
pub(crate) struct ConversationProjectRecord {
    pub(crate) id: String,
    pub(crate) title: String,
    pub(crate) workspace_ids: Vec<String>,
    pub(crate) created_at: String,
    pub(crate) updated_at: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ConversationTitleSource {
    Initial,
    Generated,
    Manual,
}

impl ConversationTitleSource {
    fn as_str(self) -> &'static str {
        match self {
            Self::Initial => "initial",
            Self::Generated => "generated",
            Self::Manual => "manual",
        }
    }

    fn decode(value: &str) -> Result<Self, String> {
        match value {
            "initial" => Ok(Self::Initial),
            "generated" => Ok(Self::Generated),
            "manual" => Ok(Self::Manual),
            _ => Err(format!("Invalid conversation title source: {value}")),
        }
    }
}

#[derive(Debug, Clone)]
pub(crate) struct ConversationSessionRecord {
    pub(crate) id: String,
    pub(crate) title: String,
    pub(crate) title_source: Option<ConversationTitleSource>,
    pub(crate) workspace_bindings: Vec<WorkspaceBindingDisplayRecord>,
    pub(crate) project_id: Option<String>,
    pub(crate) profile_id: Option<String>,
    pub(crate) created_at: String,
    pub(crate) updated_at: String,
}

#[derive(Debug, Clone)]
pub(crate) struct ConversationCatalog {
    pub(crate) changes: tokio::sync::watch::Sender<()>,
    pub(crate) workspaces: Vec<ConversationWorkspaceRecord>,
    pub(crate) projects: Vec<ConversationProjectRecord>,
    pub(crate) sessions: Vec<ConversationSessionRecord>,
}

impl Default for ConversationCatalog {
    fn default() -> Self {
        Self {
            workspaces: Vec::new(),
            projects: Vec::new(),
            sessions: Vec::new(),
            changes: tokio::sync::watch::channel(()).0,
        }
    }
}

impl ConversationCatalog {
    pub(crate) fn load(path: &FsPath) -> Result<Self, String> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)
                .map_err(|error| format!("Failed to create catalog store directory: {error}"))?;
        }
        let mut connection = Connection::open(path)
            .map_err(|error| format!("Failed to open catalog store: {error}"))?;
        connection
            .busy_timeout(Duration::from_secs(5))
            .map_err(|error| format!("Failed to configure catalog store timeout: {error}"))?;
        connection
            .execute_batch("PRAGMA foreign_keys = ON; PRAGMA synchronous = FULL;")
            .map_err(|error| format!("Failed to configure catalog store: {error}"))?;
        schema::initialize(&mut connection, path)?;
        connection
            .execute_batch(crate::collaboration::direct_chat::SCHEMA)
            .map_err(|e| e.to_string())?;
        connection
            .execute_batch(include_str!(
                "../../../contracts/agent-runtime/history-catalog.sql"
            ))
            .map_err(|error| format!("Failed to initialize history search permissions: {error}"))?;
        connection
            .execute_batch(include_str!(
                "../../../contracts/agent-runtime/session-branches.sql"
            ))
            .map_err(|error| format!("Initialize conversation branches: {error}"))?;
        connection
            .execute_batch(SESSION_WORKDIR_SCHEMA)
            .map_err(|error| format!("Failed to create the session workdir table: {error}"))?;
        connection
            .execute_batch(CONVERSATION_TITLES_SCHEMA)
            .map_err(|error| format!("Failed to create the session title table: {error}"))?;
        connection
            .execute_batch(crate::session_deletion::SCHEMA)
            .map_err(|error| format!("Failed to initialize session deletion manifest: {error}"))?;
        connection
            .execute_batch(crate::collaboration::scope_domain::SCHEMA)
            .map_err(|e| e.to_string())?;
        connection
            .execute_batch(crate::collaboration::vendor_routes::SCHEMA)
            .map_err(|e| e.to_string())?;
        connection
            .execute_batch(crate::task_notes::SCHEMA)
            .map_err(|e| e.to_string())?;
        connection
            .execute_batch(crate::storage_management::SCHEMA)
            .map_err(|e| e.to_string())?;
        crate::collaboration::scope_domain::bootstrap(&connection)?;
        let catalog = Self::read_all(&connection)?;
        #[cfg(target_os = "macos")]
        crate::storage_management::upgrade_private_roots(&connection, path)?;
        Ok(catalog)
    }

    pub(crate) fn write_rows(
        &mut self,
        path: &FsPath,
        workspaces: Vec<ConversationWorkspaceRecord>,
        project: Option<ConversationProjectRecord>,
        session: Option<ConversationSessionRecord>,
    ) -> Result<(), String> {
        self.write_rows_with_branch(path, workspaces, project, session, None)
    }

    pub(crate) fn write_rows_with_branch(
        &mut self,
        path: &FsPath,
        workspaces: Vec<ConversationWorkspaceRecord>,
        project: Option<ConversationProjectRecord>,
        session: Option<ConversationSessionRecord>,
        branch: Option<&crate::conversation_api::branch::PreparedBranch>,
    ) -> Result<(), String> {
        if let Some(session) = &session {
            if session.workspace_bindings.iter().any(|binding| {
                self.workspace(&binding.workspace_id).is_none()
                    && !workspaces
                        .iter()
                        .any(|workspace| workspace.workspace_id == binding.workspace_id)
            }) {
                return Err("Session workspace binding does not exist".into());
            }
        }
        let mut connection = catalog_connection(path)?;
        let transaction = connection
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .map_err(|error| error.to_string())?;
        self.check_binding_paths(
            &transaction,
            &workspaces,
            project.as_ref(),
            session.as_ref(),
        )?;
        for workspace in &workspaces {
            transaction.execute(
                "INSERT INTO workspaces(workspace_id, display_name, canonical_root, owner_session_id, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
                params![workspace.workspace_id, workspace.display_name, workspace.canonical_root,
                    workspace.owner_session_id, workspace.created_at],
            ).map_err(|error| format!("Write workspace catalog: {error}"))?;
            if workspace.session_workdir {
                if workspace.owner_session_id.is_none() {
                    return Err("Session working directory requires an owner Session".into());
                }
                transaction
                    .execute(
                        "INSERT INTO session_workdirs(workspace_id) VALUES (?1)",
                        [&workspace.workspace_id],
                    )
                    .map_err(|error| format!("Write session working directory: {error}"))?;
            }
        }
        if let Some(project) = &project {
            transaction.execute(
                "INSERT INTO projects(project_id, title, created_at, updated_at) VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT(project_id) DO UPDATE SET title=excluded.title, updated_at=excluded.updated_at",
                params![project.id, project.title, project.created_at, project.updated_at],
            ).map_err(|error| format!("Write project catalog: {error}"))?;
            if self
                .project(&project.id)
                .is_none_or(|previous| previous.workspace_ids != project.workspace_ids)
            {
                transaction
                    .execute(
                        "DELETE FROM project_workspace_bindings WHERE project_id=?1",
                        [&project.id],
                    )
                    .map_err(|error| error.to_string())?;
                for (position, workspace_id) in project.workspace_ids.iter().enumerate() {
                    transaction.execute(
                        "INSERT INTO project_workspace_bindings(project_id, position, workspace_id) VALUES (?1, ?2, ?3)",
                        params![project.id, position as i64, workspace_id],
                    ).map_err(|error| format!("Write project binding: {error}"))?;
                }
            }
        }
        let mut session = session;
        if let Some(session) = &mut session {
            if self
                .session(&session.id)
                .is_some_and(|old| old.project_id != session.project_id)
            {
                crate::collaboration::scope_domain::freeze_before_move(&transaction, &session.id)?;
                crate::collaboration::scope_domain::retain_explicit(&transaction, &session.id)?;
                session.workspace_bindings = crate::collaboration::scope_domain::base_bindings(
                    &transaction,
                    &session.id,
                    session.project_id.as_deref(),
                )?;
            }
            let bindings = serde_json::to_string(&session.workspace_bindings)
                .map_err(|error| error.to_string())?;
            let written = transaction.execute(
                "INSERT INTO session_catalog(session_id, title, project_id, workspace_bindings_json, profile_id, created_at, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
                 ON CONFLICT(session_id) DO UPDATE SET title=excluded.title, project_id=excluded.project_id,
                 workspace_bindings_json=excluded.workspace_bindings_json, profile_id=excluded.profile_id, updated_at=excluded.updated_at
                 WHERE NOT EXISTS (SELECT 1 FROM direct_chat_sessions d WHERE d.session_id=excluded.session_id)",
                params![session.id, session.title, session.project_id, bindings, session.profile_id, session.created_at, session.updated_at],
            ).map_err(|error| format!("Write session catalog: {error}"))?;
            if written == 0 {
                return Err("Conversation already exists.".into());
            }
            if let Some(origin) = branch {
                origin.record_lineage(&transaction, &session.id)?;
            }
            if let Some(source) = session.title_source {
                transaction
                    .execute(
                        "INSERT INTO conversation_titles(session_id, source) VALUES (?1, ?2)
                     ON CONFLICT(session_id) DO UPDATE SET source=excluded.source",
                        params![session.id, source.as_str()],
                    )
                    .map_err(|error| format!("Write conversation title source: {error}"))?;
            }
        }
        transaction
            .commit()
            .map_err(|error| format!("Commit catalog: {error}"))?;
        let changed = !workspaces.is_empty() || project.is_some() || session.is_some();
        self.workspaces.extend(workspaces);
        if let Some(project) = project {
            self.insert_project(project);
        }
        if let Some(session) = session {
            if self
                .session(&session.id)
                .is_some_and(|old| old.project_id != session.project_id)
            {
                crate::collaboration::journal_wake::catalog_mandate_changed(
                    path,
                    Some(&session.id),
                );
            }
            self.insert_session(session);
        }
        // Publish only after both the durable write and in-memory catalog succeed.
        if changed {
            self.changes.send_replace(());
        }
        Ok(())
    }

    pub(crate) fn set_generated_title(
        &mut self,
        path: &FsPath,
        session_id: &str,
        title: String,
    ) -> Result<bool, String> {
        let Some(mut session) = self.session(session_id).cloned() else {
            return Ok(false);
        };
        if session.title_source != Some(ConversationTitleSource::Initial) {
            return Ok(false);
        }
        session.title = clean_title(&title)?;
        session.title_source = Some(ConversationTitleSource::Generated);
        // A metadata result must not reorder the user's conversations.
        self.write_rows(path, vec![], None, Some(session))?;
        Ok(true)
    }

    pub(crate) fn remove_project(
        &mut self,
        path: &FsPath,
        id: &str,
        now: &str,
        allow_history_sharing: bool,
    ) -> Result<(), String> {
        let mut connection = catalog_connection(path)?;
        // Scope preservation reads precede writes. Reserve the catalog before
        // those reads so concurrent title/statistics writes can wait safely.
        let transaction = connection
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .map_err(|error| error.to_string())?;
        let mut detached = Vec::new();
        for session in self
            .sessions
            .iter()
            .filter(|s| s.project_id.as_deref() == Some(id))
        {
            crate::collaboration::scope_domain::freeze_before_move(&transaction, &session.id)?;
            crate::collaboration::scope_domain::retain_explicit(&transaction, &session.id)?;
            let bindings =
                crate::collaboration::scope_domain::base_bindings(&transaction, &session.id, None)?;
            let encoded = serde_json::to_string(&bindings).map_err(|e| e.to_string())?;
            transaction
                .execute(
                    "UPDATE session_catalog SET workspace_bindings_json=? WHERE session_id=?",
                    params![encoded, session.id],
                )
                .map_err(|e| e.to_string())?;
            detached.push((session.id.clone(), bindings));
        }
        if !allow_history_sharing {
            transaction
                .execute(
                    "INSERT OR IGNORE INTO history_disabled_sessions(session_id)
                 SELECT session_id FROM session_catalog WHERE project_id=?1",
                    [id],
                )
                .map_err(|error| error.to_string())?;
        }
        crate::collaboration::scope_domain::remove_directory_project(&transaction, id)?;
        transaction
            .execute(
                "UPDATE session_catalog SET project_id=NULL, updated_at=?2 WHERE project_id=?1",
                params![id, now],
            )
            .map_err(|error| error.to_string())?;
        transaction.commit().map_err(|error| error.to_string())?;
        for (sid, bindings) in detached {
            if let Some(s) = self.sessions.iter_mut().find(|s| s.id == sid) {
                s.workspace_bindings = bindings;
            }
        }
        if self.delete_project(id, now) {
            self.changes.send_replace(());
            crate::collaboration::journal_wake::catalog_mandate_changed(path, None);
        }
        Ok(())
    }

    #[cfg(test)]
    pub(crate) fn remove_session(&mut self, path: &FsPath, id: &str) -> Result<(), String> {
        self.finish_session_deletion(path, &[id.to_owned()], None)
    }

    pub(crate) fn finish_session_deletion(
        &mut self,
        path: &FsPath,
        ids: &[String],
        root: Option<&str>,
    ) -> Result<(), String> {
        let mut connection = catalog_connection(path)?;
        let transaction = connection
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .map_err(|e| e.to_string())?;
        crate::collaboration::purge_owned_team(&transaction, ids)?;
        for id in ids {
            transaction
                .execute("DELETE FROM collab_vendor_routes WHERE scope=?", [id])
                .map_err(|e| e.to_string())?;
            transaction
                .execute("DELETE FROM session_catalog WHERE session_id=?1", [id])
                .map_err(|e| e.to_string())?;
            transaction
                .execute("DELETE FROM workspaces WHERE owner_session_id=?1", [id])
                .map_err(|e| e.to_string())?;
        }
        if let Some(root) = root {
            let count = transaction
                .execute(
                    "DELETE FROM session_family_cleanup WHERE root_session_id=?1",
                    [root],
                )
                .map_err(|e| e.to_string())?;
            if count != ids.len() {
                return Err("Cleanup manifest changed before settlement.".into());
            }
        }
        transaction.commit().map_err(|e| e.to_string())?;
        for id in ids {
            if self.delete_session(id) {
                self.changes.send_replace(());
                crate::collaboration::journal_wake::catalog_mandate_changed(path, Some(id));
            }
        }
        Ok(())
    }

    pub(crate) fn public_value(&self) -> Value {
        let mut projects = self.projects.clone();
        let mut sessions = self.sessions.clone();
        projects.sort_by(|left, right| right.updated_at.cmp(&left.updated_at));
        sessions.sort_by(|left, right| right.updated_at.cmp(&left.updated_at));
        json!({
            "projects": projects.into_iter().map(|project| json!({
                "id": project.id,
                "title": project.title,
                "workspaceBindings": self.binding_display(&project.workspace_ids),
                "createdAt": project.created_at,
                "updatedAt": project.updated_at,
            })).collect::<Vec<_>>(),
            "sessions": sessions.into_iter().map(|session| {
                let mut value = json!({
                    "id": session.id,
                    "title": session.title,
                    "workspaceBindings": session.workspace_bindings,
                    "createdAt": session.created_at,
                    "updatedAt": session.updated_at,
                });
                if let Some(project_id) = session.project_id {
                    value["projectId"] = json!(project_id);
                }
                if let Some(profile_id) = session.profile_id {
                    value["profileId"] = json!(profile_id);
                }
                value
            }).collect::<Vec<_>>(),
        })
    }

    pub(crate) fn management_value(&self) -> Value {
        let mut value = self.public_value();
        value["workspaces"] = Value::Array(
            self.workspaces
                .iter()
                .filter(|workspace| workspace.owner_session_id.is_none())
                .map(|workspace| {
                    json!({
                        "workspaceId": workspace.workspace_id,
                        "displayName": workspace.display_name,
                        "canonicalRoot": workspace.canonical_root,
                        "createdAt": workspace.created_at,
                    })
                })
                .collect(),
        );
        value
    }

    pub(crate) fn project(&self, project_id: &str) -> Option<&ConversationProjectRecord> {
        self.projects
            .iter()
            .find(|project| project.id == project_id)
    }

    pub(crate) fn session(&self, session_id: &str) -> Option<&ConversationSessionRecord> {
        self.sessions
            .iter()
            .find(|session| session.id == session_id)
    }

    /// Direct chats share the durable ID namespace but never enter the native session list.
    pub(crate) fn session_id_taken(&self, path: &FsPath, id: &str) -> Result<bool, String> {
        if self.session(id).is_some() {
            return Ok(true);
        }
        catalog_connection(path)?
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM session_catalog WHERE session_id=?)",
                [id],
                |row| row.get(0),
            )
            .map_err(|e| e.to_string())
    }

    pub(crate) fn workspace_by_root(
        &self,
        canonical_root: &str,
    ) -> Option<&ConversationWorkspaceRecord> {
        self.workspaces
            .iter()
            .find(|workspace| workspace.canonical_root == canonical_root)
    }

    pub(crate) fn workspace(&self, workspace_id: &str) -> Option<&ConversationWorkspaceRecord> {
        self.workspaces
            .iter()
            .find(|workspace| workspace.workspace_id == workspace_id)
    }

    pub(crate) fn session_workdir(&self, session_id: &str) -> Option<&ConversationWorkspaceRecord> {
        self.workspaces.iter().find(|workspace| {
            workspace.session_workdir && workspace.owner_session_id.as_deref() == Some(session_id)
        })
    }

    pub(crate) fn insert_project(&mut self, project: ConversationProjectRecord) {
        self.projects.retain(|candidate| candidate.id != project.id);
        self.projects.insert(0, project);
    }

    pub(crate) fn insert_session(&mut self, session: ConversationSessionRecord) {
        self.sessions.retain(|candidate| candidate.id != session.id);
        self.sessions.insert(0, session);
    }

    pub(crate) fn project_binding_snapshot(
        &self,
        project_id: &str,
    ) -> Result<Vec<WorkspaceBindingDisplayRecord>, &'static str> {
        let project = self
            .project(project_id)
            .ok_or("conversation_project_not_found")?;
        Ok(self.binding_display(&project.workspace_ids))
    }

    pub(crate) fn delete_project(&mut self, project_id: &str, now: &str) -> bool {
        let before = self.projects.len();
        self.projects.retain(|project| project.id != project_id);
        if self.projects.len() == before {
            return false;
        }
        for session in &mut self.sessions {
            if session.project_id.as_deref() == Some(project_id) {
                session.project_id = None;
                session.updated_at = now.to_string();
            }
        }
        true
    }

    pub(crate) fn delete_session(&mut self, session_id: &str) -> bool {
        let before = self.sessions.len();
        self.sessions.retain(|session| session.id != session_id);
        if self.sessions.len() == before {
            return false;
        }
        self.workspaces
            .retain(|workspace| workspace.owner_session_id.as_deref() != Some(session_id));
        true
    }

    fn binding_display(&self, workspace_ids: &[String]) -> Vec<WorkspaceBindingDisplayRecord> {
        workspace_ids
            .iter()
            .filter_map(|id| self.workspace(id))
            .map(|workspace| WorkspaceBindingDisplayRecord {
                workspace_id: workspace.workspace_id.clone(),
                display_name: workspace.display_name.clone(),
            })
            .collect()
    }

    fn read_all(connection: &Connection) -> Result<Self, String> {
        let mut catalog = Self::default();
        {
            let mut statement = connection
                .prepare(
                    "SELECT w.workspace_id, w.display_name, w.canonical_root, w.owner_session_id, w.created_at,
                            d.workspace_id IS NOT NULL
                     FROM workspaces w LEFT JOIN session_workdirs d ON d.workspace_id=w.workspace_id
                     ORDER BY w.created_at, w.workspace_id",
                )
                .map_err(|error| format!("Failed to read workspace catalog: {error}"))?;
            let rows = statement
                .query_map([], |row| {
                    Ok(ConversationWorkspaceRecord {
                        workspace_id: row.get(0)?,
                        display_name: row.get(1)?,
                        canonical_root: row.get(2)?,
                        owner_session_id: row.get(3)?,
                        created_at: row.get(4)?,
                        session_workdir: row.get(5)?,
                    })
                })
                .map_err(|error| format!("Failed to read workspace catalog: {error}"))?;
            for row in rows {
                let mut workspace =
                    row.map_err(|error| format!("Failed to decode workspace catalog: {error}"))?;
                shorten_folder_label(&workspace.canonical_root, &mut workspace.display_name);
                catalog.workspaces.push(workspace);
            }
        }
        {
            let mut statement = connection
                .prepare("SELECT project_id, title, created_at, updated_at FROM projects WHERE NOT EXISTS(SELECT 1 FROM collab_hidden_domains WHERE domain=project_id)")
                .map_err(|error| format!("Failed to read project catalog: {error}"))?;
            let rows = statement
                .query_map([], |row| {
                    Ok(ConversationProjectRecord {
                        id: row.get(0)?,
                        title: row.get(1)?,
                        workspace_ids: Vec::new(),
                        created_at: row.get(2)?,
                        updated_at: row.get(3)?,
                    })
                })
                .map_err(|error| format!("Failed to read project catalog: {error}"))?;
            for row in rows {
                catalog.projects.push(
                    row.map_err(|error| format!("Failed to decode project catalog: {error}"))?,
                );
            }
            for project in &mut catalog.projects {
                let mut binding_statement = connection
                    .prepare(
                        "SELECT workspace_id FROM project_workspace_bindings
                         WHERE project_id=?1 ORDER BY position",
                    )
                    .map_err(|error| format!("Failed to read project binding: {error}"))?;
                let bindings = binding_statement
                    .query_map(params![project.id], |row| row.get::<_, String>(0))
                    .map_err(|error| format!("Failed to read project binding: {error}"))?;
                for binding in bindings {
                    project.workspace_ids.push(
                        binding.map_err(|error| {
                            format!("Failed to decode project binding: {error}")
                        })?,
                    );
                }
            }
        }
        {
            let mut statement = connection
                .prepare(
                    "SELECT s.session_id, s.title, s.project_id,
                            s.workspace_bindings_json, s.profile_id, s.created_at, s.updated_at, t.source
                     FROM session_catalog s LEFT JOIN conversation_titles t ON t.session_id=s.session_id
                     WHERE NOT EXISTS(SELECT 1 FROM direct_chat_sessions d WHERE d.session_id=s.session_id)",
                )
                .map_err(|error| format!("Failed to read session catalog: {error}"))?;
            let rows = statement
                .query_map([], |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, Option<String>>(2)?,
                        row.get::<_, String>(3)?,
                        row.get::<_, Option<String>>(4)?,
                        row.get::<_, String>(5)?,
                        row.get::<_, String>(6)?,
                        row.get::<_, Option<String>>(7)?,
                    ))
                })
                .map_err(|error| format!("Failed to read session catalog: {error}"))?;
            for row in rows {
                let (
                    id,
                    title,
                    project_id,
                    bindings,
                    profile_id,
                    created_at,
                    updated_at,
                    title_source,
                ) = row.map_err(|error| format!("Failed to decode session catalog: {error}"))?;
                let mut workspace_bindings: Vec<WorkspaceBindingDisplayRecord> =
                    serde_json::from_str(&bindings)
                        .map_err(|error| format!("Corrupt session binding display: {error}"))?;
                for binding in &mut workspace_bindings {
                    if binding.display_name.len() > TITLE_LIMIT {
                        if let Some(folder) = catalog.workspace(&binding.workspace_id) {
                            shorten_folder_label(&folder.canonical_root, &mut binding.display_name);
                        }
                    }
                }
                catalog.sessions.push(ConversationSessionRecord {
                    id,
                    title,
                    title_source: title_source
                        .as_deref()
                        .map(ConversationTitleSource::decode)
                        .transpose()?,
                    project_id,
                    workspace_bindings,
                    profile_id,
                    created_at,
                    updated_at,
                });
            }
        }
        catalog.validate()?;
        Ok(catalog)
    }

    fn validate(&self) -> Result<(), String> {
        let declared_session_ids = self
            .sessions
            .iter()
            .map(|session| session.id.as_str())
            .collect::<std::collections::HashSet<_>>();
        let mut workspace_ids = std::collections::HashSet::new();
        let mut canonical_roots = std::collections::HashSet::new();
        let mut workdir_owners = std::collections::HashSet::new();
        for workspace in &self.workspaces {
            validate_record_id("workspaceId", &workspace.workspace_id)?;
            validate_title(&workspace.display_name)?;
            if workspace.session_workdir
                && (workspace.owner_session_id.is_none()
                    || !workdir_owners.insert(workspace.owner_session_id.as_deref()))
            {
                return Err("Session working directory owner is missing or duplicated".into());
            }
            if workspace
                .owner_session_id
                .as_deref()
                .is_some_and(|session_id| !declared_session_ids.contains(session_id))
            {
                return Err(
                    "Host-owned attachment workspace references a missing session.".to_string(),
                );
            }
            if !workspace_ids.insert(workspace.workspace_id.as_str())
                || !canonical_roots.insert(workspace.canonical_root.as_str())
            {
                return Err("Duplicate ID or path in workspace catalog.".to_string());
            }
        }
        let mut project_ids = std::collections::HashSet::new();
        for project in &self.projects {
            validate_record_id("projectId", &project.id)?;
            validate_title(&project.title)?;
            if !project_ids.insert(project.id.as_str()) {
                return Err("Duplicate projectId in project catalog.".to_string());
            }
            let mut bindings = std::collections::HashSet::new();
            for workspace_id in &project.workspace_ids {
                if !workspace_ids.contains(workspace_id.as_str()) || !bindings.insert(workspace_id)
                {
                    return Err(format!(
                        "Invalid workspace binding for project {}.",
                        project.id
                    ));
                }
            }
        }
        let mut session_ids = std::collections::HashSet::new();
        for session in &self.sessions {
            validate_record_id("sessionId", &session.id)?;
            validate_title(&session.title)?;
            if !session_ids.insert(session.id.as_str()) {
                return Err("Duplicate sessionId in session catalog.".to_string());
            }
            if session
                .project_id
                .as_deref()
                .is_some_and(|id| !project_ids.contains(id))
            {
                return Err(format!(
                    "Session {} references a missing project.",
                    session.id
                ));
            }
            let mut bindings = std::collections::HashSet::new();
            for binding in &session.workspace_bindings {
                validate_record_id("workspaceId", &binding.workspace_id)?;
                validate_title(&binding.display_name)?;
                let canonical_display_name = self
                    .workspace(&binding.workspace_id)
                    .map(|workspace| workspace.display_name.as_str());
                if canonical_display_name != Some(binding.display_name.as_str())
                    || !bindings.insert(binding.workspace_id.as_str())
                {
                    return Err(format!(
                        "Invalid workspace creation snapshot for session {}.",
                        session.id
                    ));
                }
            }
        }
        Ok(())
    }
}

pub(crate) fn canonical_folder_path(path: &str) -> Result<String, String> {
    let canonical =
        fs::canonicalize(path).map_err(|error| format!("Local folder unavailable: {error}"))?;
    if !canonical.is_dir() {
        return Err("Project path must be a local folder.".to_string());
    }
    Ok(canonical.to_string_lossy().to_string())
}

fn folder_name(canonical_root: &str) -> &str {
    FsPath::new(canonical_root)
        .file_name()
        .and_then(|value| value.to_str())
        .filter(|value| !value.is_empty())
        .unwrap_or("Workspace")
}

// Older catalogs copied the full folder name into both the workspace and the
// session snapshot. Never shorten an unrelated label into a matching prefix.
pub(crate) fn shorten_folder_label(root: &str, label: &mut String) {
    if label.len() <= TITLE_LIMIT || label != folder_name(root) {
        return;
    }
    if label.chars().count() > TITLE_LIMIT {
        *label = label.chars().take(TITLE_LIMIT - 1).chain(['…']).collect();
    }
}

pub(crate) fn workspace_display_name(canonical_root: &str) -> String {
    let mut label = folder_name(canonical_root).to_owned();
    shorten_folder_label(canonical_root, &mut label);
    label
}

pub(crate) fn clean_title(value: &str) -> Result<String, String> {
    let title = value.trim();
    validate_title(title)?;
    Ok(title.to_string())
}

pub(crate) fn automatic_conversation_title(value: &str) -> String {
    let line = value.lines().next().unwrap_or_default().trim();
    let mut chars = line.chars();
    let mut title: String = chars.by_ref().take(48).collect();
    // Mark a truncated title with a visible ellipsis.
    if chars.next().is_some() {
        title.push('…');
    }
    title
}

pub(crate) fn catalog_connection(path: &FsPath) -> Result<Connection, String> {
    let connection = Connection::open(path).map_err(|error| error.to_string())?;
    connection
        .busy_timeout(Duration::from_secs(5))
        .map_err(|error| error.to_string())?;
    connection
        .execute_batch("PRAGMA foreign_keys=ON; PRAGMA synchronous=FULL;")
        .map_err(|error| error.to_string())?;
    schema::verify(&connection)?;
    Ok(connection)
}

pub(crate) fn validate_title(value: &str) -> Result<(), String> {
    if value.is_empty()
        || value.chars().count() > TITLE_LIMIT
        || value.chars().any(char::is_control)
    {
        return Err("Name must contain 1 to 120 printable characters.".to_string());
    }
    Ok(())
}

fn validate_record_id(field: &str, value: &str) -> Result<(), String> {
    if !achbit_kernel_abi::valid_session_identity(value) {
        return Err(format!("Invalid local ID in {field}."));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    struct Store(PathBuf);
    impl Store {
        fn new() -> Self {
            let root = std::env::temp_dir().join(format!(
                "achbit-catalog-{}",
                format!(
                    "{}-{}-{}",
                    std::process::id(),
                    crate::now_millis(),
                    NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
                )
            ));
            fs::create_dir(&root).unwrap();
            Self(root)
        }
        fn path(&self) -> PathBuf {
            self.0.join("catalog.sqlite3")
        }
    }
    impl Drop for Store {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    fn session(id: &str) -> ConversationSessionRecord {
        ConversationSessionRecord {
            id: id.into(),
            title: id.into(),
            title_source: Some(ConversationTitleSource::Initial),
            workspace_bindings: vec![],
            project_id: None,
            profile_id: None,
            created_at: "now".into(),
            updated_at: "now".into(),
        }
    }
    fn workspace(id: &str, root: &FsPath, owner: Option<&str>) -> ConversationWorkspaceRecord {
        ConversationWorkspaceRecord {
            workspace_id: id.into(),
            display_name: id.into(),
            canonical_root: root.to_string_lossy().into(),
            owner_session_id: owner.map(str::to_string),
            session_workdir: false,
            created_at: "now".into(),
        }
    }

    #[test]
    fn long_folder_names_keep_their_paths_and_legacy_session_bindings() {
        let store = Store::new();
        let path = store.path();
        let mut catalog = ConversationCatalog::load(&path).unwrap();
        let exact = "界".repeat(120);
        let leaf = format!("{exact}x");
        let root = store.0.join(&leaf);
        let mut folder = workspace("workspace:long", &root, None);
        folder.display_name = leaf.clone();
        let mut entry = session("session:long");
        entry
            .workspace_bindings
            .push(WorkspaceBindingDisplayRecord {
                workspace_id: folder.workspace_id.clone(),
                display_name: leaf.clone(),
            });
        catalog
            .write_rows(&path, vec![folder], None, Some(entry))
            .unwrap();
        let reopened = ConversationCatalog::load(&path).unwrap();
        let ws = reopened.workspace("workspace:long").unwrap();
        assert_eq!(ws.canonical_root, root.to_str().unwrap());
        assert_eq!(workspace_display_name(&exact), exact);
        assert_eq!(ws.display_name, format!("{}…", "界".repeat(119)));
        assert_eq!(workspace_display_name(&ws.canonical_root), ws.display_name);
        assert_eq!(
            reopened.session("session:long").unwrap().workspace_bindings[0].display_name,
            ws.display_name
        );
        assert!(clean_title(&leaf).is_err());
        let db = catalog_connection(&path).unwrap();
        let original: String = db
            .query_row("SELECT display_name FROM workspaces", [], |row| row.get(0))
            .unwrap();
        assert_eq!(original, leaf);
        db.execute("UPDATE session_catalog SET workspace_bindings_json=json_set(workspace_bindings_json,'$[0].displayName',?1)", [format!("{exact}y")]).unwrap();
        assert!(ConversationCatalog::load(&path).is_err());
    }

    #[test]
    fn session_identities_round_trip_without_changing_the_display_title_contract() {
        let path = Store::new();
        let db = path.path();
        let mut catalog = ConversationCatalog::load(&db).unwrap();
        let id = "会话资料".repeat(512);
        let mut entry = session(&id);
        entry.title = "Setup".into();
        catalog.write_rows(&db, vec![], None, Some(entry)).unwrap();
        assert_eq!(
            ConversationCatalog::load(&db)
                .unwrap()
                .session(&id)
                .unwrap()
                .title,
            "Setup"
        );
        assert!(validate_record_id("sessionId", "bad\0id").is_err());
        assert!(validate_title(&id).is_err());
    }

    #[test]
    fn session_registration_waits_for_a_concurrent_catalog_writer() {
        let store = Store::new();
        let path = store.path();
        let mut catalog = ConversationCatalog::load(&path).unwrap();
        let mut writer = catalog_connection(&path).unwrap();
        let transaction = writer
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .unwrap();
        let workspace = workspace("active-project", &store.0, None);
        let (started, waiting) = std::sync::mpsc::channel();
        let (completed, result) = std::sync::mpsc::channel();
        std::thread::scope(|scope| {
            scope.spawn(|| {
                started.send(()).unwrap();
                let registration = catalog.write_rows(
                    &path,
                    vec![workspace],
                    None,
                    Some(session("session:concurrent")),
                );
                completed.send(registration).unwrap();
            });
            waiting.recv().unwrap();
            // Another writer holds the catalog while the Session registers its directory.
            let during_write = result.recv_timeout(Duration::from_millis(150));
            transaction.commit().unwrap();
            assert!(matches!(
                during_write,
                Err(std::sync::mpsc::RecvTimeoutError::Timeout)
            ));
            result.recv().unwrap().unwrap();
        });
        let reopened = ConversationCatalog::load(&path).unwrap();
        assert!(reopened.session("session:concurrent").is_some());
        assert!(reopened.workspace("active-project").is_some());
    }

    #[test]
    fn family_cleanup_lists_real_references_and_fences_reused_and_new_workspaces() {
        let store = Store::new();
        let path = store.path();
        let owned = store.0.join("private");
        let nested = owned.join("project");
        fs::create_dir_all(&nested).unwrap();
        let adjacent = store.0.join("private-backup");
        fs::create_dir(&adjacent).unwrap();
        let mut catalog = ConversationCatalog::load(&path).unwrap();
        let mut private = workspace("workspace:private", &owned, Some("session:owner"));
        private.session_workdir = true;
        catalog
            .write_rows(
                &path,
                vec![
                    private,
                    workspace("workspace:subdir", &nested, None),
                    workspace("workspace:adjacent", &adjacent, None),
                    workspace("workspace:ancestor", &store.0, None),
                ],
                None,
                Some(session("session:owner")),
            )
            .unwrap();
        let project = ConversationProjectRecord {
            id: "project:separate".into(),
            title: "Separate".into(),
            workspace_ids: vec!["workspace:private".into()],
            created_at: "now".into(),
            updated_at: "now".into(),
        };
        let mut other = session("session:other");
        other.workspace_bindings = vec![WorkspaceBindingDisplayRecord {
            workspace_id: "workspace:subdir".into(),
            display_name: "workspace:subdir".into(),
        }];
        catalog
            .write_rows(&path, vec![], Some(project.clone()), Some(other.clone()))
            .unwrap();
        let mut reopened = ConversationCatalog::load(&path).unwrap();
        let journal =
            crate::local_agent_store::LocalAgentJournal::open(&store.0.join("sessions.sqlite3"))
                .unwrap();
        let family = std::collections::HashSet::from(["session:owner".to_owned()]);
        let roots = std::slice::from_ref(&owned);
        let why = reopened
            .external_directory_references(&family, roots, &journal)
            .unwrap_err();
        assert!(why.contains("project:separate") && why.contains("session:other"));
        reopened
            .remove_project(&path, "project:separate", "now", false)
            .unwrap();
        other.workspace_bindings.clear();
        reopened
            .write_rows(&path, vec![], None, Some(other))
            .unwrap();
        journal
            .create_session("session:other", "Other", &json!([]), None, None)
            .unwrap();
        journal.append(&json!({"type":"session.directory-index.attached","sessionId":"session:other",
            "payload":{"commandId":"attach", "workspaceBinding":{"workspaceId":"workspace:subdir","displayName":"Nested"}}})).unwrap();
        assert!(reopened
            .external_directory_references(&family, roots, &journal)
            .unwrap_err()
            .contains("session:other"));
        journal
            .append(
                &json!({"type":"session.directory-index.detached","sessionId":"session:other",
            "payload":{"commandId":"detach", "workspaceId":"workspace:subdir"}}),
            )
            .unwrap();
        reopened
            .external_directory_references(&family, roots, &journal)
            .unwrap();
        journal.append(&json!({"type":"message.committed","sessionId":"session:other",
            "payload":{"messageId":"message:file","role":"user","content":"reference", "filesystemReferences":[{
                "referenceId":"ref:file","kind":"file","workspaceId":"workspace:ancestor","logicalPath":"private/project/input.txt",
                "mediaType":"text/plain","displayName":"input.txt","byteLength":1}]}})).unwrap();
        let conflict = reopened
            .external_directory_references(&family, roots, &journal)
            .unwrap_err();
        assert!(conflict.contains("session:other") && conflict.contains("input.txt"));
        let mut same_family = family.clone();
        same_family.insert("session:other".to_owned());
        reopened
            .external_directory_references(&same_family, roots, &journal)
            .unwrap();
        let connection = catalog_connection(&path).unwrap();
        connection.execute("INSERT INTO session_family_cleanup(root_session_id,session_id,ordinal,workdir,attachment_root,output_root)
            VALUES ('session:owner','session:owner',0,?1,?2,?3)",
            params![owned.to_str().unwrap(),store.0.join("att").to_str().unwrap(),store.0.join("out").to_str().unwrap()]).unwrap();
        assert!(reopened
            .write_rows(&path, vec![], Some(project.clone()), None)
            .unwrap_err()
            .contains("being deleted"));
        assert!(reopened
            .write_rows(
                &path,
                vec![workspace("workspace:new", &nested.join("deeper"), None)],
                None,
                None
            )
            .is_err());
        let mut safe = project;
        safe.workspace_ids = vec!["workspace:adjacent".into()];
        reopened
            .write_rows(&path, vec![], Some(safe), None)
            .unwrap();
    }

    #[test]
    fn conversation_title_generation_preserves_manual_priority_and_source_after_reopen() {
        let store = Store::new();
        let path = store.path();
        let mut catalog = ConversationCatalog::load(&path).unwrap();
        catalog
            .write_rows(&path, vec![], None, Some(session("session:auto")))
            .unwrap();
        assert!(catalog
            .set_generated_title(&path, "session:auto", "Review database design".into())
            .unwrap());
        let mut reopened = ConversationCatalog::load(&path).unwrap();
        let automatic = reopened.session("session:auto").unwrap();
        assert_eq!(automatic.title, "Review database design");
        assert_eq!(
            automatic.title_source,
            Some(ConversationTitleSource::Generated)
        );
        assert_eq!(
            automatic.updated_at, "now",
            "background metadata must not reorder conversations"
        );
        assert!(!reopened
            .set_generated_title(&path, "session:auto", "Second generation".into())
            .unwrap());

        let mut manual = session("session:manual");
        manual.title = "My chosen name".into();
        manual.title_source = Some(ConversationTitleSource::Manual);
        reopened
            .write_rows(&path, vec![], None, Some(manual))
            .unwrap();
        let mut reopened = ConversationCatalog::load(&path).unwrap();
        assert!(!reopened
            .set_generated_title(&path, "session:manual", "Late model response".into())
            .unwrap());
        assert_eq!(
            reopened.session("session:manual").unwrap().title,
            "My chosen name"
        );
        reopened.remove_session(&path, "session:auto").unwrap();
        assert!(!reopened
            .set_generated_title(&path, "session:auto", "Deleted task result".into())
            .unwrap());
        let connection = Connection::open(&path).unwrap();
        let remaining: i64 = connection
            .query_row(
                "SELECT count(*) FROM conversation_titles WHERE session_id='session:auto'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(
            remaining, 0,
            "deleting a Session also removes its title metadata"
        );
    }

    #[test]
    fn updating_a_session_preserves_bindings_and_unrelated_records_after_reopen() {
        let store = Store::new();
        let path = store.path();
        let mut catalog = ConversationCatalog::load(&path).unwrap();
        let mut target = session("session:one");
        target
            .workspace_bindings
            .push(WorkspaceBindingDisplayRecord {
                workspace_id: "workspace:one".into(),
                display_name: "workspace:one".into(),
            });
        let bindings = target.workspace_bindings.clone();
        catalog
            .write_rows(
                &path,
                vec![workspace("workspace:one", &store.0, None)],
                Some(ConversationProjectRecord {
                    id: "project:one".into(),
                    title: "One".into(),
                    workspace_ids: vec![],
                    created_at: "now".into(),
                    updated_at: "now".into(),
                }),
                Some(target.clone()),
            )
            .unwrap();
        catalog
            .write_rows(&path, vec![], None, Some(session("session:unrelated")))
            .unwrap();
        let unrelated = catalog.public_value()["sessions"]
            .as_array()
            .unwrap()
            .iter()
            .find(|value| value["id"] == "session:unrelated")
            .unwrap()
            .clone();
        target.title = "Updated title".into();
        target.project_id = Some("project:one".into());
        target.profile_id = Some("profile:new".into());
        target.updated_at = "later".into();
        catalog
            .write_rows(&path, vec![], None, Some(target))
            .unwrap();
        let reopened = ConversationCatalog::load(&path).unwrap();
        assert_eq!(catalog.public_value(), reopened.public_value());
        let updated = reopened.session("session:one").unwrap();
        assert_eq!(updated.workspace_bindings, bindings);
        assert_eq!(updated.title, "Updated title");
        assert_eq!(updated.project_id.as_deref(), Some("project:one"));
        assert_eq!(updated.profile_id.as_deref(), Some("profile:new"));
        assert_eq!(updated.updated_at, "later");
        assert!(reopened.public_value()["sessions"]
            .as_array()
            .unwrap()
            .contains(&unrelated));
    }

    #[test]
    fn failed_write_keeps_memory_and_disk_unchanged() {
        let store = Store::new();
        let path = store.path();
        let mut catalog = ConversationCatalog::load(&path).unwrap();
        catalog
            .write_rows(&path, vec![], None, Some(session("session:one")))
            .unwrap();
        let before = catalog.management_value();
        let mut invalid = session("session:one");
        invalid.project_id = Some("project:missing".into());
        assert!(catalog
            .write_rows(
                &path,
                vec![workspace("workspace:new", &store.0, None)],
                None,
                Some(invalid)
            )
            .is_err());
        assert_eq!(catalog.management_value(), before);
        assert_eq!(
            ConversationCatalog::load(&path).unwrap().management_value(),
            before
        );
    }

    #[test]
    fn deleting_session_removes_only_its_owned_attachment_workspaces() {
        let store = Store::new();
        let path = store.path();
        let mut catalog = ConversationCatalog::load(&path).unwrap();
        catalog
            .write_rows(
                &path,
                vec![
                    workspace("workspace:shared", &store.0.join("shared"), None),
                    workspace(
                        "workspace:attachment",
                        &store.0.join("attachment"),
                        Some("session:one"),
                    ),
                ],
                None,
                Some(session("session:one")),
            )
            .unwrap();
        catalog.remove_session(&path, "session:one").unwrap();
        let reopened = ConversationCatalog::load(&path).unwrap();
        assert!(reopened.session("session:one").is_none());
        assert!(reopened.workspace("workspace:shared").is_some());
        assert!(reopened.workspace("workspace:attachment").is_none());
        assert_eq!(catalog.management_value(), reopened.management_value());
    }

    #[test]
    fn catalog_changes_are_published_only_after_committed_mutations() {
        let store = Store::new();
        let path = store.path();
        let mut catalog = ConversationCatalog::load(&path).unwrap();
        let mut changes = catalog.changes.subscribe();
        assert!(!changes.has_changed().unwrap());
        let mut invalid = session("session:invalid");
        invalid.project_id = Some("project:missing".into());
        assert!(catalog
            .write_rows(&path, vec![], None, Some(invalid))
            .is_err());
        assert!(
            !changes.has_changed().unwrap(),
            "failed writes must not notify"
        );
        catalog
            .write_rows(&path, vec![], None, Some(session("session:one")))
            .unwrap();
        assert!(changes.has_changed().unwrap());
        changes.borrow_and_update();
        assert!(ConversationCatalog::load(&path)
            .unwrap()
            .session("session:one")
            .is_some());
        catalog
            .set_generated_title(&path, "session:one", "Generated title".into())
            .unwrap();
        assert!(changes.has_changed().unwrap());
        changes.borrow_and_update();
        assert!(!catalog
            .set_generated_title(&path, "session:one", "Ignored title".into())
            .unwrap());
        assert!(
            !changes.has_changed().unwrap(),
            "ignored title changes do not notify"
        );
        catalog.remove_session(&path, "session:one").unwrap();
        assert!(changes.has_changed().unwrap());
        assert!(ConversationCatalog::load(&path)
            .unwrap()
            .session("session:one")
            .is_none());
    }

    #[test]
    fn public_catalog_omits_absent_optional_session_fields() {
        let mut catalog = ConversationCatalog::default();
        catalog.insert_session(session("session:standalone"));
        let public = catalog.public_value();
        assert!(public["sessions"][0].get("projectId").is_none());
        assert!(public["sessions"][0].get("profileId").is_none());
    }

    #[test]
    fn unsupported_catalog_schema_is_rejected() {
        let store = Store::new();
        let path = store.path();
        ConversationCatalog::load(&path).unwrap();
        Connection::open(&path)
            .unwrap()
            .pragma_update(None, "user_version", CATALOG_VERSION + 1)
            .unwrap();
        assert!(ConversationCatalog::load(&path)
            .unwrap_err()
            .contains("schema"));
    }

    #[test]
    fn automatic_conversation_title_marks_clipped_first_lines() {
        assert_eq!(automatic_conversation_title("简短标题"), "简短标题");
        let exact_limit = "长".repeat(48);
        assert_eq!(automatic_conversation_title(&exact_limit), exact_limit);
        let over_limit = "长".repeat(49);
        assert_eq!(
            automatic_conversation_title(&over_limit),
            format!("{}…", "长".repeat(48))
        );
        assert_eq!(
            automatic_conversation_title("第一行标题\n第二行内容"),
            "第一行标题"
        );
    }
}
