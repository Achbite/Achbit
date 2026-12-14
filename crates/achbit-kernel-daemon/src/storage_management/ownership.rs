//! Session-private roots are admitted before first use. The existing deletion
//! manifest then pins that SAME identity through retries and across restarts.
use crate::conversation_catalog::catalog_connection;
use crate::session_deletion::private_root::{access, Action};
use rusqlite::{params, Connection, Statement};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

// Ordered paths make the preview independent of the deletion traversal order.
// An absent directory is part of the proof, not permission to adopt a new one.
pub(crate) type ReviewedRoots = BTreeMap<PathBuf, (String, Option<String>)>;

pub(super) fn reviewed_roots<'a>(
    db: &Connection,
    members: impl Iterator<Item = &'a str>,
) -> Result<ReviewedRoots, String> {
    let catalog = Path::new(db.path().ok_or("storage_runtime_unavailable")?);
    let runtime = catalog.parent().ok_or("storage_runtime_unavailable")?;
    let workdirs = runtime
        .canonicalize()
        .map_err(super::error)?
        .join("session-workdirs");
    let mut workdir = db
        .prepare(
            "SELECT w.canonical_root FROM session_workdirs d JOIN workspaces w USING(workspace_id)
         WHERE w.owner_session_id=?1
         UNION SELECT path FROM storage_private_roots WHERE session_id=?1 AND kind='workdir'
         LIMIT 2",
        )
        .map_err(super::error)?;
    let mut registered = Registrations::new(db)?;
    let mut roots = ReviewedRoots::new();
    for id in members {
        let mut paths = vec![
            crate::conversation_api::session_attachment_root(&runtime.join("attachments"), id),
            runtime
                .join("tool-record.outputs")
                .join(crate::local_agent_kernel::output_directory_key(id)),
            crate::external_agent::session_home_path(runtime, id),
        ];
        let mut rows = workdir.query([id]).map_err(super::error)?;
        if let Some(row) = rows.next().map_err(super::error)? {
            let path = PathBuf::from(row.get::<_, String>(0).map_err(super::error)?);
            if path.parent() != Some(workdirs.as_path())
                || rows.next().map_err(super::error)?.is_some()
            {
                return Err("storage_root_invalid".into());
            }
            paths.push(path);
        }
        for path in paths {
            let actual = key(&path, catalog)?;
            // Legacy directories have no creation receipt. Observe their current
            // identity without mutating the catalog. Never adopt a replacement
            // for a registered or incompletely registered root.
            if let Some((_, expected)) = registered.recorded(id, &path)? {
                if expected.is_none() || expected != actual {
                    return Err("storage_private_root_changed".into());
                }
            }
            if roots.insert(path, (id.to_owned(), actual)).is_some() {
                return Err("storage_root_invalid".into());
            }
        }
    }
    Ok(roots)
}

fn key(path: &Path, catalog: &Path) -> Result<Option<String>, String> {
    let runtime = catalog.parent().ok_or("storage_runtime_unavailable")?;
    let store = path.parent().ok_or("storage_root_invalid")?;
    let parent = store.parent().ok_or("storage_root_invalid")?;
    if parent != runtime && parent != runtime.canonicalize().map_err(|e| e.to_string())? {
        return Err("storage_root_invalid".into());
    }
    access(runtime, path, Action::Identify).map_err(|error| format!("{}: {error}", path.display()))
}

struct Registrations<'a> {
    query: Statement<'a>,
    #[cfg(windows)]
    runtimes: [PathBuf; 3],
}

impl<'a> Registrations<'a> {
    fn new(db: &'a Connection) -> Result<Self, String> {
        // SQLite can return a short Win32 path while a creator used a long
        // or verbatim one. Resolve the runtime once, never a private leaf.
        #[cfg(windows)]
        let runtimes = {
            let runtime = db
                .path()
                .and_then(|p| Path::new(p).parent())
                .ok_or("storage_runtime_unavailable")?;
            let canonical = runtime.canonicalize().map_err(super::error)?;
            let visible = achbit_kernel_runtime::file_access::process_visible_path(&canonical);
            [runtime.to_owned(), canonical, visible]
        };
        Ok(Self {
            query: db
                .prepare("SELECT session_id, file_key FROM storage_private_roots WHERE path=?")
                .map_err(super::error)?,
            #[cfg(windows)]
            runtimes,
        })
    }

    fn recorded(
        &mut self,
        session: &str,
        path: &Path,
    ) -> Result<Option<(PathBuf, Option<String>)>, String> {
        #[cfg(windows)]
        let paths = {
            let runtime = path.ancestors().nth(2).ok_or("storage_root_invalid")?;
            if !self.runtimes.iter().any(|root| root == runtime) {
                return Err("storage_root_invalid".into());
            }
            let suffix = path.strip_prefix(runtime).map_err(super::error)?;
            self.runtimes.each_ref().map(|root| root.join(suffix))
        };
        #[cfg(not(windows))]
        let paths = [path];
        let mut receipt = None;
        for (index, candidate) in paths.iter().enumerate() {
            if paths[..index].contains(candidate) {
                continue;
            }
            let mut rows = self
                .query
                .query([candidate.to_string_lossy()])
                .map_err(super::error)?;
            if let Some(row) = rows.next().map_err(super::error)? {
                if receipt.is_some() || row.get::<_, String>(0).map_err(super::error)? != session {
                    return Err("storage_private_root_changed".into());
                }
                receipt = Some((candidate.to_path_buf(), row.get(1).map_err(super::error)?));
            }
        }
        Ok(receipt)
    }
}

