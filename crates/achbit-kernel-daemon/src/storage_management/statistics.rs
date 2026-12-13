use super::inventory::Inventory;
use super::*;

// Each session has a single loop. Use the most recent transition and avoid
// rescanning every historical run while scrolling through an old chat list.
pub(super) fn running(journal: &Connection, id: &str) -> StorageResult<bool> {
    journal
        .prepare(
            "SELECT EXISTS(SELECT 1 FROM session_events s
        WHERE s.session_id=?1 AND s.event_type='run.started' AND s.sequence=(
            SELECT sequence FROM session_events WHERE session_id=?1
            AND event_type IN ('run.started','run.settled') ORDER BY sequence DESC LIMIT 1))",
        )
        .map_err(error)?
        .query_row([id], |row| row.get(0))
        .map_err(error)
}

struct Summary {
    id: String,
    head: i64,
    last: String,
    owner: Option<String>,
    runs: i64,
    messages: i64,
    private: i64,
    shared: i64,
}

fn assigned_members(db: &Connection) -> StorageResult<HashMap<String, String>> {
    let mut assigned = HashMap::<String, String>::new();
    if db.query_row("SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE name='collab_attempts' AND type='table')",
        [],|r|r.get::<_,bool>(0)).map_err(error)? {
        let mut q = db
            .prepare(
                "SELECT a.data->>'$.provisionedSessionId',t.data->>'$.ownerSessionId'
            FROM collab_attempts a JOIN collab_tasks t ON t.project=a.project AND t.id=a.task
            WHERE json_type(a.data,'$.provisionedSessionId')='text'
            AND json_type(t.data,'$.ownerSessionId')='text'
            AND a.data->>'$.provisionedSessionId' != t.data->>'$.ownerSessionId'",
            )
            .map_err(error)?;
        for row in q
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
            .map_err(error)?
        {
            let (id, owner) = row.map_err(error)?;
            assigned.insert(id, owner);
        }
    }
    Ok(assigned)
}

fn heads(journal: &Connection) -> StorageResult<rusqlite::Statement<'_>> {
    journal
        .prepare(
            "SELECT sequence,occurred_at,
            (SELECT json_extract(payload_json,'$.agentContext.ownerSessionId') FROM session_events
            WHERE session_id=?1 AND sequence=1 AND event_type='session.created')
        FROM session_events WHERE session_id=?1 ORDER BY sequence DESC LIMIT 1",
        )
        .map_err(error)
}

/// This request owns a new, read-only catalog connection. A temporary, in-memory
/// table shadows its disk statistics only for this request. Never write zero
/// byte estimates to the last measured snapshot. No filesystem walk, usage
/// aggregation, message scan or session projection materialization is needed.
pub(super) fn light(db: &Connection, journal: &Connection) -> StorageResult<()> {
    let mut assigned = assigned_members(db)?;
    let mut latest = heads(journal)?;
    db.execute_batch(
        "PRAGMA temp_store=MEMORY;
        CREATE TEMP TABLE storage_session_stats(
           session_id TEXT PRIMARY KEY,through_sequence INTEGER,last_event TEXT,owner_id TEXT,
           private_bytes INTEGER DEFAULT 0,shared_bytes INTEGER DEFAULT 0);
        CREATE INDEX temp.light_owner_idx ON storage_session_stats(owner_id);",
    )
    .map_err(error)?;
    let mut write = db.prepare("INSERT INTO temp.storage_session_stats(session_id,through_sequence,last_event,owner_id) VALUES(?,?,?,?)")
        .map_err(error)?;
    let mut sessions = db
        .prepare("SELECT session_id FROM session_catalog")
        .map_err(error)?;
    for row in sessions
        .query_map([], |r| r.get::<_, String>(0))
        .map_err(error)?
    {
        let id = row.map_err(error)?;
        let head = latest
            .query_row([&id], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, Option<String>>(2)?,
                ))
            })
            .optional()
            .map_err(error)?;
        if let Some((head, last, owner)) = head {
            write
                .execute(params![
                    id,
                    head,
                    last,
                    owner.or_else(|| assigned.remove(&id))
                ])
                .map_err(error)?;
        }
    }
    Ok(())
}

pub(super) fn light_overview(db: &Connection, journal: &Connection) -> StorageResult<Value> {
    light(db, journal)?;
    db.query_row(
        "SELECT count(*),count(b.session_id),count(a.session_id),
        (SELECT count(DISTINCT root_session_id) FROM session_family_cleanup)
        FROM temp.storage_session_stats s
        LEFT JOIN session_archives a USING(session_id)
        LEFT JOIN session_branches b USING(session_id)
        WHERE s.owner_id IS NULL",
        [],
        |r| {
            Ok(json!({
                "sessions":r.get::<_,i64>(0)?, "branches":r.get::<_,i64>(1)?,
                "archived":r.get::<_,i64>(2)?, "pending":r.get::<_,i64>(3)?
            }))
        },
    )
    .map_err(error)
}

