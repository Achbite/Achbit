use super::catalog_connection;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use tokio::sync::oneshot;

type Key = (PathBuf, String);
type Waiter = oneshot::Sender<()>;

pub(crate) struct ActiveDeletion(Key);

fn active() -> &'static Mutex<HashMap<Key, Option<Waiter>>> {
    static ACTIVE: OnceLock<Mutex<HashMap<Key, Option<Waiter>>>> = OnceLock::new();
    ACTIVE.get_or_init(Default::default)
}

impl ActiveDeletion {
    pub(crate) fn claim(path: &Path, root: &str) -> Option<Self> {
        let key = (path.to_path_buf(), root.to_owned());
        let mut claims = active().lock().expect("active session deletion");
        if claims.contains_key(&key) {
            return None;
        }
        claims.insert(key.clone(), None);
        Some(Self(key))
    }

    pub(crate) fn wait_for_commit(&self) -> oneshot::Receiver<()> {
        let (send, receive) = oneshot::channel();
        let mut claims = active().lock().expect("active session deletion");
        *claims.get_mut(&self.0).expect("owned deletion claim") = Some(send);
        receive
    }
}

pub(super) fn take_waiter(path: &Path, root: &str) -> Option<Waiter> {
    active()
        .lock()
        .expect("active session deletion")
        .get_mut(&(path.to_path_buf(), root.to_owned()))?
        .take()
}

impl Drop for ActiveDeletion {
    fn drop(&mut self) {
        active()
            .lock()
            .expect("active session deletion")
            .remove(&self.0);
    }
}

#[derive(Default)]
pub(crate) struct PendingSidebar {
    pub(crate) members: HashSet<String>,
    pub(crate) foreground_roots: HashSet<String>,
    pub(crate) failures: Vec<(String, String, String)>,
}

pub(crate) fn pending_sidebar(path: &Path) -> Result<PendingSidebar, String> {
    let db = catalog_connection(path)?;
    let mut query = db.prepare(
        "SELECT d.session_id, d.root_session_id, b.root_session_id IS NOT NULL, b.failure, c.title
         FROM session_family_cleanup d
         LEFT JOIN session_background_cleanup b ON b.root_session_id=d.root_session_id
         LEFT JOIN session_catalog c ON c.session_id=d.session_id
         ORDER BY d.root_session_id, d.ordinal"
    ).map_err(|e|e.to_string())?;
    let mut pending = PendingSidebar::default();
    let rows = query
        .query_map([], |row| {
            let id: String = row.get(0)?;
            let root: String = row.get(1)?;
            if id == root {
                if !row.get::<_, bool>(2)? {
                    pending.foreground_roots.insert(root);
                } else if let Some(error) = row.get::<_, Option<String>>(3)? {
                    pending.failures.push((root, row.get(4)?, error));
                }
            }
            pending.members.insert(id);
            Ok(())
        })
        .map_err(|e| e.to_string())?;
    for row in rows {
        row.map_err(|e| e.to_string())?;
    }
    Ok(pending)
}

pub(crate) fn record_failure(path: &Path, root: &str, failure: &str) -> Result<bool, String> {
    catalog_connection(path)?
        .execute(
            "UPDATE session_background_cleanup SET failure=?2 WHERE root_session_id=?1",
            [root, failure],
        )
        .map(|n| n == 1)
        .map_err(|e| e.to_string())
}

pub(crate) fn retry_background(path: &Path, root: &str) -> Result<(), String> {
    let changed = catalog_connection(path)?.execute(
        "UPDATE session_background_cleanup SET failure=NULL WHERE root_session_id=?1 AND failure IS NOT NULL",
        [root],
    ).map_err(|e|e.to_string())?;
    if changed == 1 {
        Ok(())
    } else {
        Err("No failed background deletion for this session.".into())
    }
}
