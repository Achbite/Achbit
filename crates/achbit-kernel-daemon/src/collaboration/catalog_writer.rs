use super::{Failure, R};
use parking_lot::{FairMutex, Mutex};
use std::collections::HashMap;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Weak};

type Lane = FairMutex<()>;
static LANES: LazyLock<Mutex<HashMap<PathBuf, Weak<Lane>>>> = LazyLock::new(Mutex::default);

/// SQLite still arbitrates other processes using the normal busy budget and durability.
pub(super) fn lane(path: &Path) -> R<Arc<Lane>> {
    let key = match path.canonicalize() {
        Ok(path) => path,
        Err(error) if error.kind() == ErrorKind::NotFound => {
            let name = path
                .file_name()
                .ok_or_else(|| Failure("Catalog filename missing".into()))?;
            let parent = path
                .parent()
                .filter(|p| !p.as_os_str().is_empty())
                .unwrap_or(Path::new("."));
            parent
                .canonicalize()
                .map_err(|e| Failure(e.to_string()))?
                .join(name)
        }
        Err(error) => return Err(Failure(error.to_string())),
    };
    let mut lanes = LANES.lock();
    lanes.retain(|_, lane| lane.strong_count() != 0);
    let entry = lanes.entry(key).or_default();
    Ok(entry.upgrade().unwrap_or_else(|| {
        let new = Arc::new(Lane::new(()));
        *entry = Arc::downgrade(&new);
        new
    }))
}

#[cfg(test)]
#[path = "catalog_writer_tests.rs"]
mod tests;
