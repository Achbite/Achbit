//! A managed entry is one main conversation (or an independent branch) plus
//! its owned members. A source never implicitly owns its conversation branches.
use super::*;
use rusqlite::Row;

const PAGE_SIZE: usize = 20;
const DEFAULT_DAYS: u32 = 30;
const CHANGED: &str = "storage_inactive_preview_changed";

fn cutoff(days: u32) -> StorageResult<i64> {
    if !(1..=3650).contains(&days) {
        return Err("storage_inactive_days_invalid".into());
    }
    Ok(crate::now_millis() as i64 - i64::from(days) * 86_400_000)
}

impl Sort {
    fn order(self) -> &'static str {
        match self {
            Self::Recent => "touched DESC, r.session_id DESC",
            Self::Oldest => "touched ASC, r.session_id ASC",
            Self::Largest => "private_bytes DESC, r.session_id DESC",
            Self::Smallest => "private_bytes ASC, r.session_id ASC",
        }
    }
    fn key(self, entry: &Entry) -> i64 {
        match self {
            Self::Recent | Self::Oldest => entry.touched,
            Self::Largest | Self::Smallest => entry.private_bytes,
        }
    }
    fn follows(self, entry: &Entry, cursor: &(i64, String)) -> bool {
        let current = (self.key(entry), &entry.id);
        let prior = (cursor.0, &cursor.1);
        match self {
            Self::Recent | Self::Largest => current < prior,
            Self::Oldest | Self::Smallest => current > prior,
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Entry {
    id: String,
    title: String,
    project: Option<String>,
    touched: i64,
    archived: bool,
    pending: bool,
    branch: bool,
    branch_depth: i64,
    agents: i64,
    private_bytes: i64,
    shared_bytes: i64,
    branches: i64,
    active: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    inactive_preview: Option<String>,
}

impl Entry {
    fn from_row(r: &Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            id: r.get(0)?,
            title: r.get(1)?,
            project: r.get(2)?,
            touched: r.get(3)?,
            archived: r.get(4)?,
            pending: r.get(5)?,
            branch: r.get(6)?,
            agents: r.get(7)?,
            private_bytes: r.get(8)?,
            shared_bytes: r.get(9)?,
            branches: r.get(10)?,
            branch_depth: r.get(11)?,
            active: false,
            inactive_preview: None,
        })
    }
}

// Only the fixed Sort enum contributes SQL text. Keep filter input and ids
// bound. Limit after checking the whole family, never before an activity check.
const ENTRIES: &str = "
WITH RECURSIVE roots AS (
    SELECT c.session_id,c.title,p.title AS project,
           a.session_id IS NOT NULL AS archived,d.root_session_id IS NOT NULL AS pending,
           b.session_id IS NOT NULL AS branch, coalesce(json_array_length(b.lineage_json),0) AS branch_depth
    FROM session_catalog c
    LEFT JOIN projects p USING(project_id)
    LEFT JOIN storage_session_stats s USING(session_id)
    LEFT JOIN session_archives a USING(session_id)
    LEFT JOIN session_family_cleanup d USING(session_id)
    LEFT JOIN session_branches b USING(session_id)
    WHERE s.owner_id IS NULL AND (s.session_id IS NOT NULL OR d.root_session_id IS NOT NULL)
      AND (d.root_session_id IS NULL OR d.root_session_id=c.session_id)
      AND (instr(lower(c.title),lower(?1))>0 OR instr(lower(p.title),lower(?1))>0)
      AND (NOT ?2 OR a.session_id IS NOT NULL)
      AND (NOT ?3 OR d.root_session_id IS NOT NULL)
      AND (NOT ?4 OR d.root_session_id IS NULL)
      AND (?5 IS NULL OR c.session_id=?5)
), family(root,id) AS (
    SELECT session_id,session_id FROM roots
    UNION ALL
    SELECT f.root,s.session_id FROM family f JOIN storage_session_stats s ON s.owner_id=f.id
), totals AS (
    SELECT f.root, count(*)-1 AS agents,
        max(max(CAST(c.updated_at AS INTEGER),coalesce(CAST(s.last_event AS INTEGER),0))) AS touched,
        coalesce(sum(s.private_bytes),0) AS private_bytes,
        coalesce(sum(s.shared_bytes),0) AS shared_bytes
    FROM family f JOIN session_catalog c ON c.session_id=f.id
    LEFT JOIN storage_session_stats s ON s.session_id=f.id
    GROUP BY f.root
)
SELECT r.session_id,r.title,r.project,t.touched,r.archived,r.pending,r.branch,
       t.agents,t.private_bytes,t.shared_bytes,
       (SELECT count(*) FROM session_branches b WHERE b.source_session_id=r.session_id),r.branch_depth
