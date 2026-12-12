use super::*;
use std::sync::{Arc, LazyLock, Mutex, Weak};
use tokio::sync::{Mutex as AsyncMutex, OwnedMutexGuard};

type RegistrationLocks = Mutex<std::collections::HashMap<PathBuf, Weak<AsyncMutex<()>>>>;
static OPERATIONS: LazyLock<RegistrationLocks> = LazyLock::new(Mutex::default);

/// Includes account commands' asynchronous use of the registration after the catalog read.
pub(super) async fn operation(data: &FsPath, key: &str) -> R<OwnedMutexGuard<()>> {
    let lock = {
        let mut locks = OPERATIONS
            .lock()
            .map_err(|_| Failure("Registration lock failed".into()))?;
        locks.retain(|_, v| v.strong_count() > 0);
        let slot = locks
            .entry(crate::external_agent::account_home_path(data, key))
            .or_default();
        slot.upgrade().unwrap_or_else(|| {
            let lock = Arc::new(AsyncMutex::new(()));
            *slot = Arc::downgrade(&lock);
            lock
        })
    };
    Ok(lock.lock_owned().await)
}

pub(super) fn prepare(db: &Connection, cmd: &Value, confirm: bool) -> R<Value> {
    let key = id(cmd, "id")?;
    if key == "native" {
        return fail("Achbit Runtime is built in");
    }
    let token = if confirm {
        Some(id(cmd, "instanceId")?)
    } else {
        opt(cmd, "instanceId")
    };
    let Some(entry) = read_json(db, "SELECT data FROM collab_registry WHERE id=?", [key])? else {
        if confirm {
            return Ok(json!({"status":"removed","references":[]}));
        }
        return fail("Unknown registration");
    };
    if entry["kind"] == "native" {
        return fail("Achbit Runtime is built in");
    }
    entities::revision(cmd, Some(&entry))?;
    // New rows always have a Host-generated incarnation. Existing installations retain
    // their legacy vendor-session namespaces until their registration is removed.
    let instance = opt(&entry, "instanceId").unwrap_or("legacy");
    if token.is_some_and(|t| t != instance) {
        return fail("Registration changed; reload current values");
    }
    let mut references = json_rows(
        db,
        concat!(
            include_str!("attempt_lifetime.sql"),
            include_str!("registration_references.sql")
        ),
        [key],
    )?;
    for reference in references.iter_mut().filter(|r| r["kind"] == "member") {
        // Match member.history's session-of-root check for legacy and current teams.
        let project = id(reference, "projectId")?;
        if let Some(root) = team::root_for_member(db, project, member_id(reference)?)? {
            if let Some(session) = read_json(db,
                "SELECT json_object('id',s.session_id,'name',s.title) FROM collab_members m
                 JOIN collab_session_identity s ON s.project_id=m.project AND s.session_id=m.session WHERE m.project=? AND m.id=?",
                params![project,root])? {
                reference["sessionId"] = session["id"].clone();
                reference["sessionName"] = session["name"].clone();
            }
        }
    }
    let status = if !references.is_empty() {
        "blocked"
    } else if confirm {
        db.execute(
            "UPDATE collab_registry SET data=json_set(data,'$.pendingRemoval',json('true'),
            '$.cleanupId',coalesce(data->>'$.cleanupId',lower(hex(randomblob(16))))) WHERE id=?",
            [key],
        )?;
        let storage = crate::external_agent::registration_storage_key(&entry).map_err(Failure)?;
        return Ok(json!({"status":"pending","storageKey":storage,"kind":entry["kind"]}));
    } else {
        "ready"
    };
    Ok(json!({"status":status,"instanceId":instance,"references":references}))
}

fn plain_directory(path: &FsPath) -> R<bool> {
    match std::fs::symlink_metadata(path) {
        Ok(meta) => {
            #[cfg(windows)]
            {
                use std::os::windows::fs::MetadataExt;
                use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;
                if meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
                    return fail("Registration cleanup path is a reparse point");
                }
            }
            if !meta.is_dir() || meta.is_symlink() {
                return fail("Registration cleanup path is not an owned directory");
            }
            Ok(true)
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(Failure(format!("Inspect registration cleanup path: {e}"))),
    }
}

