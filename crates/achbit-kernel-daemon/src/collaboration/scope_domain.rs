//! A user's project selects defaults. A conversation's immutable domain owns
//! mail, attempts, receipts and sequence numbers, including across project moves.
use super::*;

pub(crate) const SCHEMA: &str =
    include_str!("../../../../contracts/agent-runtime/collaboration-domains.sql");

fn table(db: &Connection, name: &str) -> R<bool> {
    Ok(db.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type='table' AND name=?)",
        [name],
        |r| r.get(0),
    )?)
}
pub(super) fn placement(db: &Connection, s: &str) -> R<Option<String>> {
    db.query_row(
        "SELECT project_id FROM session_catalog WHERE session_id=?1
            AND NOT EXISTS (SELECT 1 FROM direct_chat_sessions WHERE session_id=?1)",
        [s],
        |r| r.get(0),
    )
    .optional()?
    .ok_or_else(|| Failure("Unknown conversation".into()))
}
fn assigned(db: &Connection, s: &str) -> R<Option<String>> {
    Ok(db
        .query_row(
            "SELECT domain FROM collab_scope_domains WHERE session=?",
            [s],
            |r| r.get(0),
        )
        .optional()?)
}
pub(super) fn runtime_domain(db: &Connection, s: &str, run: Option<&str>) -> R<Option<String>> {
    let found: Option<String> = db
        .query_row(
            "SELECT project FROM collab_attempts WHERE session=?1 AND run=?2 LIMIT 1",
            params![s, run],
            |r| r.get(0),
        )
        .optional()?;
    if found.is_some() {
        return Ok(found);
    }
    if let Some(p) = assigned(db, s)? {
        return Ok(Some(p));
    }
    // Provisioned member sessions follow the owning root even after its former
    // project is removed. Independently bound sessions retain their own identity.
    let owner:Option<String>=db.query_row("SELECT a.project FROM collab_attempts a JOIN collab_tasks t ON t.project=a.project AND t.id=a.task
        JOIN collab_scope_domains d ON d.session=t.data->>'$.ownerSessionId' AND d.domain=a.project
        WHERE a.data->>'$.provisionedSessionId'=? LIMIT 1",[s],|r|r.get(0)).optional()?;
    if owner.is_some() {
        return Ok(owner);
    }
    placement(db, s)
}
pub(super) fn attach(db: &Connection, domain: &str, s: &str) -> R<()> {
    db.execute("INSERT INTO collab_scope_domains(session,domain) VALUES(?,?) ON CONFLICT(session) DO NOTHING",params![s,domain])?;
    if assigned(db, s)?.as_deref() != Some(domain) {
        return fail("Conversation already owns another collaboration domain");
    }
    Ok(())
}
pub(super) fn backfill(db: &Connection) -> R<()> {
    if !table(db, "collab_members")?
        || !table(db, "collab_migrations")?
        || db.query_row(
            "SELECT EXISTS(SELECT 1 FROM collab_migrations WHERE id='scope-domain-1')",
            [],
            |r| r.get::<_, bool>(0),
        )?
    {
        return Ok(());
    }
    db.execute("INSERT OR IGNORE INTO collab_scope_domains(session,domain)
        SELECT s.session_id,m.project FROM session_catalog s JOIN collab_members m ON m.session=s.session_id
        WHERE m.data->>'$.plannerMandate'=1 ORDER BY (s.project_id=m.project) DESC,m.rowid",[])?;
    if table(db, "collab_session_bus")? {
        db.execute("INSERT OR IGNORE INTO collab_scope_domains(session,domain) SELECT b.session,b.project FROM collab_session_bus b
            JOIN session_catalog s ON s.session_id=b.session GROUP BY b.session,b.project ORDER BY (s.project_id=b.project) DESC,min(b.rowid)",[])?;
    }
    db.execute(
        "INSERT OR IGNORE INTO collab_migrations VALUES('scope-domain-1')",
        [],
    )?;
    Ok(())
}
fn create_private(db: &Connection, s: &str) -> R<String> {
    let domain = format!("scope:{}", random_id(db)?);
    db.execute("INSERT INTO projects(project_id,title,created_at,updated_at) VALUES(?,'Conversation storage',CURRENT_TIMESTAMP,CURRENT_TIMESTAMP)",[&domain])?;
    db.execute("INSERT INTO collab_hidden_domains VALUES(?)", [&domain])?;
    attach(db, &domain, s)?;
    Ok(domain)
}
pub(super) fn command(
    db: &Connection,
    v: &Value,
    internal: bool,
    call: impl FnOnce(&Value) -> R<Value>,
) -> R<Value> {
    let action = req(v, "action")?;
    if action.starts_with("registry.")
        || matches!(
            action,
            "template.list" | "template.save" | "template.delete"
        )
    {
        return call(v);
    }
    let requested = opt(v, "projectId");
    // Only a user-selected scope authorizes a public lookup. Native callers
    // derive their scope from the bound actor/run and never from GUI hints.
    let scope = if internal {
        opt(v, "sessionId").filter(|_| requested.is_some() && !action.starts_with("native."))
    } else {
        opt(v, "scopeSessionId")
    };
    let task_owner: Option<String> = if !internal
        && scope.is_none()
        && requested.is_some()
        && opt(v, "taskId").is_some()
        && matches!(
            action,
            "task.cancel"
                | "task.retry"
                | "task.review"
                | "attempt.read"
                | "pairing.issue"
                | "pairing.revoke"
        ) {
        db.query_row("SELECT d.session FROM collab_tasks t JOIN collab_scope_domains d ON t.project=d.domain AND t.data->>'$.ownerSessionId'=d.session
             JOIN session_catalog s ON s.session_id=d.session WHERE t.id=?1 AND coalesce(s.project_id,s.session_id)=?2 LIMIT 1",params![opt(v,"taskId"),requested],|r|r.get(0)).optional()?
    } else {
        None
    };
    let Some(s) = scope.or(task_owner.as_deref()) else {
        if let Some(p) = requested.filter(|_| !internal) {
            if db.query_row(
                "SELECT EXISTS(SELECT 1 FROM collab_hidden_domains WHERE domain=?)",
                [p],
                |r| r.get::<_, bool>(0),
            )? {
                return fail("Unknown project");
            }
        }
        return call(v);
    };
    let placed = placement(db, s)?;
    let mut domain = if internal {
        runtime_domain(db, s, opt(v, "runId"))?
    } else {
        assigned(db, s)?
    };
    let expected = placed.as_deref().unwrap_or(s);
    if requested.is_some_and(|p| p != expected && !(internal && Some(p) == domain.as_deref())) {
        return fail("Session does not belong to this project");
    }
    if domain.is_none() {
        domain = placed.clone();
    }
    if domain.is_none()
        && matches!(
            action,
            "team.activate" | "coordinator.bind" | "project.snapshot"
        )
    {
        domain = Some(create_private(db, s)?);
    }
    let domain =
        domain.ok_or_else(|| Failure("Conversation team has not been activated".into()))?;
    if !internal && scope.is_some() {
        let task = match action {
            "task.cancel"
            | "task.retry"
            | "task.review"
            | "pairing.issue"
            | "vendor.input.respond" => Some(id(v, "taskId")?.to_owned()),
            "pairing.revoke" => Some(db.query_row(
                "SELECT task FROM collab_pairings WHERE project=? AND id=?",
                params![domain, id(v, "pairingId")?],
                |r| r.get(0),
            )?),
            "evidence.decide" => Some(db.query_row(
                "SELECT task FROM collab_evidence_reads WHERE project=? AND id=?",
                params![domain, id(v, "approvalId")?],
                |r| r.get(0),
            )?),
            _ => None,
        };
        if let Some(t) = task {
            if !work::scoped_task_ids(db, &domain, s)?.contains(&t) {
                return fail("Task is outside this conversation");
            }
        }
    }
    let mut mapped = v.clone();
    mapped["projectId"] = json!(domain);
    let mut out = call(&mapped)?;
    if !internal {
        if action == "pairing.issue" {
            out["routingProjectId"] = json!(domain);
        }
        if out.get("projectId").is_some() {
            out["projectId"] = json!(expected);
        }
        for field in ["evidenceRequests", "pendingFileApprovals", "fileApprovals"] {
            for ticket in out
                .get_mut(field)
                .and_then(Value::as_array_mut)
                .into_iter()
                .flatten()
            {
                if ticket.get("projectId").is_some() {
                    ticket["projectId"] = json!(expected);
                }
            }
        }
    }
    Ok(out)
}

fn hide_or_delete(db: &Connection, project: &str) -> R<()> {
    backfill(db)?;
    let occupied: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM collab_scope_domains WHERE domain=?)",
        [project],
        |r| r.get(0),
    )?;
    if occupied {
        db.execute(
            "INSERT OR IGNORE INTO collab_hidden_domains VALUES(?)",
            [project],
        )?;
        db.execute(
            "UPDATE projects SET title='Conversation storage' WHERE project_id=?",
            [project],
        )?;
        db.execute(
            "DELETE FROM project_workspace_bindings WHERE project_id=?",
            [project],
        )?;
        if table(db, "collab_team_defaults")? {
            db.execute(
                "DELETE FROM collab_team_defaults WHERE project=?",
                [project],
            )?;
        }
    } else {
        db.execute("DELETE FROM projects WHERE project_id=?", [project])?;
    }
    Ok(())
}

pub(crate) fn bootstrap(db: &Connection) -> Result<(), String> {
    // A catalog transfer can arrive before the collaboration worker opens the
    // old database. Replace its move trigger before updating session placement.
    let old_trigger: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type='trigger' AND name='collab_session_moved')",
        [],|r|r.get(0)).map_err(|e|e.to_string())?;
    if old_trigger {
        db.execute_batch(include_str!(
            "../../../../contracts/agent-runtime/collaboration.sql"
        ))
        .map_err(|e| e.to_string())?;
    }
    backfill(db).map_err(|e| e.to_string())
}
pub(crate) fn remove_directory_project(db: &Connection, p: &str) -> Result<(), String> {
    hide_or_delete(db, p).map_err(|e| e.to_string())
}