pub(crate) fn verify_private_root(
    db: &Connection,
    session: &str,
    path: &Path,
    actual: Option<&str>,
) -> Result<(), String> {
    if let Some((_, expected)) = Registrations::new(db)?.recorded(session, path)? {
        // Missing roots release no data. A replacement must never be adopted,
        // including a directory created during an interrupted registration.
        if actual.is_some() && expected.as_deref() != actual {
            return Err(format!("storage_private_root_changed: {}", path.display()));
        }
    }
    Ok(())
}

pub(crate) fn prepare_root(
    catalog: &Path,
    session: &str,
    kind: &str,
    path: &Path,
    allocate: bool,
) -> Result<(), String> {
    // Multiple members can concurrently request the same owner directory.
    // Keep the two durable receipts distinct while serializing admission.
    static ADMISSION: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _admission = ADMISSION.lock().map_err(|e| e.to_string())?;
    let db = catalog_connection(catalog)?;
    let prior = key(path, catalog)?;
    if let Some((stored, expected)) = Registrations::new(&db)?.recorded(session, path)? {
        return match (expected, prior) {
            (Some(a), Some(b)) if a == b => Ok(()),
            (None, None) if allocate => materialize(&db, catalog, session, &stored),
            _ => Err(format!("storage_private_root_changed: {}", path.display())),
        };
    }
    if allocate && kind == "workdir" && prior.is_some() {
        return Err("storage_workdir_already_exists".into());
    }
    if !allocate && prior.is_none() {
        return Err(format!("storage_private_root_missing: {}", path.display()));
    }
    db.execute(
        "INSERT INTO storage_private_roots(session_id,kind,path,file_key)
            VALUES (?1,?2,?3,?4)",
        params![session, kind, path.to_string_lossy(), prior],
    )
    .map_err(|e| e.to_string())?;
    if prior.is_none() {
        materialize(&db, catalog, session, path)?;
    }
    Ok(())
}

fn materialize(db: &Connection, catalog: &Path, session: &str, path: &Path) -> Result<(), String> {
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    let store = path.parent().ok_or("storage_root_invalid")?;
    match builder.create(store) {
        Ok(()) => (),
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => (),
        Err(error) => return Err(error.to_string()),
    }
    if !fs::symlink_metadata(store)
        .map_err(|e| e.to_string())?
        .is_dir()
    {
        return Err("storage_root_invalid".into());
    }
    builder.create(path).map_err(|error| error.to_string())?;
    let actual = key(path, catalog)?.ok_or("storage_root_missing")?;
    let count = db
        .execute(
            "UPDATE storage_private_roots SET file_key=?3
        WHERE session_id=?1 AND path=?2 AND file_key IS NULL",
            params![session, path.to_string_lossy(), actual],
        )
        .map_err(|e| e.to_string())?;
    if count != 1 {
        return Err("storage_root_receipt_lost".into());
    }
    Ok(())
}

/// If the Host stopped after securing a directory but before giving it a
/// workspace binding, resume with that exact identity or refuse a replacement.
pub(crate) fn pending_workdir(
    catalog: &Path,
    root: &Path,
    session: &str,
) -> Result<Option<std::path::PathBuf>, String> {
    let db = catalog_connection(catalog)?;
    let mut q = db
        .prepare(
            "SELECT path,file_key FROM storage_private_roots WHERE session_id=? AND kind='workdir'",
        )
        .map_err(|e| e.to_string())?;
    let mut found = None;
    for row in q
        .query_map([session], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?))
        })
        .map_err(|e| e.to_string())?
    {
        let (raw, expected) = row.map_err(|e| e.to_string())?;
        let path = std::path::PathBuf::from(raw);
        let parent = root
            .parent()
            .ok_or("storage_root_invalid")?
            .canonicalize()
            .map_err(|e| e.to_string())?;
        let allowed = parent.join(root.file_name().ok_or("storage_root_invalid")?);
        if path.parent() != Some(allowed.as_path())
            || !path
                .file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|name| name.starts_with("workspace-"))
        {
            return Err("storage_root_invalid".into());
        }
        match key(&path, catalog)? {
            None if found.is_none() => found = Some(path),
            Some(actual) if Some(actual.as_str()) == expected.as_deref() && found.is_none() => {
                found = Some(path)
            }
            _ => return Err(format!("storage_private_root_changed: {}", path.display())),
        }
    }
    Ok(found)
}
