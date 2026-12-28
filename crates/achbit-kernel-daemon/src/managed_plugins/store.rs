//! A single local transaction publishes one registration and its receipt.
use super::{Action, NativePlugin, Release};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Installed {
    pub release: Release,
    pub instance: String,
}

#[derive(Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Registry {
    pub current: Option<Installed>,
    pub previous: Option<Installed>,
    pub removed: bool,
    pub revision: u64,
    pub generation: u64,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Plan {
    pub id: String,
    pub action: Action,
    pub target: String,
    pub revision: u64,
    pub release: Option<Release>,
    pub offline: Option<PathBuf>,
    pub expires: u64,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[serde(deny_unknown_fields)]
pub(super) struct Operation {
    pub operation_id: String,
    pub action: Action,
    pub status: String,
    pub stage: String,
    pub error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recovered_enabled: Option<bool>,
}

impl Operation {
    pub fn finish(&mut self, error: Option<String>) {
        let (status, stage) = if error.is_some() {
            ("failed", "failed")
        } else {
            ("succeeded", "completed")
        };
        self.status = status.into();
        self.stage = stage.into();
        self.error = error;
    }
    pub fn active(&self) -> bool {
        matches!(self.status.as_str(), "pending" | "running")
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Job {
    pub request: String,
    pub plan: String,
    pub operation: Operation,
}

#[derive(Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Records {
    pub registry: Registry,
    pub plans: Vec<Plan>,
    pub jobs: Vec<Job>,
}

impl Records {
    pub fn operation(&mut self, id: &str) -> Result<&mut Operation, String> {
        self.jobs
            .iter_mut()
            .find(|job| job.operation.operation_id == id)
            .map(|j| &mut j.operation)
            .ok_or_else(|| "Unknown plugin operation".to_owned())
    }
}

pub(super) fn root(plugin: NativePlugin) -> Result<PathBuf, String> {
    achbit_host_connection::UserDirectories::resolve()
        .map(|d| d.data_dir.join(plugin.descriptor().storage))
        .map_err(|e| e.to_string())
}

// Shared by preparation, activation and both cleanup paths. Missing directories
// are legitimate before first install. Never follow an object-store redirect.
pub(super) fn objects(plugin: NativePlugin, root: &Path) -> Result<PathBuf, String> {
    let objects = root.join(format!("{}-objects", plugin.slug()));
    check_storage(root, &objects)?;
    Ok(objects)
}

pub(super) fn check_storage(root: &Path, objects: &Path) -> Result<(), String> {
    for dir in root.parent().into_iter().chain([root, objects]) {
        match dir.symlink_metadata() {
            Ok(meta) if meta.file_type().is_dir() => (),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
            Err(e) => return Err(format!("Inspect native plugin directory: {e}")),
            _ => return Err("native plugin storage must be a directory, not a link.".into()),
        }
    }
    Ok(())
}

fn database(root: &Path) -> PathBuf {
    root.join("registry-v2.sqlite3")
}

fn load<T: serde::de::DeserializeOwned + Default>(db: &Connection) -> Result<T, String> {
    let version: i32 = db
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .map_err(|e| e.to_string())?;
    if version != 2 {
        return Err(format!(
            "Unsupported plugin registry version {version}. Keep this data for its original Host."
        ));
    }
    let body: Option<String> = db
        .query_row("SELECT body FROM state WHERE id=1", [], |r| r.get(0))
        .optional()
        .map_err(|e| e.to_string())?;
    match body {
        Some(raw) => {
            serde_json::from_str(&raw).map_err(|e| format!("Invalid plugin registry: {e}"))
        }
        None => Err(
            "Missing plugin registration data. Restore the registry before managing native plugin."
                .into(),
        ),
    }
}

pub(super) fn read(root: &Path) -> Result<Records, String> {
    query(root)
}

// Session preparation has no use for confirmations or operation history.
pub(super) fn registry(root: &Path) -> Result<Registry, String> {
    #[derive(Deserialize, Default)]
    #[serde(deny_unknown_fields)]
    struct Selection {
        registry: Registry,
        #[serde(rename = "jobs")]
        _jobs: serde::de::IgnoredAny,
        #[serde(rename = "plans")]
        _plans: serde::de::IgnoredAny,
    }
    Ok(query::<Selection>(root)?.registry)
}

fn database_exists(root: &Path) -> Result<bool, String> {
    check_storage(root, root)?;
    match database(root).symlink_metadata() {
        Ok(meta) if meta.is_file() => Ok(true),
        Ok(_) => Err("Expected regular plugin registry".into()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e.to_string()),
    }
}

fn query<T: serde::de::DeserializeOwned + Default>(root: &Path) -> Result<T, String> {
    let path = database(root);
    if !database_exists(root)? {
        return Ok(T::default());
    }
    let db = Connection::open_with_flags(
        path,
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )
    .map_err(|e| e.to_string())?;
    load(&db)
}

pub(super) fn write<T>(
    root: &Path,
    f: impl FnOnce(&mut Records) -> Result<T, String>,
) -> Result<T, String> {
    let path = database(root);
    if !database_exists(root)? {
        std::fs::create_dir_all(root).map_err(|e| e.to_string())?;
        // Publish a complete database. Existing empty data is not a new install.
        let file = tempfile::NamedTempFile::new_in(root).map_err(|e| e.to_string())?;
        let db = Connection::open(file.path()).map_err(|e| e.to_string())?;
        db.execute_batch("PRAGMA user_version=2; CREATE TABLE state(id INTEGER PRIMARY KEY CHECK(id=1),body TEXT NOT NULL);")
            .map_err(|e|e.to_string())?;
        let empty = serde_json::to_string(&Records::default()).map_err(|e| e.to_string())?;
        db.execute("INSERT INTO state VALUES(1,?1)", [empty])
            .map_err(|e| e.to_string())?;
        drop(db);
        if let Err(e) = file.persist_noclobber(&path) {
            if e.error.kind() != std::io::ErrorKind::AlreadyExists {
                return Err(e.to_string());
            }
        }
    }
    let mut db = Connection::open_with_flags(
        path,
        rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE | rusqlite::OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )
    .map_err(|e| e.to_string())?;
    let tx = db
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|e| e.to_string())?;
    let mut records = load(&tx)?;
    let response = f(&mut records)?;
    let body = serde_json::to_string(&records).map_err(|e| e.to_string())?;
    tx.execute("INSERT OR REPLACE INTO state(id,body) VALUES(1,?1)", [body])
        .map_err(|e| e.to_string())?;
    tx.commit().map_err(|e| e.to_string())?;
    Ok(response)
}

/// The Host owns the data root exclusively at startup. Old bindings are gone.
pub(super) fn recover(plugin: NativePlugin, root: &Path) -> Result<(), String> {
    if !database(root).try_exists().map_err(|e| e.to_string())? {
        return Ok(());
    }
    let keep = write(root, |records| {
        for job in &mut records.jobs {
            if job.operation.stage == "committing"
                && matches!(job.operation.action, Action::Enable | Action::Disable)
            {
                let actual = super::access::enabled(plugin)?;
                job.operation.recovered_enabled = Some(actual);
                if actual == (job.operation.action == Action::Enable) {
                    records.registry.revision += 1;
                    job.operation.finish(None);
                    continue;
                }
            }
            if job.operation.active() {
                job.operation.finish(Some(
                    "Installation interrupted. Check current version and create a new plan.".into(),
                ));
            }
        }
        let reg = &records.registry;
        Ok(reg
            .current
            .iter()
            .chain(&reg.previous)
            .map(|item| item.instance.clone())
            .collect::<Vec<_>>())
    })?;
    let directory = objects(plugin, root)?;
    if let Ok(files) = std::fs::read_dir(directory) {
        for entry in files.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if (instance_id(&name)
                || name
                    .strip_prefix("stage-")
                    .is_some_and(|s| s.len() == 6 && s.bytes().all(|c| c.is_ascii_alphanumeric())))
                && !keep.contains(&name)
                && entry.file_type().is_ok_and(|ty| ty.is_dir())
            {
                if let Err(e) = std::fs::remove_dir_all(entry.path()) {
                    eprintln!("Native plugin cleanup {name}: {e}");
                }
            }
        }
    }
    Ok(())
}