fn pending(db: &Connection, cmd: &Value) -> R<Option<Value>> {
    let key = id(cmd, "id")?;
    let Some(entry) = read_json(db, "SELECT data FROM collab_registry WHERE id=?", [key])? else {
        return Ok(None);
    };
    if entry["pendingRemoval"] != true
        || id(cmd, "instanceId")? != opt(&entry, "instanceId").unwrap_or("legacy")
    {
        return fail("Registration changed before cleanup");
    }
    Ok(Some(entry))
}

enum DirectoryCleanup {
    Active { home: PathBuf, staging: PathBuf },
    Staged(PathBuf),
    Missing,
}

fn directories(db: &Connection, data: &FsPath, cmd: &Value) -> R<DirectoryCleanup> {
    let Some(entry) = pending(db, cmd)? else {
        return Ok(DirectoryCleanup::Missing);
    };
    let storage = crate::external_agent::registration_storage_key(&entry).map_err(Failure)?;
    let home = crate::external_agent::account_home_path(data, &storage);
    let cleanup = id(&entry, "cleanupId")?;
    if cleanup.len() != 32 || !cleanup.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return fail("Invalid registration cleanup identity");
    }
    let staging = home.with_extension(format!("removing-{cleanup}"));
    if !plain_directory(home.parent().unwrap())? {
        return Ok(DirectoryCleanup::Missing);
    }
    let staged = plain_directory(&staging)?;
    if plain_directory(&home)? {
        if staged {
            return fail("Both active and staged registration directories exist");
        }
        // Never delete an explicitly installed executable that shares this location.
        // Check all registrations, as two entries may reference the same program.
        let owned = home.canonicalize().map_err(|e| Failure(e.to_string()))?;
        let mut paths = db.prepare("SELECT data->>'$.executable' FROM collab_registry
            UNION SELECT a.value FROM collab_registry r,json_each(r.data,'$.args') a WHERE a.type='text'
            UNION SELECT canonical_root FROM workspaces")?;
        let mut protected = paths
            .query_map([], |r| r.get::<_, String>(0).map(PathBuf::from))?
            .collect::<Result<Vec<_>, _>>()?;
        for (variable, folder) in [("CODEX_HOME", ".codex"), ("DSH_HOME", ".dsh")] {
            protected.extend(std::env::var_os(variable).map(PathBuf::from));
            protected.extend(std::env::home_dir().map(|dir| dir.join(folder)));
        }
        for path in protected {
            if path.is_absolute()
                && (path.canonicalize().is_ok_and(|p| p.starts_with(&owned))
                    || (path.starts_with(&home) && std::fs::symlink_metadata(&path).is_ok()))
            {
                return fail("A CLI installation, shared profile or user workspace uses this registration directory; move it before retrying cleanup");
            }
        }
        return Ok(DirectoryCleanup::Active { home, staging });
    }
    Ok(if staged {
        DirectoryCleanup::Staged(staging)
    } else {
        DirectoryCleanup::Missing
    })
}

/// Run before committing the fence or touching any local credential.
pub(super) fn check_directories(db: &Connection, data: &FsPath, cmd: &Value) -> R<()> {
    directories(db, data, cmd).map(drop)
}

/// Recheck ownership and detach while the catalog serializes registration changes.
pub(super) fn detach(db: &Connection, data: &FsPath, cmd: &Value) -> R<Option<PathBuf>> {
    match directories(db, data, cmd)? {
        DirectoryCleanup::Active { home, staging } => {
            std::fs::rename(home, &staging)
                .map_err(|e| Failure(format!("Stage registration cleanup: {e}")))?;
            Ok(Some(staging))
        }
        DirectoryCleanup::Staged(path) => Ok(Some(path)),
        DirectoryCleanup::Missing => Ok(None),
    }
}

pub(super) fn finish(c: &FsPath, s: &FsPath, data: &FsPath, cmd: &Value) -> R<()> {
    let stage = transaction(c, s, |db| detach(db, data, cmd))?;
    if let Some(path) = stage {
        // Reclamation can be slow. The pending row fences new users while the
        // catalog remains available to unrelated chats. A retry resumes this path.
        if let Err(e) = std::fs::remove_dir_all(path) {
            if e.kind() != std::io::ErrorKind::NotFound {
                return Err(Failure(format!("Remove registration directory: {e}")));
            }
        }
    }
    transaction(c, s, |db| {
        if pending(db, cmd)?.is_some() {
            db.execute("DELETE FROM collab_registry WHERE id=?", [id(cmd, "id")?])?;
        }
        Ok(())
    })
}
