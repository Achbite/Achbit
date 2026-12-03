use super::*;
use sha2::{Digest, Sha256};
use std::collections::HashSet;

/// A GUI reading a conversation sees only that team's identities and its originating work.
pub(super) fn snapshot(db: &Connection, project: &str, session: &str) -> R<Value> {
    verify_session(db, project, session)?;
    let coordinator: Option<String> = db.query_row(
        "SELECT id FROM collab_members WHERE project=? AND session=? AND json_extract(data,'$.plannerMandate')=1",
        params![project, session], |row| row.get(0),
    ).optional()?;
    let members = match coordinator {
        Some(root) => team::members_for_root(db, project, &root)?,
        None => Vec::new(),
    };
    let member_ids: HashSet<&str> = members
        .iter()
        .filter_map(|entry| opt(entry, "id"))
        .collect();
    let task_ids = work::scoped_task_ids(db, project, session)?;
    let task_keys = serde_json::to_string(&task_ids)?;
    let mut statement = db.prepare("SELECT id FROM collab_tasks WHERE project=?1 AND id IN (SELECT value FROM json_each(?2)) ORDER BY rowid")?;
    let rows = statement.query_map(params![project, task_keys], |row| row.get::<_, String>(0))?;
    let tasks = rows
        .map(|row| work::task(db, project, &row?))
        .collect::<R<Vec<_>>>()?;
    let member_owned = |v: &Value, key: &str| opt(v, key).is_some_and(|id| member_ids.contains(id));
    let task_owned = |v: &Value| opt(v, "taskId").is_some_and(|id| task_ids.contains(id));
    let evidence: Vec<_> = network::list(db, project)?
        .into_iter()
        .filter(task_owned)
        .collect();
    let reviews: Vec<_> = gate::records(db, project)?
        .into_iter()
        .filter(|row| {
            task_owned(row) || member_owned(row, "senderId") && member_owned(row, "reviewerId")
        })
        .collect();
    let routes: Vec<_> = gate::routes(db, project)?
        .into_iter()
        .filter(|row| member_owned(row, "reviewerId"))
        .collect();
    let waiting: Vec<_> = mail::waiting(db, project)?
        .into_iter()
        .filter(|row| member_owned(row, "memberId"))
        .collect();
    let rules: Vec<_> = json_rows(
        db,
        "SELECT data FROM collab_rules WHERE project=? ORDER BY id",
        [project],
    )?
    .into_iter()
    .filter(|row| member_owned(row, "targetId"))
    .collect();
    let page = team_bus::page(db, project, session, 0, Some(i64::MAX), 100)?;
    let mut view = json!({"projectId":project,"scopeSessionId":session,"members":members,"tasks":tasks,
        "evidenceRequests":evidence,"messageReviews":reviews,"reviewRoutes":routes,"rules":rules,"waiting":waiting,
        "events":page["events"],"throughSequence":page["throughSequence"],"hasEarlierEvents":page["hasEarlierEvents"]});
    view["snapshotRevision"] = json!(format!("{:x}", Sha256::digest(serde_json::to_vec(&view)?)));
    Ok(view)
}