pub(super) fn workspace(db: &Connection, domain: &str, scope: Option<&str>) -> R<Value> {
    let project = if let Some(s) = scope {
        placement(db, s)?
    } else {
        Some(domain.to_owned())
    };
    let mut rows = if let Some(p) = project.as_deref() {
        json_rows(db,"SELECT json_object('workspaceId',w.workspace_id,'displayName',w.display_name,'root',w.canonical_root)
            FROM project_workspace_bindings b JOIN workspaces w USING(workspace_id) WHERE b.project_id=? ORDER BY b.position",[p])?
    } else {
        json_rows(db,"SELECT json_object('workspaceId',w.workspace_id,'displayName',w.display_name,'root',w.canonical_root)
            FROM session_catalog s,json_each(s.workspace_bindings_json) b JOIN workspaces w ON w.workspace_id=b.value->>'$.workspaceId'
            WHERE s.session_id=? ORDER BY b.key",[scope])?
    };
    if rows.is_empty() && scope.is_some() && table(db, "session_workdirs")? {
        rows = json_rows(db, "SELECT json_object('workspaceId', w.workspace_id,'displayName',w.display_name,'root',w.canonical_root)
            FROM workspaces w JOIN session_workdirs d USING(workspace_id) WHERE w.owner_session_id=? ORDER BY w.workspace_id LIMIT 1", [scope])?;
    }
    let cwd = rows.first().map(|v| v["root"].clone());
    let bindings: Vec<_> = rows
        .into_iter()
        .map(|mut x| {
            let root = x["root"].take();
            if let (Some(path), Value::String(label)) = (root.as_str(), &mut x["displayName"]) {
                crate::conversation_catalog::shorten_folder_label(path, label);
            }
            json!({"workspaceId":x["workspaceId"],"displayName":x["displayName"]})
        })
        .collect();
    Ok(json!({"bindings":bindings,"cwd":cwd}))
}
pub(crate) fn freeze_before_move(db: &Connection, s: &str) -> Result<(), String> {
    fn run(db: &Connection, s: &str) -> R<()> {
        if !table(db, "collab_tasks")? {
            return Ok(());
        }
        backfill(db)?;
        let Some(domain) = assigned(db, s)? else {
            return Ok(());
        };
        let ws = workspace(db, &domain, Some(s))?;
        let update = format!("UPDATE collab_attempts SET data=json_set(data,'$.workspaceSnapshot',json(?3))
          WHERE project=?1 AND status IN ('queued','running','waiting') AND json_type(data,'$.workspaceSnapshot') IS NULL
          AND task IN ({})", include_str!("scoped_task_ids.sql"));
        db.execute(&update, params![domain, s, ws.to_string()])?;
        Ok(())
    }
    run(db, s).map_err(|e| e.to_string())
}

pub(crate) fn retain_explicit(db: &Connection, s: &str) -> Result<(), String> {
    db.execute("INSERT OR IGNORE INTO session_extra_workspace_bases
        SELECT s.session_id,w.workspace_id,b.key FROM session_catalog s,json_each(s.workspace_bindings_json) b
        JOIN workspaces w ON w.workspace_id=b.value->>'$.workspaceId' WHERE s.session_id=?1 AND NOT EXISTS
        (SELECT 1 FROM project_workspace_bindings d WHERE d.project_id=s.project_id AND d.workspace_id=w.workspace_id)",[s]).map_err(|e|e.to_string())?;
    Ok(())
}
pub(crate) fn base_bindings(
    db: &Connection,
    s: &str,
    project: Option<&str>,
) -> Result<Vec<crate::conversation_catalog::WorkspaceBindingDisplayRecord>, String> {
    let mut stmt=db.prepare("WITH roots(id,ord) AS (
        SELECT workspace_id,position FROM project_workspace_bindings WHERE project_id=?2
        UNION ALL SELECT workspace,2147483648+position FROM session_extra_workspace_bases WHERE session=?1)
        SELECT w.workspace_id,w.display_name,w.canonical_root FROM roots JOIN workspaces w ON w.workspace_id=id GROUP BY w.workspace_id ORDER BY min(ord),w.workspace_id").map_err(|e|e.to_string())?;
    let rows = stmt
        .query_map(params![s, project], |row| {
            let mut display_name = row.get(1)?;
            crate::conversation_catalog::shorten_folder_label(
                &row.get::<_, String>(2)?,
                &mut display_name,
            );
            Ok(crate::conversation_catalog::WorkspaceBindingDisplayRecord {
                workspace_id: row.get(0)?,
                display_name,
            })
        })
        .map_err(|e| e.to_string())?;
    rows.collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())
}
