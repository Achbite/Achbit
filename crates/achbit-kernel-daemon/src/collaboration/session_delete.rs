use super::*;
use rusqlite::OpenFlags;
use std::collections::BTreeSet;
use std::sync::Mutex;

// Session creation crosses two storage owners asynchronously. A cancellation can settle the
// attempt between validating its claim and recording its new Catalog entry.
static CREATING: Mutex<BTreeSet<(PathBuf, String)>> = Mutex::new(BTreeSet::new());
pub(super) struct Creation((PathBuf, String));
impl Creation {
    pub(super) fn begin(catalog: &FsPath, attempt: String) -> R<Self> {
        let key = (catalog.to_owned(), attempt);
        if !CREATING
            .lock()
            .map_err(|_| Failure("Native creation lock failed".into()))?
            .insert(key.clone())
        {
            return fail("Native Session creation is already in progress");
        }
        Ok(Self(key))
    }
}
impl Drop for Creation {
    fn drop(&mut self) {
        if let Ok(mut set) = CREATING.lock() {
            set.remove(&self.0);
        }
    }
}

fn table_exists(db: &Connection, name: &str) -> R<bool> {
    Ok(db.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type='table' AND name=?)",
        [name],
        |r| r.get(0),
    )?)
}

pub(super) fn guard_member_binding(db: &Connection, session: Option<&str>) -> R<()> {
    if let Some(session) = session {
        if table_exists(db, "session_family_cleanup")?
            && db.query_row(
                "SELECT EXISTS(SELECT 1 FROM session_family_cleanup WHERE session_id=?)",
                [session],
                |r| r.get::<_, bool>(0),
            )?
        {
            return fail("Cannot add or change member bindings while deleting the session.");
        }
    }
    Ok(())
}

/// Called in the Catalog owner's IMMEDIATE transaction before installing its durable cleanup fence.
/// The same transaction must cover both the last inventory read and reserving the complete family.
pub(crate) fn check_session_delete(
    db: &Connection,
    sessions: &[String],
    journal: &FsPath,
) -> Result<Vec<String>, String> {
    inspect(db, sessions, journal).map_err(|e| e.to_string())
}

fn inspect(db: &Connection, sessions: &[String], journal: &FsPath) -> R<Vec<String>> {
    if !table_exists(db, "collab_tasks")? {
        return Ok(Vec::new());
    }
    let session_ids = serde_json::to_string(sessions)?;
    let mut query = db.prepare(concat!(
        include_str!("attempt_lifetime.sql"),
        include_str!("session_delete.sql")
    ))?;
    let mut rows = query.query([&session_ids])?;
    let mut opinions = BTreeSet::new();
    let mut journal_db = None;
    while let Some(row) = rows.next()? {
        let (project, task, attempt, status): (String, String, String, String) =
            (row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?);
        let address = format!("project={project}, task={task}, attempt={attempt}");
        let creating = db.path().is_some_and(|c| {
            CREATING.lock().map_or(true, |set| {
                set.contains(&(PathBuf::from(c), attempt.clone()))
            })
        });
        let handed_off = row.get::<_, bool>(8)?;
        if creating
            || (!matches!(status.as_str(), "succeeded" | "failed" | "cancelled") && !handed_off)
        {
            return fail(&format!(
                "The collaboration task is still {status}. Finish or stop it, wait for cleanup, then retry deletion ({address})."
            ));
        }
        if row.get::<_, bool>(7)? {
            return fail(&format!(
                "External runner cleanup is unconfirmed. Check the runtime environment ({address})."
            ));
        }
        let Some(s) = row.get::<_, Option<String>>(4)? else {
            continue;
        };
        // A reviewer is reusable. Only a fresh one-attempt opinion context follows its initiating input.
        if !row.get::<_, bool>(5)? {
            continue;
        }
        let project_of_session: Option<Option<String>> = db
            .query_row(
                "SELECT project_id FROM session_catalog WHERE session_id=?",
                [&s],
                |r| r.get(0),
            )
            .optional()?;
        if journal_db.is_none() {
            journal_db = Some(Connection::open_with_flags(
                journal,
                OpenFlags::SQLITE_OPEN_READ_ONLY,
            )?);
        }
        let j = journal_db.as_ref().unwrap();
        let archived = j.query_row(
            "SELECT EXISTS(SELECT 1 FROM sessions WHERE session_id=?)",
            [&s],
            |r| r.get::<_, bool>(0),
        )?;
        if project_of_session.is_none() && !archived {
            continue;
        }
        // Session creates its journal before the Host registers its Catalog entry. The
        // immutable proposed ID still identifies that archive after a crash in between.
        let shared: bool = db.query_row("SELECT EXISTS(SELECT 1 FROM collab_members WHERE session=?1)
            OR EXISTS(SELECT 1 FROM collab_attempts WHERE (session=?1 OR json_extract(data,'$.proposedSessionId')=?1)
            AND NOT (project=?2 AND id=?3))", params![s,project,attempt], |r|r.get(0))?;
        if shared || project_of_session.is_some_and(|_| verify_session(db, &project, &s).is_err()) {
            return fail(&format!(
                "Review session {s} has another binding or was moved. Resolve shared references first ({address})."
            ));
        }
        let run: Option<String> = row.get(6)?;
        let reused:bool = j.query_row("SELECT EXISTS(SELECT 1 FROM session_events WHERE session_id=?1
            AND ((event_type='run.started' AND (run_id IS NOT ?2 OR json_extract(payload_json,'$.runtimeSnapshot.projectOpinion') IS NOT 1))
              OR (event_type IN ('input.accepted','input.queued') AND json_extract(payload_json,'$.commandId') IS NOT ?3)))",
            params![s,run,attempt],|r|r.get(0))?;
        if reused {
            return fail(&format!(
                "Review session {s} has independent input or other runs. Handle it separately ({address})."
            ));
        }
        opinions.insert(s);
    }
    opinions.extend(team_delete::check(db, &session_ids, journal)?);
    Ok(opinions.into_iter().collect())
}

pub(super) fn check_fenced_work(db: &Connection, journal: &FsPath) -> R<()> {
    if !table_exists(db, "session_family_cleanup")? {
        return Ok(());
    }
    let mut q = db.prepare("SELECT session_id FROM session_family_cleanup")?;
    let reserved = q
        .query_map([], |r| r.get::<_, String>(0))?
        .collect::<Result<Vec<_>, _>>()?;
    if !reserved.is_empty()
        && inspect(db, &reserved, journal)?
            .iter()
            .any(|s| !reserved.contains(s))
    {
        return fail("Cannot add a dedicated review session while deleting the session family.");
    }
    Ok(())
}
