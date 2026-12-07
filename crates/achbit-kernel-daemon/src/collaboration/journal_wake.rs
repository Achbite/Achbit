use super::*;
use std::collections::HashSet;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{LazyLock, RwLock};

// The catalog owns these subscriptions. A plain journal commit only reads the
// process-local index, including when the collaboration store is unavailable.
#[derive(Default)]
struct Subscriptions {
    catalog: PathBuf,
    sessions: HashSet<String>,
    active_runs: HashMap<String, HashSet<String>>,
    revision: u64,
    refresh: bool,
}
static BY_JOURNAL: LazyLock<RwLock<HashMap<PathBuf, Subscriptions>>> =
    LazyLock::new(Default::default);
static REVISION: AtomicU64 = AtomicU64::new(1);
fn revision() -> u64 {
    REVISION.fetch_add(1, Ordering::Relaxed)
}
pub(super) fn needs_refresh(path: &FsPath) -> bool {
    let subscriptions = BY_JOURNAL.read().unwrap_or_else(|e| e.into_inner());
    subscriptions.get(path).is_none_or(|entry| entry.refresh)
}
pub(super) struct Update {
    sessions: HashSet<String>,
    active_runs: HashMap<String, HashSet<String>>,
    revision: u64,
}
impl Update {
    pub(super) fn capture(db: &Transaction<'_>) -> R<Self> {
        let mut query = db.prepare(
            "SELECT session FROM collab_members WHERE session IS NOT NULL AND json_extract(data,'$.enabled')=1
             UNION SELECT session FROM collab_attempts WHERE session IS NOT NULL AND status IN ('running','waiting')
             UNION SELECT json_extract(origin,'$.sessionId') FROM collab_evidence_reads
               WHERE status IN ('model','reviewing','human','approved','executing') AND json_type(origin,'$.sessionId')='text'")?;
        let sessions = query
            .query_map([], |row| row.get(0))?
            .collect::<Result<_, _>>()?;
        let mut active_runs: HashMap<String, HashSet<String>> = HashMap::new();
        let mut runs = db.prepare("SELECT session,run FROM collab_attempts WHERE session IS NOT NULL AND run IS NOT NULL AND status IN ('running','waiting')")?;
        let mut rows = runs.query([])?;
        while let Some(row) = rows.next()? {
            active_runs
                .entry(row.get(0)?)
                .or_default()
                .insert(row.get(1)?);
        }
        Ok(Self {
            sessions,
            active_runs,
            revision: revision(),
        })
    }
    pub(super) fn publish(self, catalog: &FsPath, journal: &FsPath) -> bool {
        let mut map = BY_JOURNAL.write().unwrap_or_else(|e| e.into_inner());
        let entry = map.entry(journal.into()).or_default();
        // Concurrent writers may return from SQLite commit in a different order.
        if self.revision < entry.revision {
            return false;
        }
        let newly_observed = !self.sessions.is_subset(&entry.sessions);
        *entry = Subscriptions {
            catalog: catalog.into(),
            sessions: self.sessions,
            active_runs: self.active_runs,
            revision: self.revision,
            refresh: false,
        };
        newly_observed
    }
}

pub(super) fn observes(path: &FsPath, events: &[Value]) -> bool {
    let map = BY_JOURNAL.read().unwrap_or_else(|e| e.into_inner());
    let Some(entry) = map.get(path) else {
        return false;
    };
    events.iter().any(|event| {
        if matches!(
            opt(event, "type"),
            Some(
                "narrative.committed"
                    | "provider.turn.settled"
                    | "tool.requested"
                    | "tool.started"
                    | "tool.completed"
                    | "tool.input-rejected"
                    | "tool.interrupted"
                    | "tool.not-executed"
            )
        ) {
            return opt(event, "sessionId")
                .and_then(|s| entry.active_runs.get(s))
                .is_some_and(|runs| opt(event, "runId").is_some_and(|run| runs.contains(run)));
        }
        opt(event, "sessionId").is_some_and(|s| entry.sessions.contains(s))
            && matches!(
                opt(event, "type"),
                Some(
                    "session.mode.updated"
                        | "session.collaboration.updated"
                        | "session.permissions.updated"
                        | "message.committed"
                        | "input.queued"
                        | "agent.task.created"
                        | "agent.task.started"
                        | "agent.task.completed"
                        | "agent.closed"
                        | "agent.message.received"
                        | "run.started"
                        | "run.waiting"
                        | "plan.confirmed"
                        | "plan.revision.requested"
                        | "plan.cancelled"
                        | "plan.invalidated"
                        | "plan.review.requested"
                        | "run.finishing"
                        | "run.runtime.released"
                        | "run.runtime.release_failed"
                        | "run.settled"
                )
            )
    })
}

// Catalog triggers can withdraw a Session outside a collaboration transaction.
pub(crate) fn catalog_mandate_changed(catalog: &FsPath, session: Option<&str>) {
    let mut map = BY_JOURNAL.write().unwrap_or_else(|e| e.into_inner());
    let mut interested = false;
    for entry in map.values_mut().filter(|e| e.catalog == catalog) {
        if session.is_none_or(|s| entry.sessions.contains(s)) {
            entry.refresh = true;
            entry.revision = revision();
            interested = true;
        }
    }
    drop(map);
    if interested {
        notify_changes();
    }
}
