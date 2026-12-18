use super::*;
use sha2::{Digest, Sha256};
use std::collections::HashSet;

// Both the coordinator context and GUI consume the same redacted projection.
// The supplied predicate only names the caller's visibility policy. All user
// values are bound parameters and each attempt keeps its original row order.
pub(super) fn task_summaries(
    db: &Connection,
    predicate: &'static str,
    args: impl Params,
) -> R<Vec<Value>> {
    let sql = format!("SELECT json_set(
        json_remove(t.data,'$.contactGuide','$.filesystemReferences','$.opinionFor.proposal','$.opinionFor.question'),
        '$.title',substr(t.data->>'$.title',1,160),
        '$.attempts',(SELECT json_group_array(json(item)) FROM (
            SELECT json_patch(
                json_remove(a.data,'$.result','$.registration.args','$.checkpoint','$.roleDescription',
                    '$.commandEvidence','$.workspaceSnapshot','$.revisionNote','$.review.note'),
                CASE WHEN json_type(a.data,'$.result')='text' AND (a.status='failed'
                    OR (json_type(t.data,'$.supervises')='object' AND a.status='succeeded'))
                  THEN json_object('outcomePreview',substr(a.data->>'$.result',1,160))
                  ELSE '{{}}' END) AS item
            FROM collab_attempts a WHERE a.project=t.project AND a.task=t.id ORDER BY a.rowid)))
        FROM collab_tasks t WHERE t.project=?1 AND ({predicate}) ORDER BY t.rowid");
    json_rows(db, &sql, args)
}

// Only visit declared neighbours. The mailbox rechecks permissions when a message is sent.
fn team_graph(members: &[Value]) -> (Vec<Value>, Vec<Value>) {
    let by_id: std::collections::HashMap<_, _> = members
        .iter()
        .filter_map(|m| Some((opt(m, "id")?, m)))
        .collect();
    let mut pairs = std::collections::BTreeSet::new();
    let mut contacts = std::collections::BTreeSet::new();
    let mut relations = Vec::new();
    for (id, m) in &by_id {
        let neighbour = |other: &str| other != *id && by_id.contains_key(other);
        if let Some(other) = opt(m, "managerId").filter(|s| neighbour(s)) {
            relations.push(json!({"from":id,"to":other,"kind":"report"}));
            pairs.insert((*id, other));
            pairs.insert((other, *id));
        }
        for other in m["contacts"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
        {
            if neighbour(other) {
                contacts.insert((*id, other));
                pairs.insert((*id, other));
                pairs.insert((other, *id));
            }
        }
    }
    // Stable order is part of snapshotRevision. Reporting and contact grants can
    // coexist for a pair even when a disabled registration has no live routes.
    relations.sort_by(|a, b| opt(a, "from").cmp(&opt(b, "from")));
    for &(from, to) in &contacts {
        let mutual = contacts.contains(&(to, from));
        if !mutual || from < to {
            relations.push(json!({"from":from,"to":to,"kind":"contact","mutual":mutual}));
        }
    }
    let routes = pairs
        .into_iter()
        .filter_map(|(from, to)| {
            let (sender, target) = (by_id[from], by_id[to]);
            if [sender, target]
                .iter()
                .any(|m| opt(m, "lifecycle").is_some_and(|x| x != "active"))
            {
                return None;
            }
            let question = entities::may_send(sender, target, "question");
            let message = entities::may_send(sender, target, "message");
            let delegate = entities::may_delegate(sender, target);
            (question || delegate || message)
                .then(|| json!({"from":from,"to":to,"question":question,"delegate":delegate,"message":message}))
        })
        .collect();
    (relations, routes)
}

/// A GUI reading a conversation sees only that team's identities and its originating work.
pub(super) fn snapshot(db: &Connection, project: &str, session: &str) -> R<Value> {
    let task_ids = work::scoped_task_ids(db, project, session)?;
    let coordinator: Option<String> = db.query_row(
        "SELECT id FROM collab_members WHERE project=? AND session=? AND json_extract(data,'$.plannerMandate')=1",
        params![project, session], |row| row.get(0),
    ).optional()?;
    let retired = if let Some(root) = &coordinator {
        json_rows(db,"SELECT data FROM collab_members WHERE project=? AND json_extract(data,'$.teamRootId')=? AND json_extract(data,'$.lifecycle')='retired' ORDER BY id",params![project,root])?
    } else {
        Vec::new()
    };
    let mut members = match coordinator {
        Some(root) => team::members_for_root(db, project, &root)?,
        None => Vec::new(),
    };
    for member in &mut members {
        if member["plannerMandate"] == true
            && member["sessionId"] == session
            && member["name"] == "项目统筹"
        {
            member["name"] = json!(entities::CENTER_NAME);
        }
    }
    let member_ids: HashSet<&str> = members
        .iter()
        .filter_map(|entry| opt(entry, "id"))
        .collect();
    let tasks = task_summaries(
        db,
        "t.id IN (SELECT value FROM json_each(?2))",
        params![project, serde_json::to_string(&task_ids)?],
    )?;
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
    let bus_event_count: i64 = db.query_row(
        "SELECT count(*) FROM collab_session_bus WHERE project=? AND session=?",
        params![project, session],
        |row| row.get(0),
    )?;
    let customization = members
        .iter()
        .any(|m| m["plannerMandate"] == true && m["allowCustomMembers"] == true);
    let candidates: Vec<_> = members
        .iter()
        .find(|m| m["plannerMandate"] == true && m["sessionId"] == session)
        .map(|center| {
            members
                .iter()
                .filter_map(|m| opt(m, "id"))
                .filter(|id| supervision::validate_reviewer(db, project, center, id).is_ok())
                .collect()
        })
        .unwrap_or_default();
    let mut view = json!({"projectId":project,"scopeSessionId":session,"failureReviewerCandidates":candidates,"members":members,"retiredMembers":retired,"allowCustomMembers":customization,"tasks":[],
        "pendingVendorInputs":vendor_inputs::pending(db,project,session)?,"pendingFileApprovals":file_approval::pending(db,project,&task_ids)?,"evidenceRequests":evidence,"messageReviews":reviews,"reviewRoutes":routes,"rules":rules,"waiting":waiting,
        "events":page["events"],"busEventCount":bus_event_count,"throughSequence":page["throughSequence"],"hasEarlierEvents":page["hasEarlierEvents"]});
    let (relations, routes) = team_graph(&members);
    view["teamRelations"] = Value::Array(relations);
    view["teamRoutes"] = Value::Array(routes);
    view["tasks"] = Value::Array(tasks);
    view["snapshotRevision"] = json!(format!("{:x}", Sha256::digest(serde_json::to_vec(&view)?)));
    Ok(view)
}
