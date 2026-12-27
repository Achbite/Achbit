//! An installed instance is immutable. The registry owns current and rollback
//! versions. Prepared calls may outlive both registrations, including approvals.
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex, Weak,
    },
};

static READERS: Mutex<BTreeMap<PathBuf, Weak<ReaderLease>>> = Mutex::new(BTreeMap::new());

#[derive(Debug)]
pub(crate) struct ReaderLease {
    directory: PathBuf,
    retired: AtomicBool,
}

impl ReaderLease {
    // Selection holds the publication guard from registry read through acquisition.
    pub(crate) fn acquire(directory: PathBuf) -> Result<Arc<Self>, String> {
        let mut readers = READERS.lock().map_err(|e| e.to_string())?;
        if let Some(reader) = readers.get(&directory).and_then(Weak::upgrade) {
            return Ok(reader);
        }
        let lease = Arc::new(Self {
            directory: directory.clone(),
            retired: AtomicBool::new(false),
        });
        readers.insert(directory, Arc::downgrade(&lease));
        Ok(lease)
    }
}

// Only retire IDs removed by a successful registry transaction. A future
// install always gets a fresh ID, even when installing identical bytes.
pub(super) fn retire(plugin: super::NativePlugin, root: &Path, instances: Vec<String>) {
    let objects = match super::store::objects(plugin, root) {
        Ok(value) => value,
        Err(error) => {
            eprintln!("Native plugin cleanup skipped: {error}");
            return;
        }
    };
    for instance in instances {
        if !super::store::instance_id(&instance) {
            continue;
        }
        let directory = objects.join(instance);
        let lease = match READERS.lock() {
            Ok(mut readers) => readers.remove(&directory).and_then(|value| value.upgrade()),
            Err(error) => {
                eprintln!("Native plugin cleanup deferred to startup: {error}");
                return;
            }
        };
        if let Some(lease) = lease {
            lease.retired.store(true, Ordering::Release);
        } else {
            cleanup(&directory);
        }
    }
}

impl Drop for ReaderLease {
    fn drop(&mut self) {
        if self.retired.load(Ordering::Acquire) {
            cleanup(&self.directory);
        }
    }
}

fn cleanup(directory: &Path) {
    // Never traverse a substituted object store or a user registration.
    let Some(root) = directory.parent().and_then(Path::parent) else {
        return;
    };
    if let Err(error) = super::store::check_storage(root, directory.parent().unwrap()) {
        eprintln!("Native plugin cleanup skipped: {error}");
        return;
    }
    if let Err(error) = fs::remove_dir_all(directory) {
        if error.kind() != std::io::ErrorKind::NotFound {
            eprintln!("Native plugin cleanup deferred to startup: {error}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_retired_instances_are_collected_after_their_last_binding() {
        let root = tempfile::tempdir().unwrap();
        let path = |id: &str| root.path().join("pdf-objects").join(id.repeat(32));
        for id in ["a", "b", "c"] {
            fs::create_dir_all(path(id)).unwrap();
        }
        let pending = ReaderLease::acquire(path("a")).unwrap();
        let running = ReaderLease::acquire(path("a")).unwrap();
        let rollback = ReaderLease::acquire(path("b")).unwrap();
        retire(
            super::super::NativePlugin::Pdf,
            root.path(),
            vec!["a".repeat(32), "c".repeat(32), "../b".into()],
        );
        assert!(!path("c").exists());
        drop(rollback);
        drop(pending);
        assert!(path("a").is_dir());
        drop(running);
        assert!(!path("a").exists());
        assert!(path("b").is_dir());
    }
}