FROM roots r JOIN totals t ON t.root=r.session_id WHERE t.touched<?6";

const MEMBERS: &str = "
WITH RECURSIVE family(id) AS (
    SELECT ?1 UNION SELECT s.session_id FROM family f JOIN storage_session_stats s ON s.owner_id=f.id
)
SELECT f.id, c.updated_at, s.through_sequence, s.last_event, c.project_id,
       d.session_id IS NOT NULL
FROM family f LEFT JOIN session_catalog c ON c.session_id=f.id
LEFT JOIN storage_session_stats s ON s.session_id=f.id
LEFT JOIN session_family_cleanup d ON d.session_id=f.id
ORDER BY f.id";

pub(super) fn family_active(
    db: &Connection,
    journal: &Connection,
    root: &str,
) -> StorageResult<bool> {
    let mut members = db.prepare(MEMBERS).map_err(error)?;
    let mut rows = members.query([root]).map_err(error)?;
    while let Some(row) = rows.next().map_err(error)? {
        if statistics::running(journal, &row.get::<_, String>(0).map_err(error)?)? {
            return Ok(true);
        }
    }
    Ok(false)
}

// Missing or stale statistics, bad times, an outstanding run, and pending
// cleanup are never positive evidence for an inactivity-based deletion.
type MemberVersion = (String, i64, String, String, Option<String>);

fn inactive_members(
    db: &Connection,
    journal: &Connection,
    entry: &Entry,
    before: i64,
) -> StorageResult<Option<Vec<MemberVersion>>> {
    let mut members = db.prepare(MEMBERS).map_err(error)?;
    let mut rows = members.query([&entry.id]).map_err(error)?;
    let mut latest = journal.prepare(
        "SELECT sequence,occurred_at,event_id FROM session_events WHERE session_id=? ORDER BY sequence DESC LIMIT 1"
    ).map_err(error)?;
    let mut evidence = Vec::new();
    while let Some(r) = rows.next().map_err(error)? {
        let id: String = r.get(0).map_err(error)?;
        let updated: Option<String> = r.get(1).map_err(error)?;
        let sequence: Option<i64> = r.get(2).map_err(error)?;
        let last: Option<String> = r.get(3).map_err(error)?;
        let project: Option<String> = r.get(4).map_err(error)?;
        let pending: bool = r.get(5).map_err(error)?;
        let (Some(updated), Some(sequence), Some(last)) = (updated, sequence, last) else {
            return Ok(None);
        };
        let old = |s: &str| s.parse::<i64>().is_ok_and(|ms| ms > 0 && ms < before);
        if pending || !old(&updated) || !old(&last) {
            return Ok(None);
        }
        let current = latest
            .query_row([&id], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                ))
            })
            .optional()
            .map_err(error)?;
        let Some((head, time, event)) = current else {
            return Ok(None);
        };
        if sequence != head || time != last || statistics::running(journal, &id)? {
            return Ok(None);
        }
        evidence.push((id, head, event, updated, project));
    }
    Ok((evidence.len() as i64 == entry.agents + 1).then_some(evidence))
}