// Never hold a write transaction over the filesystem walk or journal reads.
// A revision replaces active messages via the history index. It does not make
// the corresponding billed runs or their original failures disappear.
pub(super) fn update(
    _catalog: &FsPath,
    db: &mut Connection,
    journal: &Connection,
    inventory: &Inventory,
) -> StorageResult<()> {
    let mut sources = {
        let mut q=db.prepare("SELECT c.session_id,coalesce(s.through_sequence,0),coalesce(s.runs,0),
                coalesce(s.messages,0),coalesce(s.private_bytes,0),coalesce(s.shared_bytes,0),s.owner_id
            FROM session_catalog c LEFT JOIN storage_session_stats s USING(session_id)").map_err(error)?;
        let rows = q
            .query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, i64>(2)?,
                    r.get::<_, i64>(3)?,
                    r.get::<_, i64>(4)?,
                    r.get::<_, i64>(5)?,
                    r.get::<_, Option<String>>(6)?,
                ))
            })
            .map_err(error)?;
        rows.collect::<Result<Vec<_>, _>>().map_err(error)?
    };
    let mut assigned = assigned_members(db)?;
    let mut latest = heads(journal)?;
    // Existing journals may still be waiting for the background index bootstrap.
    // Keep the last local count until that projection becomes readable.
    let mut indexed = crate::history::ready(journal)
        .map_err(error)?
        .then(|| journal.prepare("SELECT count(*) FROM history_locations WHERE session_id=?1"))
        .transpose()
        .map_err(error)?;
    let mut delta = journal
        .prepare(
            "SELECT count(*) FROM session_events
        WHERE session_id=?1 AND sequence>?2 AND sequence<=?3 AND event_type='run.started'",
        )
        .map_err(error)?;
    let mut changes = Vec::new();
    for (id, through, count, old_messages, old_private, old_shared, old_owner) in sources.drain(..)
    {
        let Some((head, last, owner)) = latest
            .query_row([&id], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, Option<String>>(2)?,
                ))
            })
            .optional()
            .map_err(error)?
        else {
            // A deletion can have committed the journal before the final catalog receipt.
            continue;
        };
        let messages = if let Some(q) = &mut indexed {
            q.query_row([&id], |r| r.get::<_, i64>(0)).map_err(error)?
        } else {
            old_messages
        };
        let owner = owner.or_else(|| assigned.remove(&id));
        let (private, shared) = inventory.owners.get(&id).copied().unwrap_or_default();
        let private = i64::try_from(private).map_err(error)?;
        let shared = i64::try_from(shared).map_err(error)?;
        if through == head
            && (old_messages, old_private, old_shared, &old_owner)
                == (messages, private, shared, &owner)
        {
            continue;
        }
        let (start, mut runs) = if through <= head {
            (through, count)
        } else {
            (0, 0)
        };
        for offset in (start..head).step_by(2048) {
            runs += delta
                .query_row(params![id, offset, head.min(offset + 2048)], |r| {
                    r.get::<_, i64>(0)
                })
                .map_err(error)?;
        }
        changes.push(Summary {
            id,
            head,
            last,
            owner,
            runs,
            messages,
            private,
            shared,
        });
    }
    for batch in changes.chunks(64) {
        let tx = db.transaction().map_err(error)?;
        {
            let mut write=tx.prepare("INSERT INTO storage_session_stats
                SELECT session_id,?2,?3,?4,?5,?6,?7,?8 FROM session_catalog WHERE session_id=?1
                ON CONFLICT(session_id) DO UPDATE SET through_sequence=excluded.through_sequence,
                    last_event=excluded.last_event,owner_id=excluded.owner_id,messages=excluded.messages,
                    runs=excluded.runs,private_bytes=excluded.private_bytes,shared_bytes=excluded.shared_bytes").map_err(error)?;
            for s in batch {
                write
                    .execute(params![
                        s.id, s.head, s.last, s.owner, s.messages, s.runs, s.private, s.shared
                    ])
                    .map_err(error)?;
            }
        }
        tx.commit().map_err(error)?;
    }
    Ok(())
}

pub(super) fn message_totals(journal: &Connection) -> StorageResult<(i64, i64)> {
    // Report one pending index build. Clients already flag partial counts.
    if !crate::history::ready(journal).map_err(error)? {
        return Ok((0, 1));
    }
    journal
        .query_row(
            "SELECT count(DISTINCT origin),
        (SELECT count(*) FROM history_cursor WHERE through_sequence<latest) FROM history_locations",
            [],
            |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)),
        )
        .map_err(error)
}

pub(super) fn refresh(
    storage: &Storage,
    db: &mut Connection,
    inventory: &Inventory,
) -> StorageResult<Value> {
    let journal = readonly(&storage.journal)?;
    update(&storage.catalog, db, &journal, inventory)?;
    let mut summary = db
        .query_row(
            "SELECT
        count(*) FILTER (WHERE s.owner_id IS NULL AND b.session_id IS NULL),
        count(b.session_id),count(s.owner_id),coalesce(sum(runs),0),count(a.session_id),
        (SELECT count(DISTINCT root_session_id) FROM session_family_cleanup)
        FROM storage_session_stats s LEFT JOIN session_archives a USING(session_id)
        LEFT JOIN session_branches b USING(session_id)",
            [],
            |r| {
                Ok(json!({
                    "main":r.get::<_,i64>(0)?,"branches":r.get::<_,i64>(1)?,
                    "agents":r.get::<_,i64>(2)?,"runs":r.get::<_,i64>(3)?,
                    "archived":r.get::<_,i64>(4)?,"pending":r.get::<_,i64>(5)?
                }))
            },
        )
        .map_err(error)?;
    let (messages, pending) = message_totals(&journal)?;
    summary["messages"] = json!(messages);
    summary["indexing"] = json!(pending);
    let usage = readonly(&storage.usage)?;
    summary["usage"] = usage
        .query_row(
            "SELECT count(*),count(record->>'$.inputTokens'),
        sum(record->>'$.inputTokens'),sum(record->>'$.outputTokens') FROM provider_usage",
            [],
            |r| {
                Ok(
                    json!({"calls":r.get::<_,i64>(0)?,"reported":r.get::<_,i64>(1)?,
            "input":r.get::<_,Option<i64>>(2)?,"output":r.get::<_,Option<i64>>(3)?}),
                )
            },
        )
        .map_err(error)?;
    Ok(summary)
}

pub(super) use super::listing::page;