pub(super) fn instance_id(id: &str) -> bool {
    id.len() == 32 && id.bytes().all(|b| b.is_ascii_hexdigit())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn redirected_reader_storage_cannot_collect_an_ordinary_plugin() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("managed");
        let packages = tmp.path().join("packages");
        let id = "be".repeat(16);
        let plugin = packages.join(&id);
        std::fs::create_dir_all(&plugin).unwrap();
        std::fs::write(plugin.join("manifest"), b"ordinary").unwrap();
        write(&root, |_| Ok(())).unwrap();
        std::os::unix::fs::symlink(&packages, root.join("pdf-objects")).unwrap();
        assert!(objects(NativePlugin::Pdf, &root).is_err());
        super::super::leases::retire(NativePlugin::Pdf, &root, vec![id]);
        assert!(recover(NativePlugin::Pdf, &root).is_err());
        assert_eq!(std::fs::read(plugin.join("manifest")).unwrap(), b"ordinary");
    }

    #[test]
    fn unknown_records_and_empty_state_never_trigger_garbage_collection() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let retained = root.join("pdf-objects").join("aa".repeat(16));
        std::fs::create_dir_all(&retained).unwrap();
        write(root, |_| Ok(())).unwrap();
        let db = Connection::open(database(root)).unwrap();
        let mut body = serde_json::to_value(Records::default()).unwrap();
        body["registry"]["retainedInstances"] = serde_json::json!(["aa".repeat(16)]);
        db.execute("UPDATE state SET body=?1", [body.to_string()])
            .unwrap();
        assert!(recover(NativePlugin::Pdf, root).is_err());
        assert!(registry(root).is_err());
        let actual: String = db
            .query_row("SELECT body FROM state", [], |r| r.get(0))
            .unwrap();
        assert_eq!(actual, body.to_string());
        db.execute("DELETE FROM state", []).unwrap();
        assert!(recover(NativePlugin::Pdf, root).is_err());
        assert!(registry(root).is_err());
        db.execute_batch("PRAGMA user_version=3;").unwrap();
        assert!(recover(NativePlugin::Pdf, root).is_err());
        assert!(retained.is_dir());
    }

    #[test]
    fn interruption_preserves_transaction_and_only_reclaims_owned_instances() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let dir = root.join("pdf-objects");
        let obsolete = "ab".repeat(16);
        for name in [&obsolete[..], "stage-Abc123", "stage-other-project", "kept"] {
            std::fs::create_dir_all(dir.join(name)).unwrap();
        }
        write(root, |records| {
            records.registry.removed = true;
            records.jobs.push(Job {
                request: "retry".into(),
                plan: "p".into(),
                operation: Operation {
                    operation_id: "id".into(),
                    action: Action::Install,
                    status: "running".into(),
                    stage: "preparing".into(),
                    error: None,
                    recovered_enabled: None,
                },
            });
            Ok(())
        })
        .unwrap();
        let failed: Result<(), String> = write(root, |records| {
            records.registry.removed = false;
            Err("failed before commit".into())
        });
        assert!(failed.is_err());
        recover(NativePlugin::Pdf, root).unwrap();
        assert!(registry(root).unwrap().removed);
        assert_eq!(
            read(root).unwrap().operation("id").unwrap().status,
            "failed"
        );
        assert!(!dir.join(obsolete).exists());
        assert!(!dir.join("stage-Abc123").exists());
        assert!(dir.join("stage-other-project").exists());
        assert!(dir.join("kept").exists());
    }
}