pub(super) fn page(db: &Connection, journal: &Connection, input: List) -> StorageResult<Value> {
    if input.light {
        if input.filter == Filter::Inactive || matches!(input.sort, Sort::Largest | Sort::Smallest)
        {
            return Err("storage_scan_required".into());
        }
        statistics::light(db, journal)?;
    }
    let days = input.inactive_days.unwrap_or(DEFAULT_DAYS);
    let before = match input.filter {
        Filter::Old => cutoff(DEFAULT_DAYS)?,
        Filter::Inactive => cutoff(days)?,
        _ => i64::MAX,
    };
    let sql = format!("{ENTRIES} ORDER BY {}", input.sort.order());
    let mut query = db.prepare(&sql).map_err(error)?;
    let entries = query
        .query_map(
            params![
                input.query.trim(),
                input.filter == Filter::Archived,
                input.filter == Filter::Pending,
                input.filter == Filter::Inactive,
                input.session_id,
                before
            ],
            Entry::from_row,
        )
        .map_err(error)?;
    let mut total = 0usize;
    let mut private_bytes = 0i64;
    let mut page = Vec::with_capacity(PAGE_SIZE);
    let mut more = false;
    for row in entries {
        let mut entry = row.map_err(error)?;
        let evidence = if input.filter == Filter::Inactive {
            let Some(proof) = inactive_members(db, journal, &entry, before)? else {
                continue;
            };
            Some(proof)
        } else {
            None
        };
        total += 1;
        private_bytes = private_bytes
            .checked_add(entry.private_bytes)
            .ok_or("storage_size_overflow")?;
        if input
            .after
            .as_ref()
            .is_some_and(|after| !input.sort.follows(&entry, after))
        {
            continue;
        }
        if page.len() == PAGE_SIZE {
            more = true;
            continue;
        }
        if let Some(proof) = evidence {
            // Probe only the displayed page. If any root is ambiguous or
            // unreadable, keep the entry visible without a deletion preview.
            if let Ok(roots) = ownership::reviewed_roots(db, proof.iter().map(|m| m.0.as_str())) {
                entry.inactive_preview = Some(token(days, &entry, &(&proof, &roots))?);
            }
        } else if !entry.pending {
            entry.active = family_active(db, journal, &entry.id)?;
        }
        page.push(entry);
    }
    let next = page
        .last()
        .filter(|_| more)
        .map(|last| (input.sort.key(last), &last.id));
    Ok(json!({"items":page,"next":next,"total":total,"privateBytes":private_bytes}))
}

fn token(days: u32, entry: &Entry, proof: &impl Serialize) -> StorageResult<String> {
    let payload = serde_json::to_vec(&(days, entry, proof)).map_err(error)?;
    Ok(format!(
        "{days}.{}",
        achbit_kernel_tools::hash_bytes(&payload)
    ))
}

pub(super) fn preview_days(preview: &str) -> StorageResult<u32> {
    let (days, hash) = preview.split_once(".sha256:").ok_or(CHANGED)?;
    if hash.len() != 64 || !hash.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(CHANGED.into());
    }
    days.parse::<u32>()
        .ok()
        .filter(|days| (1..=3650).contains(days))
        .ok_or_else(|| CHANGED.into())
}

/// Called from the existing deletion stage under the Session owner fence, the
/// run admission lock and the catalog transaction, before recording any cleanup.
pub(super) fn verify(
    db: &Connection,
    journal: &Connection,
    root: &str,
    family: &HashSet<String>,
    preview: &str,
) -> StorageResult<ReviewedRoots> {
    let days = preview_days(preview)?;
    let before = cutoff(days)?;
    let entry = db
        .query_row(
            ENTRIES,
            params!["", false, false, true, root, before],
            Entry::from_row,
        )
        .optional()
        .map_err(error)?
        .ok_or(CHANGED)?;
    let proof = inactive_members(db, journal, &entry, before)?.ok_or(CHANGED)?;
    if proof.len() != family.len() || proof.iter().any(|member| !family.contains(&member.0)) {
        return Err(CHANGED.into());
    }
    let roots = ownership::reviewed_roots(db, proof.iter().map(|m| m.0.as_str()))?;
    if token(days, &entry, &(&proof, &roots))? != preview {
        return Err(CHANGED.into());
    }
    Ok(roots)
}
