//! Index only handles minted by a vendor during a bound member execution.
use super::*;
pub(crate) const SCHEMA: &str =
    include_str!("../../../../contracts/agent-runtime/vendor-session-routes.sql");

pub(super) fn bind(db: &Connection, j: &ExternalJob, source: &Value) -> R<()> {
    let Some(scope) = j.owner_session.as_deref() else {
        return Ok(());
    };
    if source["kind"] != "official" {
        return Ok(());
    }
    let session = id(source, "sessionId")?;
    db.execute("INSERT INTO collab_vendor_routes(scope,member,storage,driver,session,project,task,attempt,executable)
       VALUES(?,?,?,?,?,?,?,?,?) ON CONFLICT(scope,member,storage,driver,session) DO NOTHING",
       params![scope,j.member_id,j.storage_key,j.kind,session,j.project_id,j.task_id,j.attempt_id,j.executable])?;
    Ok(())
}

/// Earlier checkpoint continuations copied the prior attempt's vendor locator. A
/// route and the owning ancestor's own thread/turn must both confirm that identity.
pub(super) fn check_checkpoint_history(
    db: &Connection,
    project: &str,
    task: &str,
    scope: &str,
    member: &str,
    attempt: &mut Value,
) -> R<()> {
    let source = &attempt["historySource"];
    if !attempt["checkpoint"].is_string() || source["kind"] != "official" {
        return Ok(());
    }
    let (Some(previous), Some(driver), Some(session)) = (
        opt(attempt, "previousAttemptId"),
        opt(source, "driver"),
        opt(source, "sessionId"),
    ) else {
        return Ok(());
    };
    let Ok(storage) = crate::external_agent::registration_storage_key(&attempt["registration"])
    else {
        return Ok(());
    };
    let copied_item: Option<Option<String>> = db.query_row(
        "WITH RECURSIVE ancestors(id) AS (
           VALUES(?7) UNION SELECT a.data->>'$.previousAttemptId' FROM collab_attempts a JOIN ancestors prev ON prev.id=a.id
           WHERE a.project=?1 AND a.task=?2 AND a.data->>'$.previousAttemptId' IS NOT NULL)
         SELECT owner.data->>'$.deliveryItemId' FROM collab_vendor_routes r JOIN collab_attempts owner
         ON owner.project=r.project AND owner.task=r.task AND owner.id=r.attempt
         WHERE r.project=?1 AND r.task=?2 AND r.scope=?3 AND r.member=?4 AND r.storage=?5
           AND r.driver=?6 AND r.session=?8 AND r.parent IS NULL AND r.attempt!=?9 AND r.attempt IN ancestors
           AND owner.data->>'$.historySource.kind'='official' AND owner.data->>'$.historySource.driver'=r.driver
           AND owner.data->>'$.historySource.sessionId'=r.session AND owner.data->>'$.historySource.turnId' IS ?10",
        params![project,task,scope,member,storage,driver,previous,session,id(attempt,"id")?,opt(source,"turnId")],
        |row|row.get(0),
    ).optional()?;
    if let Some(item) = copied_item {
        let reason = if matches!(
            opt(attempt, "status"),
            Some("failed" | "cancelled" | "succeeded")
        ) {
            "missing"
        } else {
            "pending"
        };
        attempt["historySource"] = json!({"kind":"unavailable","driver":driver,"reason":reason});
        if item.is_some() && opt(attempt, "deliveryItemId") == item.as_deref() {
            attempt.as_object_mut().unwrap().remove("deliveryItemId");
        }
    }
    Ok(())
}

/// A spawn item is the vendor's own successful operation. Mentions of other
/// threads in messages, ordinary sends, waits or close calls are not ownership.
pub(crate) fn spawn(
    c: &FsPath,
    s: &FsPath,
    j: &ExternalJob,
    parent: &str,
    children: &[String],
) -> Result<(), String> {
    let Some(scope) = j.owner_session.as_deref() else {
        return Ok(());
    };
    transaction(c,s,|db|{
        let bound:bool=db.query_row("SELECT EXISTS(SELECT 1 FROM collab_vendor_routes r JOIN collab_attempts a
             ON a.project=r.project AND a.id=r.attempt WHERE r.scope=? AND r.member=? AND r.storage=? AND r.driver=? AND r.session=?
             AND r.state='owned' AND r.attempt=? AND a.status='running')",params![scope,j.member_id,j.storage_key,j.kind,parent,j.attempt_id],|r|r.get(0))?;
        if !bound {return Ok(())}
        for child in children.iter().filter(|c|c.as_str()!=parent){
            db.execute("INSERT INTO collab_vendor_routes(scope,member,storage,driver,session,parent,project,task,attempt,executable)
                VALUES(?,?,?,?,?,?,?,?,?,?) ON CONFLICT(scope,member,storage,driver,session) DO NOTHING",
                params![scope,j.member_id,j.storage_key,j.kind,child,parent,j.project_id,j.task_id,j.attempt_id,j.executable])?;
        }
        Ok(())
    }).map_err(|e|e.to_string())
}

/// Backfill only an existing ownerSessionId and the handle frozen by the driver.
/// A retired member's current registration must never determine old resources.
pub(crate) fn backfill(db: &Connection, scope: &str) -> rusqlite::Result<()> {
    let exists: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE name='collab_attempts')",
        [],
        |r| r.get(0),
    )?;
    if !exists {
        return Ok(());
    }
    db.execute("INSERT OR IGNORE INTO collab_vendor_routes(scope,member,storage,driver,session,project,task,attempt,executable)
     SELECT t.data->>'$.ownerSessionId',t.member,
         (a.data->>'$.registration.id')||CASE WHEN a.data->>'$.registration.instanceId' IS NULL THEN '' ELSE char(0)||(a.data->>'$.registration.instanceId') END,
         a.data->>'$.historySource.driver',a.data->>'$.historySource.sessionId',a.project,a.task,a.id,a.data->>'$.registration.executable'
         FROM collab_attempts a JOIN collab_tasks t ON t.project=a.project AND t.id=a.task
         WHERE t.data->>'$.ownerSessionId'=? AND a.data->>'$.historySource.kind'='official' AND a.data->>'$.historySource.sessionId' IS NOT NULL
         AND a.data->>'$.historySource.driver'=a.data->>'$.registration.kind' AND a.data->>'$.registration.executable' IS NOT NULL",[scope])?;
    Ok(())
}
