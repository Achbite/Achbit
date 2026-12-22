//! Review one Session's immutable Provider timelines at a time. No client
//! paths, unclaimed directories, live attempts or failed exchanges.
use super::*;
use crate::local_agent_kernel::output_directory_key;
use crate::session_deletion::private_root::{access, Action};
use achbit_kernel_runtime::execution_archive::history::HistoricalTimeline;
use std::collections::BTreeMap;

#[derive(Default)]
struct Plan {
    root: PathBuf,
    key: String,
    items: BTreeMap<PathBuf, HistoricalTimeline>,
}

impl Plan {
    fn token(&self) -> String {
        let files: Vec<_> = self
            .items
            .iter()
            .map(|(path, a)| (path, a.bytes, a.modified, a.file_id, &a.identity))
            .collect();
        achbit_kernel_tools::hash_bytes(
            &serde_json::to_vec(&(&self.key, files)).expect("UTF-8 Provider paths"),
        )
    }

    fn verify(&self, runtime: &FsPath, dir: &FsPath) -> std::io::Result<()> {
        access(runtime, &self.root, Action::Verify(&self.key))?
            .ok_or_else(|| std::io::Error::other("storage_archive_changed"))?;
        let mut path = self.root.clone();
        for part in dir
            .strip_prefix(&self.root)
            .map_err(std::io::Error::other)?
        {
            path.push(part);
            let meta = fs::symlink_metadata(&path)?;
            if !meta.is_dir() || inventory::linked(&meta) {
                return Err(std::io::Error::other("storage_archive_changed"));
            }
        }
        Ok(())
    }

    fn candidate(
        &mut self,
        dir: PathBuf,
        session: &str,
        settled: &HashSet<String>,
    ) -> StorageResult<()> {
        let Some(timeline) = HistoricalTimeline::inspect(&dir).map_err(error)? else {
            return Ok(());
        };
        let identity = &timeline.identity;
        if identity["sessionId"] != session
            || !identity["runId"]
                .as_str()
                .is_some_and(|r| settled.contains(r))
        {
            return Ok(());
        }
        let Some(request) = identity["requestId"].as_str() else {
            return Ok(());
        };
        let mut expected = self
            .root
            .join(format!("provider-{}", output_directory_key(request)));
        if let Some(attempt) = identity["providerAttemptId"].as_str() {
            expected.push(format!("attempt-{}", output_directory_key(attempt)));
        }
        if dir == expected {
            self.items.insert(dir, timeline);
        }
        Ok(())
    }
}

fn directories(root: &FsPath, prefix: &str) -> StorageResult<Vec<PathBuf>> {
    let mut dirs = Vec::new();
    for item in fs::read_dir(root).map_err(error)? {
        let item = item.map_err(error)?;
        if item
            .file_name()
            .to_str()
            .is_some_and(|s| s.starts_with(prefix))
        {
            let meta = fs::symlink_metadata(item.path()).map_err(error)?;
            if meta.is_dir() && !inventory::linked(&meta) {
                dirs.push(item.path());
            }
        }
    }
    Ok(dirs)
}

fn plan(
    runtime: &FsPath,
    catalog: &Connection,
    journal: &Connection,
    session: &str,
) -> StorageResult<Plan> {
    let root = runtime
        .join("tool-record.outputs")
        .join(output_directory_key(session));
    let Some(key) = access(runtime, &root, Action::Identify).map_err(error)? else {
        return Ok(Plan::default());
    };
    verify_private_root(catalog, session, &root, Some(&key))?;
    if statistics::running(journal, session)? {
        return Ok(Plan::default());
    }
    let settled = {
        let mut q = journal
            .prepare(
                "SELECT run_id FROM session_events WHERE session_id=?1
             AND event_type='run.settled' AND run_id IS NOT NULL",
            )
            .map_err(error)?;
        let rows = q
            .query_map([session], |r| r.get::<_, String>(0))
            .map_err(error)?;
        rows.collect::<rusqlite::Result<HashSet<_>>>()
            .map_err(error)?
    };
    let mut reviewed = Plan {
        root,
        key,
        ..Plan::default()
    };
    for request in directories(&reviewed.root, "provider-sha256-")? {
        for attempt in directories(&request, "attempt-sha256-")? {
            reviewed.candidate(attempt, session, &settled)?;
        }
        reviewed.candidate(request, session, &settled)?;
    }
    Ok(reviewed)
}

fn sessions(db: &Connection) -> StorageResult<Vec<(String, String)>> {
    let mut q = db
        .prepare(
            "SELECT session_id,title FROM session_catalog c
        WHERE NOT EXISTS (SELECT 1 FROM session_family_cleanup f WHERE f.session_id=c.session_id)
        ORDER BY updated_at DESC,session_id",
        )
        .map_err(error)?;
    let rows = q
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
        .map_err(error)?;
    rows.collect::<rusqlite::Result<_>>().map_err(error)
}

pub(super) fn inspect(storage: &Storage) -> StorageResult<Value> {
    let db = readonly(&storage.catalog)?;
    let journal = readonly(&storage.journal)?;
    let runtime = storage
        .catalog
        .parent()
        .ok_or("storage_runtime_unavailable")?;
    let mut groups = Vec::new();
    let mut errors = Vec::new();
    for (session, title) in sessions(&db)? {
        match plan(runtime, &db, &journal, &session) {
            Ok(p) if !p.items.is_empty() => groups.push(
                json!({"sessionId":session,"title":title,"count":p.items.len(),
                "bytes":p.items.values().map(|a|a.bytes).sum::<u64>(),"preview":p.token()}),
            ),
            Ok(_) => (),
            Err(message) => errors.push(message),
        }
    }
    Ok(json!({"groups":groups,"errors":errors}))
}

