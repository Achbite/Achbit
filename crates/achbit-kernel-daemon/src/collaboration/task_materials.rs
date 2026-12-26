//! User-selected resources are carried as references. The native journal and
//! the Host workspace catalog remain the owners of their contents and paths.
use super::*;

pub(super) fn select(
    db: &Connection,
    p: &str,
    issuer: Option<&str>,
    command: &Value,
) -> R<Vec<Value>> {
    let ids = strings(command, "referenceIds")?;
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    if ids.len() > 8 {
        return fail("Select at most eight attached resources per assignment");
    }
    let sender = issuer.map(|who| member(db, p, who)).transpose()?;
    let session = sender
        .as_ref()
        .and_then(|m| opt(m, "sessionId"))
        .or_else(|| {
            if issuer.is_none() {
                opt(command, "scopeSessionId")
            } else {
                None
            }
        });
    let external = match &sender {
        Some(m) => registration(db, id(m, "registrationId")?)?["kind"] != "native",
        None => false,
    };
    let source_attempt = external.then(|| opt(command, "_sourceAttempt")).flatten();
    let has_journal = source::has_journal(db)?;
    let mut result = Vec::new();
    for key in ids {
        let found = if issuer.is_some() && source_attempt.is_some() {
            read_json(db, "SELECT f.value FROM collab_attempts a JOIN collab_tasks t ON t.project=a.project AND t.id=a.task,
                json_each(t.data,'$.filesystemReferences') f WHERE a.project=? AND a.id=? AND t.member=? AND a.status='running'
                AND f.value->>'$.referenceId'=?", params![p,source_attempt,issuer,key])?
        } else if let Some(session) = session.filter(|_| has_journal) {
            read_json(db, "SELECT f.value FROM journal.session_events e, json_each(e.payload_json,'$.filesystemReferences') f
                WHERE e.session_id=?1 AND e.event_type='message.committed' AND f.value->>'$.referenceId'=?2
                AND NOT EXISTS (SELECT 1 FROM journal.session_events edit WHERE edit.session_id=e.session_id
                    AND edit.event_type='conversation.revised' AND edit.sequence>e.sequence
                    AND e.sequence BETWEEN edit.payload_json->>'$.fromSequence' AND edit.payload_json->>'$.throughSequence') AND
                (e.payload_json->>'$.role'='user' OR (e.payload_json->>'$.role'='system' AND EXISTS(
                    SELECT 1 FROM journal.session_events r WHERE r.session_id=e.session_id AND r.event_type='run.started'
                    AND r.payload_json->>'$.inputMessageId'=e.payload_json->>'$.messageId'
                    AND r.payload_json->>'$.runtimeSnapshot.projectAssignment'=1))) ORDER BY e.sequence DESC LIMIT 1", params![session,key])?
        } else {
            None
        };
        result.push(found.ok_or_else(|| {
            Failure(format!(
                "Attachment is unavailable in the issuing conversation: {key}"
            ))
        })?);
    }
    Ok(result)
}

pub(super) fn references(db: &Connection, p: &str, task: &Value) -> R<Vec<Value>> {
    if let Some(items) = task["filesystemReferences"].as_array() {
        return Ok(items.clone());
    }
    if let Some(original) = opt(&task["opinionFor"], "taskId") {
        return json_rows(db,"SELECT f.value FROM collab_tasks t,json_each(t.data,'$.filesystemReferences') f WHERE t.project=? AND t.id=? ORDER BY f.key",params![p,original]);
    }
    Ok(Vec::new())
}

#[derive(Debug)]
pub(super) enum ExternalPathError {
    Unavailable(Failure),
    Storage(Failure),
}

pub(super) fn external_paths(
    db: &Connection,
    p: &str,
    task: &Value,
) -> Result<Vec<(Value, PathBuf)>, ExternalPathError> {
    use ExternalPathError::{Storage, Unavailable};

    let mut paths = Vec::new();
    for item in references(db, p, task).map_err(Storage)? {
        let base: String = db
            .query_row(
                "SELECT canonical_root FROM workspaces WHERE workspace_id=?",
                [id(&item, "workspaceId").map_err(Unavailable)?],
                |r| r.get(0),
            )
            .map_err(|error| match error {
                rusqlite::Error::QueryReturnedNoRows => Unavailable(error.into()),
                _ => Storage(error.into()),
            })?;
        let path = resolve_external_path(&item, FsPath::new(&base)).map_err(Unavailable)?;
        paths.push((item, path));
    }
    Ok(paths)
}

fn resolve_external_path(item: &Value, base: &FsPath) -> R<PathBuf> {
    let directory = match req(item, "kind")? {
        "file" => false,
        "directory" => true,
        _ => return fail("Unknown attachment type"),
    };
    let relative = req(item, "logicalPath")?;
    crate::host_inspection::selected_path(base, relative, directory)
        .map_err(|error| Failure(format!("Cannot open attachment {relative}: {error}")))
}
