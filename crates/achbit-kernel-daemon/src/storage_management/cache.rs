//! Reclaim only reproducible package caches. Never sweep the shared cache
//! root, Cargo configuration, signed helpers or the rate-limiter lock.
use super::*;
use crate::session_deletion::private_root::{access, Action};
use std::collections::BTreeMap;

const PACKAGES: [&str; 3] = ["npm", "pip", "yarn"];
#[derive(Default)]
pub(super) struct Plan {
    live: BTreeMap<String, String>,
    pub(super) pending: BTreeMap<String, String>,
}

impl Plan {
    pub(super) fn contains(&self, path: &FsPath) -> bool {
        path.file_name()
            .and_then(|x| x.to_str())
            .is_some_and(|name| self.live.contains_key(name) || self.pending.contains_key(name))
    }
    pub(super) fn token(&self) -> String {
        let bytes = serde_json::to_vec(&(&self.live, &self.pending)).expect("String cache keys");
        achbit_kernel_tools::hash_bytes(&bytes)
    }
}

// A previous release may have left similarly named directories. We do not
// infer ownership from the name. Only a successful creation permits cleanup.
pub(crate) fn register_caches(runtime: &FsPath, shell: &FsPath) -> StorageResult<()> {
    let catalog = runtime.join("catalog.sqlite3");
    if !catalog.is_file() {
        return Ok(());
    }
    let db = catalog_connection(&catalog)?;
    register(&db, shell)
}

fn register(db: &Connection, shell: &FsPath) -> StorageResult<()> {
    static ADMISSION: Mutex<()> = Mutex::new(());
    let _admission = ADMISSION.lock().map_err(error)?;
    let root = shell.parent().ok_or("storage_cache_path_invalid")?;
    for package in PACKAGES {
        let path = shell.join(package);
        if access(root, &path, Action::Identify)
            .map_err(error)?
            .is_some()
        {
            continue;
        }
        db.execute(
            "INSERT INTO storage_cache_roots(package,file_key) VALUES(?,NULL)
            ON CONFLICT(package) DO UPDATE SET file_key=NULL",
            [package],
        )
        .map_err(error)?;
        match fs::create_dir(&path) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e.to_string()),
        }
        let id = access(root, &path, Action::Identify)
            .map_err(error)?
            .ok_or("storage_cache_creation_interrupted")?;
        db.execute(
            "UPDATE storage_cache_roots SET file_key=? WHERE package=? AND file_key IS NULL",
            params![id, package],
        )
        .map_err(error)?;
    }
    Ok(())
}

pub(super) fn plan(root: &FsPath, db: &Connection) -> StorageResult<Plan> {
    let mut result = Plan::default();
    let shell = root.join("agent-shell");
    for package in PACKAGES {
        let recorded = db
            .query_row(
                "SELECT file_key FROM storage_cache_roots WHERE package=?",
                [package],
                |r| r.get::<_, Option<String>>(0),
            )
            .optional()
            .map_err(error)?
            .flatten();
        if let Some(recorded) = recorded {
            let path = shell.join(package);
            if let Ok(Some(key)) = access(root, &path, Action::Verify(&recorded)) {
                result.live.insert(package.to_owned(), key);
            }
        }
    }
    let mut query = db
        .prepare("SELECT name,file_key FROM storage_cache_cleanup")
        .map_err(error)?;
    for row in query
        .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
        .map_err(error)?
    {
        let (name, key) = row.map_err(error)?;
        if !name
            .strip_prefix(".achbit-clean-")
            .is_some_and(|refno| refno.len() == 32 && refno.bytes().all(|n| n.is_ascii_hexdigit()))
        {
            return Err("storage_cache_receipt_invalid".to_owned());
        }
        result.pending.insert(name, key);
    }
    Ok(result)
}

fn release(db: &Connection, root: &FsPath, name: &str, key: &str) -> StorageResult<()> {
    let detached = root.join("agent-shell").join(name);
    access(root, &detached, Action::Remove(Some(key)))
        .map_err(|e| format!("{}: {e}", detached.display()))?;
    db.execute(
        "DELETE FROM storage_cache_cleanup WHERE name=? AND file_key=?",
        params![name, key],
    )
    .map_err(error)?;
    Ok(())
}