pub(super) fn compress(storage: &Storage, session: &str, preview: &str) -> StorageResult<Value> {
    ensure_idle(storage)?;
    let db = readonly(&storage.catalog)?;
    let journal = readonly(&storage.journal)?;
    let runtime = storage
        .catalog
        .parent()
        .ok_or("storage_runtime_unavailable")?;
    let check_session = || {
        if session_eligible(&db, session)? {
            Ok(())
        } else {
            Err(String::from("storage_preview_changed"))
        }
    };
    check_session()?;
    let reviewed = plan(runtime, &db, &journal, session)?;
    if reviewed.items.is_empty() || reviewed.token() != preview {
        return Err("storage_preview_changed".into());
    }
    Ok(compress_plan(runtime, reviewed, || {
        ensure_idle(storage)?;
        check_session()
    }))
}

fn compress_plan(
    runtime: &FsPath,
    reviewed: Plan,
    mut recheck: impl FnMut() -> StorageResult<()>,
) -> Value {
    let mut count = 0;
    let mut saved = 0;
    let mut skipped = 0;
    let mut failure = None;
    for (index, (dir, timeline)) in reviewed.items.iter().enumerate() {
        if index % 16 == 0 {
            if let Err(reason) = recheck() {
                failure = Some(reason);
                break;
            }
        }
        match timeline.compress(dir, || reviewed.verify(runtime, dir)) {
            Ok(0) => skipped += 1,
            Ok(bytes) => {
                saved += bytes;
                count += 1;
            }
            Err(e) => {
                failure = Some(error(e));
                break;
            }
        }
    }
    json!({"count":count,"skipped":skipped,"releasedBytes":saved,"error":failure})
}

#[cfg(test)]
mod tests {
    use super::*;
    use achbit_kernel_runtime::execution_archive::ExecutionArchive;
    #[test]
    fn storage_maintenance_returns_progress_on_catalog_recheck_error() {
        let runtime = tempfile::tempdir().unwrap();
        let session = "session:fixture";
        let root = runtime
            .path()
            .join("tool-record.outputs")
            .join(output_directory_key(session));
        fs::create_dir_all(&root).unwrap();
        let key = access(runtime.path(), &root, Action::Identify)
            .unwrap()
            .unwrap();
        let mut reviewed = Plan {
            root,
            key,
            ..Plan::default()
        };
        let settled = HashSet::from(["run:1".into()]);
        for i in 0..17 {
            let request = format!("req:{i}");
            let dir = reviewed
                .root
                .join(format!("provider-{}", output_directory_key(&request)));
            let mut out = ExecutionArchive::open(
                Some(&dir),
                json!({"sessionId":session,"requestId":request,"runId":"run:1"}),
            )
            .unwrap();
            out.finish("completed", json!({})).unwrap();
            drop(out);
            reviewed.candidate(dir, session, &settled).unwrap();
        }
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(
            "CREATE TABLE session_catalog(session_id TEXT PRIMARY KEY);
            CREATE TABLE session_family_cleanup(session_id TEXT PRIMARY KEY);
            INSERT INTO session_catalog VALUES ('session:fixture');",
        )
        .unwrap();
        let mut checks = 0;
        let result = compress_plan(runtime.path(), reviewed, || {
            checks += 1;
            if checks == 2 {
                db.execute_batch("DROP TABLE session_catalog").unwrap();
            }
            assert!(session_eligible(&db, session)?);
            Ok(())
        });
        assert_eq!(
            result["count"].as_u64().unwrap() + result["skipped"].as_u64().unwrap(),
            16
        );
        assert!(result["error"]
            .as_str()
            .unwrap()
            .contains("session_catalog"));
    }

    #[test]
    fn storage_maintenance_scopes_archives_to_closed_owned_requests() {
        let root = tempfile::tempdir().unwrap();
        let session = "session:fixture";
        let mut p = Plan {
            root: root.path().into(),
            ..Plan::default()
        };
        let directory = root
            .path()
            .join(format!("provider-{}", output_directory_key("req:1")));
        let mut out = ExecutionArchive::open(
            Some(&directory),
            json!({"sessionId":session,"requestId":"req:1","runId":"run:1"}),
        )
        .unwrap();
        out.finish("completed", json!({})).unwrap();
        drop(out);
        let settled = HashSet::from(["run:1".into()]);
        p.candidate(directory.clone(), "session:other", &settled)
            .unwrap();
        p.candidate(directory.clone(), session, &HashSet::new())
            .unwrap();
        assert!(p.items.is_empty());
        p.candidate(directory.clone(), session, &settled).unwrap();
        assert_eq!(p.items.len(), 1);
        let token = p.token();
        p.items.clear();
        assert_ne!(token, p.token());
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&directory, root.path().join("provider-sha256-alias"))
                .unwrap();
            assert_eq!(
                directories(root.path(), "provider-sha256-").unwrap(),
                [directory]
            );
        }
    }
}
