//! Only Host-recorded conversation ownership can delete an archive. A reusable
//! registration, current manager, or manually bound Session is not ownership.
use super::*;
use rusqlite::OpenFlags;
use std::collections::BTreeSet;

fn reference_rows(db: &Connection, sql: &str, args: impl rusqlite::Params) -> R<Vec<String>> {
    let mut statement = db.prepare(sql)?;
    let rows = statement.query_map(args, |r| r.get::<_, String>(0))?;
    Ok(rows.collect::<Result<Vec<_>, _>>()?)
}

pub(super) fn check(db: &Connection, ids: &str, journal: &FsPath) -> R<Vec<String>> {
    let mut conflicts=reference_rows(db,"WITH selected(s) AS (SELECT value FROM json_each(?1)),
      owned(project,id) AS (SELECT project,id FROM collab_tasks WHERE json_extract(data,'$.ownerSessionId') IN selected),
      members(project,id) AS (SELECT m.project,m.id FROM collab_members m JOIN collab_members r ON
        r.project=m.project AND json_extract(m.data,'$.teamRootId')=r.id WHERE json_extract(r.data,'$.ownerSessionId') IN selected)
      SELECT 'project='||t.project||', task='||t.id||', dependsOn='||dep.value FROM collab_tasks t, json_each(t.data,'$.dependsOn') dep
        WHERE (t.project,t.id) NOT IN owned AND (t.project,dep.value) IN owned
      UNION ALL SELECT 'project='||m.project||', member='||m.id||', reference='||edge.atom FROM collab_members m, json_tree(m.data) edge
        WHERE (m.project,m.id) NOT IN members AND (m.project,edge.atom) IN members AND (edge.path='$.contacts' OR edge.fullkey='$.managerId')
      UNION ALL SELECT 'project='||d.project||', delivery='||d.id FROM collab_deliveries d
        WHERE ((d.project,d.sender) IN members) != ((d.project,d.recipient) IN members)
      UNION ALL SELECT 'project='||t.project||', task='||t.id||', member='||t.member FROM collab_tasks t
        WHERE ((t.project,t.id) IN owned) != ((t.project,t.member) IN members)
      ", [ids])?;
    let sessions=json_rows(db,"SELECT DISTINCT json_object('sessionId',json_extract(a.data,'$.provisionedSessionId'),'project',t.project,
        'ownerSessionId',json_extract(t.data,'$.ownerSessionId'),'member',t.member) FROM collab_attempts a JOIN collab_tasks t ON t.project=a.project AND t.id=a.task
        WHERE json_extract(t.data,'$.ownerSessionId') IN (SELECT value FROM json_each(?1)) AND json_type(a.data,'$.provisionedSessionId')='text'
        AND json_type(t.data,'$.opinionFor') IS NULL",[ids])?;
    let mut archive = None;
    let mut children = BTreeSet::new();
    for child in sessions {
        let session = id(&child, "sessionId")?;
        let (p, owner, m) = (
            id(&child, "project")?,
            id(&child, "ownerSessionId")?,
            id(&child, "member")?,
        );
        let catalog_project: Option<Option<String>> = db
            .query_row(
                "SELECT project_id FROM session_catalog WHERE session_id=?",
                [session],
                |r| r.get(0),
            )
            .optional()?;
        if archive.is_none() {
            archive = Some(Connection::open_with_flags(
                journal,
                OpenFlags::SQLITE_OPEN_READ_ONLY,
            )?);
        }
        let archive = archive.as_ref().unwrap();
        let archived = archive.query_row(
            "SELECT EXISTS(SELECT 1 FROM sessions WHERE session_id=?)",
            [session],
            |r| r.get::<_, bool>(0),
        )?;
        if catalog_project.is_none() && !archived {
            continue;
        }
        let bindings=reference_rows(db,"SELECT 'member='||id||', project='||project FROM collab_members WHERE session=?1 AND (id!=?2 OR project!=?3)
          UNION ALL SELECT 'task='||t.id||', project='||t.project FROM collab_attempts a JOIN collab_tasks t ON t.project=a.project AND t.id=a.task
            WHERE (a.session=?1 OR json_extract(a.data,'$.provisionedSessionId')=?1) AND
              (t.project!=?3 OR json_extract(t.data,'$.ownerSessionId') IS NOT ?4 OR t.member!=?2)
          ",params![session,m,p,owner])?;
        conflicts.extend(
            bindings
                .into_iter()
                .map(|reference| format!("Member session {session} ← {reference}")),
        );
        if let Some(tag) = catalog_project.filter(|_| verify_session(db, p, session).is_err()) {
            conflicts.push(format!(
                "Member session {session} is in project {} but belongs to {p}",
                tag.as_deref().unwrap_or("(ungrouped)")
            ));
        }
        if archived {
            let mut attempts=db.prepare("SELECT a.id,coalesce(a.run,json_extract(a.data,'$.proposedRunId')) FROM collab_attempts a JOIN collab_tasks t ON a.project=t.project AND a.task=t.id
                WHERE t.project=? AND t.member=? AND json_extract(t.data,'$.ownerSessionId')=?
                AND (a.session=?4 OR json_extract(a.data,'$.provisionedSessionId')=?4)")?;
            let allowed = attempts
                .query_map(params![p, m, owner, session], |r| {
                    Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?))
                })?
                .collect::<Result<Vec<_>, _>>()?;
            let command_ids: Vec<_> = allowed.iter().map(|(a, _)| a).collect();
            let runs: Vec<_> = allowed.iter().filter_map(|(_, run)| run.as_ref()).collect();
            let independent=reference_rows(archive,"SELECT event_type||' '||event_id FROM session_events WHERE session_id=?1 AND (
                (event_type IN ('input.accepted','input.queued') AND NOT EXISTS(SELECT 1 FROM json_each(?2) WHERE value=json_extract(payload_json,'$.commandId')))
                OR (event_type='run.started' AND NOT EXISTS(SELECT 1 FROM json_each(?3) WHERE value=run_id) AND NOT EXISTS (
                  SELECT 1 FROM session_events original WHERE original.session_id=?1 AND original.event_type='run.started'
                  AND original.run_id IN (SELECT value FROM json_each(?3))
                  AND json_extract(original.payload_json,'$.inputMessageId')=json_extract(session_events.payload_json,'$.inputMessageId')
                  AND json_type(session_events.payload_json,'$.continuation')='object')))
                ", params![session,serde_json::to_string(&command_ids)?,serde_json::to_string(&runs)?])?;
            conflicts.extend(independent.into_iter().map(|input| {
                format!("Member session {session} has independent input or other runs ({input})")
            }));
        }
        children.insert(session.to_owned());
    }
    if !conflicts.is_empty() {
        conflicts.sort();
        conflicts.dedup();
        return fail(&format!(
            "Resolve these collaboration session references first:\n{}",
            conflicts.join("\n")
        ));
    }
    Ok(children.into_iter().collect())
}

pub(crate) fn purge(db: &Connection, sessions: &[String]) -> Result<(), String> {
    purge_team(db, sessions).map_err(|e| e.to_string())
}
fn purge_team(db: &Connection, sessions: &[String]) -> R<()> {
    let exists: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE name='collab_session_bus')",
        [],
        |r| r.get(0),
    )?;
    if !exists {
        return Ok(());
    }
    let selected = serde_json::to_string(sessions)?;
    // The caller's transaction removes the owned rows and the cleanup fence together.
    db.execute_batch("CREATE TEMP TABLE delete_team_members(project TEXT,id TEXT,session TEXT,PRIMARY KEY(project,id));
        CREATE TEMP TABLE delete_team_tasks(project TEXT,id TEXT,PRIMARY KEY(project,id));")?;
    db.execute("INSERT INTO delete_team_members SELECT m.project,m.id,m.session FROM collab_members m JOIN collab_members r ON
        m.project=r.project AND json_extract(m.data,'$.teamRootId')=r.id WHERE json_extract(r.data,'$.ownerSessionId') IN (SELECT value FROM json_each(?))",[&selected])?;
    db.execute("INSERT INTO delete_team_tasks SELECT project,id FROM collab_tasks WHERE json_extract(data,'$.ownerSessionId') IN (SELECT value FROM json_each(?))",[&selected])?;
    db.execute("DELETE FROM collab_receipts WHERE (project,actor) IN (SELECT project,id FROM delete_team_members) OR
        json_extract(body,'$.scopeSessionId') IN (SELECT value FROM json_each(?)) OR
        (project,json_extract(body,'$.memberId')) IN (SELECT project,id FROM delete_team_members) OR
        (project,json_extract(body,'$.managerId')) IN (SELECT project,id FROM delete_team_members) OR
        (project,json_extract(body,'$.taskId')) IN delete_team_tasks OR
        (project,json_extract(response,'$.id')) IN delete_team_tasks OR
        (json_extract(body,'$.action')='template.apply' AND EXISTS (
          SELECT 1 FROM json_each(response,'$.members') member JOIN delete_team_members m
          ON m.project=collab_receipts.project AND m.id=json_extract(member.value,'$.id')))",[&selected])?;
    db.execute(
        "DELETE FROM collab_session_bus WHERE session IN (SELECT value FROM json_each(?))",
        [selected],
    )?;
    // Older pairing revocations recorded only the pairing ID. Resolve their
    // owner while the task's pairing still exists, before the FK cascade.
    db.execute_batch("UPDATE collab_events SET type='session.cleanup',member=NULL,task=NULL,attempt=NULL,payload='{}'
        WHERE type='pairing.revoked' AND (project,json_extract(payload,'$.pairingId')) IN
          (SELECT project,id FROM collab_pairings WHERE (project,task) IN delete_team_tasks);
      DELETE FROM collab_message_reviews WHERE (project,task) IN delete_team_tasks OR
        (project,json_extract(data,'$.senderId')) IN (SELECT project,id FROM delete_team_members);
      DELETE FROM collab_review_routes WHERE (project,json_extract(data,'$.reviewerId')) IN (SELECT project,id FROM delete_team_members);
      DELETE FROM collab_rules WHERE (project,json_extract(data,'$.targetId')) IN (SELECT project,id FROM delete_team_members);
      DELETE FROM collab_deliveries WHERE (project,sender) IN (SELECT project,id FROM delete_team_members)
        OR (project,recipient) IN (SELECT project,id FROM delete_team_members);
      DELETE FROM collab_sources WHERE (project,session) IN (SELECT project,session FROM delete_team_members);
      DELETE FROM collab_waits WHERE (project,member) IN (SELECT project,id FROM delete_team_members);
      DELETE FROM collab_installations WHERE (project,member) IN (SELECT project,id FROM delete_team_members);
      DELETE FROM collab_tasks WHERE (project,id) IN delete_team_tasks;
      UPDATE collab_events SET type='session.cleanup',member=NULL,task=NULL,attempt=NULL,payload='{}'
        WHERE (project,member) IN (SELECT project,id FROM delete_team_members) OR (project,task) IN delete_team_tasks;
      DELETE FROM collab_registry WHERE data->>'$.scopeSessionId' IN
        (SELECT m.session FROM delete_team_members d JOIN collab_members m USING(project,id) WHERE m.data->>'$.plannerMandate'=1);
      DELETE FROM collab_members WHERE (project,id) IN (SELECT project,id FROM delete_team_members);
      DROP TABLE temp.delete_team_members;
      DROP TABLE temp.delete_team_tasks;")?;
    Ok(())
}