fn detach(root: &FsPath, live: &FsPath, detached: &FsPath, key: &str) -> StorageResult<()> {
    if access(root, live, Action::Identify)
        .map_err(error)?
        .as_deref()
        != Some(key)
        || access(root, detached, Action::Identify)
            .map_err(error)?
            .is_some()
    {
        return Err("storage_cache_preview_changed".into());
    }
    fs::rename(live, detached).map_err(error)?;
    Ok(())
}

pub(super) fn clear(storage: &Storage, preview: &str) -> StorageResult<Value> {
    let root = &storage.dirs.cache_dir;
    let db = catalog_connection(&storage.catalog)?;
    let plan = plan(root, &db)?;
    if plan.token() != preview {
        return Err("storage_cache_preview_changed".into());
    }
    let shell = root.join("agent-shell");
    let kernel = &storage.state.local_agent.kernel;
    let mut released = 0;
    for (name, key) in plan.pending {
        release(&db, root, &name, &key)?;
        released += 1;
    }
    for (name, key) in plan.live {
        let leaf = shell.join(&name);
        let id = crate::new_runtime_ref("cache")?;
        let pending = format!(".achbit-clean-{}", &id["cache:".len()..]);
        let detached = shell.join(&pending);
        // Never remove user-bound workspaces. Fence new bindings through the
        // atomic rotation under the same lock used by project registration.
        let gui = storage.state.gui.lock().map_err(error)?;
        let target = fs::canonicalize(&leaf).map_err(error)?;
        gui.conversation_catalog.external_directory_references(
            &HashSet::new(),
            &[target],
            &storage.state.local_agent.journal,
        )?;
        db.execute(
            "INSERT INTO storage_cache_cleanup VALUES(?,?,?,?)",
            params![pending, name, key, detached.to_string_lossy()],
        )
        .map_err(error)?;
        let rotation = kernel.while_cache_idle(|| detach(root, &leaf, &detached, &key));
        drop(gui);
        if let Err(e) = rotation {
            db.execute("DELETE FROM storage_cache_cleanup WHERE name=?", [pending])
                .map_err(error)?;
            return Err(e);
        }
        release(&db, root, &pending, &key)?;
        released += 1;
    }
    Ok(json!({"released":released}))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn cache_preview_pins_generation_and_retry_only_releases_quarantine() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let dir = root.join("agent-shell");
        let live = dir.join("pip");
        for leaf in [
            &dir.join("npm"),
            &dir.join("yarn"),
            &dir.join("cargo"),
            &dir.join("unowned"),
        ] {
            fs::create_dir_all(leaf).unwrap();
        }
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(SCHEMA).unwrap();
        register(&db, &dir).unwrap();
        let first = plan(root, &db).unwrap();
        assert_eq!(first.live.len(), 1);
        let key = &first.live["pip"];
        fs::rename(&live, dir.join("old")).unwrap();
        fs::create_dir(&live).unwrap();
        let detached = dir.join(".achbit-clean-aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa");
        assert!(detach(root, &live, &detached, key).is_err());
        assert_ne!(first.token(), plan(root, &db).unwrap().token());
        assert!(plan(root, &db).unwrap().live.is_empty());
        fs::rename(&live, dir.join("replacement")).unwrap();
        register(&db, &dir).unwrap();
        let name = detached.file_name().unwrap().to_str().unwrap();
        let key = plan(root, &db).unwrap().live["pip"].clone();
        db.execute(
            "INSERT INTO storage_cache_cleanup VALUES(?,'pip',?,?)",
            params![name, key, detached.to_string_lossy()],
        )
        .unwrap();
        db.execute_batch(crate::session_deletion::SCHEMA).unwrap();
        assert!(crate::session_deletion::pending_paths(&db)
            .unwrap()
            .contains(&detached));
        detach(root, &live, &detached, &key).unwrap();
        fs::create_dir(&live).unwrap();
        fs::write(live.join("fresh"), b"keep").unwrap();
        let interrupted = plan(root, &db).unwrap();
        release(&db, root, name, &interrupted.pending[name]).unwrap();
        assert!(
            live.join("fresh").exists()
                && dir.join("cargo").exists()
                && dir.join("unowned").exists()
        );
        assert!(plan(root, &db).unwrap().pending.is_empty());
    }
}
