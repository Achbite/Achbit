use super::*;
use std::collections::VecDeque;

// Shared only by clones of this journal. Rows can be edited through other
// connections or rolled back and reinserted at the same sequence. Compare
// the bytes borrowed from SQLite before reusing parsed boundaries and digest.
const MAX_SNAPSHOTS: usize = 8;
const MAX_BYTES: usize = 8 * 1024 * 1024;

struct Entry {
    session: String,
    purpose: String,
    snapshot: Arc<Snapshot>,
}

impl Entry {
    fn bytes(&self) -> usize {
        self.session.capacity()
            + self.purpose.capacity()
            + self.snapshot.raw.capacity()
            + self.snapshot.digest.capacity()
            + self.snapshot.elements.capacity() * size_of::<Range<usize>>()
    }
}

#[derive(Default)]
pub(in crate::local_agent_store) struct SnapshotCache(Mutex<VecDeque<Entry>>);

impl SnapshotCache {
    pub(in crate::local_agent_store) fn forget(&self, session: &str) {
        self.0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .retain(|entry| entry.session != session);
    }

    pub(super) fn lookup(
        &self,
        db: &Connection,
        session: &str,
        sequence: i64,
        purpose: &str,
    ) -> Result<Option<Arc<Snapshot>>> {
        let read = |e| sql_error("session_context_snapshot_read_failed")(e);
        let mut statement = db
            .prepare(
                "SELECT payload_json FROM session_events
             WHERE session_id=?1 AND sequence=?2 AND event_type='context.composed'",
            )
            .map_err(&read)?;
        let mut rows = statement.query(params![session, sequence]).map_err(&read)?;
        let row = rows.next().map_err(&read)?;
        let mut entries = self.0.lock().unwrap_or_else(|e| e.into_inner());
        let same_stream = |entry: &Entry| entry.session == session && entry.purpose == purpose;
        let prior = entries
            .iter()
            .position(|e| same_stream(e) && e.snapshot.sequence == sequence)
            .and_then(|index| entries.remove(index));
        let Some(row) = row else {
            return Ok(None);
        };
        let raw = row
            .get_ref(0)
            .and_then(|v| Ok(v.as_str()?))
            .map_err(&read)?;
        if let Some(entry) = prior {
            if entry.snapshot.raw == raw {
                let snapshot = Arc::clone(&entry.snapshot);
                entries.push_front(entry);
                return Ok(Some(snapshot));
            }
        }
        let snapshot = Arc::new(Snapshot::load(sequence, raw.to_owned(), purpose)?);
        // Scanning from the start of a long journal must not evict more
        // recent snapshots just before reaching them again.
        if entries
            .iter()
            .any(|e| same_stream(e) && e.snapshot.sequence > sequence)
        {
            return Ok(Some(snapshot));
        }
        let entry = Entry {
            session: session.to_owned(),
            purpose: purpose.to_owned(),
            snapshot: Arc::clone(&snapshot),
        };
        let bytes = entry.bytes();
        if bytes <= MAX_BYTES {
            let mut retained = entries.iter().map(Entry::bytes).sum::<usize>();
            while entries.len() >= MAX_SNAPSHOTS || retained + bytes > MAX_BYTES {
                retained -= entries
                    .pop_back()
                    .expect("entry fits in an empty cache")
                    .bytes();
            }
            entries.push_front(entry);
        }
        Ok(Some(snapshot))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn database() -> Connection {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(include_str!(
            "../../../../../contracts/agent-runtime/session.sql"
        ))
        .unwrap();
        db
    }

    fn insert(db: &Connection, session: &str, sequence: i64, purpose: &str, label: &str) {
        db.execute(
            "INSERT OR IGNORE INTO sessions VALUES (?1, 'Test', NULL, 'now')",
            [session],
        )
        .unwrap();
        let raw = json!({"purpose":purpose,"messages":[{"label":label}]}).to_string();
        db.execute("INSERT INTO session_events(session_id,sequence,event_id,event_type,payload_json,occurred_at)
            VALUES(?1,?2,?3,'context.composed',?4,'now')",
            params![session, sequence, format!("{session}-{sequence}"),raw]).unwrap();
    }

    #[test]
    fn context_storage_rechecks_rolled_back_and_reused_sequences() {
        let mut db = database();
        let cache = SnapshotCache::default();
        let tx = db.transaction().unwrap();
        insert(&tx, "one", 1, "agent", "a");
        let rolled_back = cache.lookup(&tx, "one", 1, "agent").unwrap().unwrap();
        tx.rollback().unwrap();
        insert(&db, "one", 1, "agent", "b");
        let live = cache.lookup(&db, "one", 1, "agent").unwrap().unwrap();
        assert_ne!(rolled_back.digest, live.digest);
        let hit = cache.lookup(&db, "one", 1, "agent").unwrap().unwrap();
        assert!(Arc::ptr_eq(&live, &hit));
        insert(&db, "two", 1, "agent", "b");
        insert(&db, "one", 2, "approvalReview", "b");
        let other = cache.lookup(&db, "two", 1, "agent").unwrap().unwrap();
        assert!(!Arc::ptr_eq(&live, &other));
        cache
            .lookup(&db, "one", 2, "approvalReview")
            .unwrap()
            .unwrap();
        assert!(cache.lookup(&db, "one", 1, "approvalReview").is_err());
        assert!(Arc::ptr_eq(
            &live,
            &cache.lookup(&db, "one", 1, "agent").unwrap().unwrap()
        ));
        cache.forget("one");
        assert!(!Arc::ptr_eq(
            &live,
            &cache.lookup(&db, "one", 1, "agent").unwrap().unwrap()
        ));
        assert!(Arc::ptr_eq(
            &other,
            &cache.lookup(&db, "two", 1, "agent").unwrap().unwrap()
        ));
        db.execute("DELETE FROM sessions WHERE session_id='one'", [])
            .unwrap();
        assert!(cache.lookup(&db, "one", 1, "agent").unwrap().is_none());
    }

    #[test]
    fn context_storage_bounds_retention_without_rejecting_large_snapshots() {
        let db = database();
        let cache = SnapshotCache::default();
        for n in 0..=MAX_SNAPSHOTS {
            let id = format!("small-{n}");
            insert(&db, &id, 1, "agent", "hello");
            cache.lookup(&db, &id, 1, "agent").unwrap().unwrap();
        }
        {
            let entries = cache.0.lock().unwrap();
            assert_eq!(entries.len(), MAX_SNAPSHOTS);
            assert!(entries.iter().all(|e| e.session != "small-0"));
        }
        for name in ["first", "second"] {
            insert(&db, name, 1, "agent", &"x".repeat(MAX_BYTES / 2));
            cache.lookup(&db, name, 1, "agent").unwrap().unwrap();
        }
        {
            let entries = cache.0.lock().unwrap();
            assert_eq!(entries.len(), 1);
            assert_eq!(entries[0].session, "second");
        }
        insert(&db, "large", 1, "agent", &"z".repeat(MAX_BYTES));
        let large = cache.lookup(&db, "large", 1, "agent").unwrap().unwrap();
        assert!(large.raw.len() > MAX_BYTES);
        assert_eq!(Arc::strong_count(&large), 1);
        assert_eq!(cache.0.lock().unwrap()[0].session, "second");
    }

    #[test]
    fn context_storage_scanning_older_pages_keeps_recent_snapshots() {
        let db = database();
        let cache = SnapshotCache::default();
        let last = (MAX_SNAPSHOTS * 2) as i64;
        for sequence in 1..=last {
            insert(&db, "one", sequence, "agent", "same");
        }
        let read = |sequence| {
            cache
                .lookup(&db, "one", sequence, "agent")
                .unwrap()
                .unwrap()
        };
        let previous = read(last - 1);
        let newest = read(last);
        for sequence in 1..last - 1 {
            assert_eq!(read(sequence).sequence, sequence);
        }
        assert!(Arc::ptr_eq(&newest, &read(last)));
        assert!(Arc::ptr_eq(&previous, &read(last - 1)));
        cache.forget("one");
        assert!(cache.0.lock().unwrap().is_empty());
    }
}
