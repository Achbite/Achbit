mod private_root;
use crate::conversation_api::{registered_workdir_root, session_attachment_root};
use crate::conversation_catalog::catalog_connection;
use crate::local_agent_store::LocalAgentStoreError;
use crate::{AppState, GuiState};
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};
use std::collections::HashSet;
use std::path::{Path, PathBuf};

pub(crate) const SCHEMA: &str =
    include_str!("../../../contracts/agent-runtime/session-family-cleanup.sql");

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Member {
    pub(crate) id: String,
    pub(crate) workdir: Option<PathBuf>,
    pub(crate) attachment: PathBuf,
    pub(crate) output: PathBuf,
}

fn db_error(error: impl std::fmt::Display) -> LocalAgentStoreError {
    LocalAgentStoreError::new("conversation_delete_cleanup_failed", error.to_string())
}

pub(crate) fn pending_root(path: &Path, id: &str) -> Result<Option<String>, String> {
    catalog_connection(path)?
        .query_row(
            "SELECT root_session_id FROM session_family_cleanup WHERE session_id=?1",
            [id],
            |row| row.get(0),
        )
        .optional()
        .map_err(|e| e.to_string())
}

pub(crate) fn pending_roots(path: &Path) -> Result<Vec<String>, String> {
    let db = catalog_connection(path)?;
    let mut query = db
        .prepare(
            "SELECT DISTINCT root_session_id FROM session_family_cleanup ORDER BY root_session_id",
        )
        .map_err(|e| e.to_string())?;
    let roots = query
        .query_map([], |row| row.get(0))
        .map_err(|e| e.to_string())?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())?;
    Ok(roots)
}

pub(crate) fn pending_members(
    path: &Path,
) -> Result<std::collections::HashMap<String, String>, String> {
    let db = catalog_connection(path)?;
    let mut query = db
        .prepare("SELECT session_id,root_session_id FROM session_family_cleanup")
        .map_err(|e| e.to_string())?;
    let result = query
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
        .map_err(|e| e.to_string())?
        .collect::<Result<_, _>>()
        .map_err(|e| e.to_string())?;
    Ok(result)
}

pub(crate) fn pending_paths(db: &Connection) -> Result<Vec<PathBuf>, String> {
    let mut query=db.prepare("SELECT workdir FROM session_family_cleanup WHERE workdir IS NOT NULL UNION SELECT attachment_root FROM session_family_cleanup UNION SELECT output_root FROM session_family_cleanup UNION SELECT path FROM session_cleanup_directory_identity").map_err(|e| e.to_string())?;
    let paths = query
        .query_map([], |row| row.get::<_, String>(0).map(PathBuf::from))
        .map_err(|e| e.to_string())?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())?;
    Ok(paths)
}

pub(crate) fn members(path: &Path, root: &str) -> Result<Vec<Member>, String> {
    let db = catalog_connection(path)?;
    let mut query=db.prepare("SELECT session_id,workdir,attachment_root,output_root FROM session_family_cleanup WHERE root_session_id=?1 ORDER BY ordinal").map_err(|e| e.to_string())?;
    let members = query
        .query_map([root], |row| {
            Ok(Member {
                id: row.get(0)?,
                workdir: row.get::<_, Option<String>>(1)?.map(PathBuf::from),
                attachment: PathBuf::from(row.get::<_, String>(2)?),
                output: PathBuf::from(row.get::<_, String>(3)?),
            })
        })
        .map_err(|e| e.to_string())?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())?;
    Ok(members)
}

pub(crate) fn member(
    state: &AppState,
    gui: &GuiState,
    id: &str,
) -> Result<Member, LocalAgentStoreError> {
    let workdir = gui
        .conversation_catalog
        .session_workdir(id)
        .map(
            |w| match registered_workdir_root(&gui.paths.session_workdir_root, w) {
                Ok(root) => Ok(Some(root)),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
                Err(error) => Err(db_error(error)),
            },
        )
        .transpose()?
        .flatten();
    Ok(Member {
        id: id.to_string(),
        workdir,
        attachment: session_attachment_root(&gui.paths.attachment_store_root, id),
        output: state.local_agent.kernel.session_output_directory(id),
    })
}

/// Called under the GUI lock and after every Session and physical owner passed preflight.
/// An incomplete closure returns additional roots without registering a deletion.
pub(crate) fn stage(
    state: &AppState,
    gui: &GuiState,
    root: &str,
    ids: &[String],
) -> Result<Vec<String>, LocalAgentStoreError> {
    let family: HashSet<String> = ids.iter().cloned().collect();
    if family.len() != ids.len() || ids.last().map(String::as_str) != Some(root) {
        return Err(LocalAgentStoreError::new(
            "session_delete_check_invalid",
            "Invalid family or missing root",
        ));
    }
    let mut db = catalog_connection(&gui.paths.catalog_store_path).map_err(db_error)?;
    let tx = db
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(db_error)?;
    let opinions =
        crate::collaboration::check_session_delete(&tx, ids, &gui.paths.session_store_path)
            .map_err(|error| {
                LocalAgentStoreError::new("conversation_delete_collaboration_conflict", error)
            })?;
    let additional: Vec<_> = opinions
        .into_iter()
        .filter(|id| !family.contains(id))
        .collect();
    if !additional.is_empty() {
        return Ok(additional);
    }
    let mut roots = Vec::new();
    for (ordinal, id) in ids.iter().enumerate() {
        let m = member(state, gui, id)?;
        roots.extend(m.workdir.iter().cloned());
        roots.push(m.attachment.clone());
        roots.push(m.output.clone());
        tx.execute("INSERT INTO session_family_cleanup(root_session_id,session_id,ordinal,workdir,attachment_root,output_root) VALUES(?1,?2,?3,?4,?5,?6)", params![root,id,ordinal as i64,m.workdir.as_ref().map(|p|p.to_string_lossy()),m.attachment.to_string_lossy(),m.output.to_string_lossy()]).map_err(db_error)?;
        let runtime = gui
            .paths
            .catalog_store_path
            .parent()
            .expect("catalog directory");
        let external_home = crate::external_agent::session_home_path(runtime, id);
        crate::collaboration::vendor_routes::backfill(&tx, id).map_err(db_error)?;
        roots.push(external_home.clone());
        for path in std::iter::once(&m.output)
            .chain(std::iter::once(&m.attachment))
            .chain(std::iter::once(&external_home))
            .chain(m.workdir.iter())
        {
            let key = private_root::access(runtime, path, private_root::Action::Identify)
                .map_err(|e| db_error(format!("{}: {e}", path.display())))?;
            tx.execute("INSERT INTO session_cleanup_directory_identity(session_id,path,file_key) VALUES (?1,?2,?3)",params![id,path.to_string_lossy(),key]).map_err(db_error)?;
        }
    }
    gui.conversation_catalog
        .external_directory_references(&family, &roots, &state.local_agent.journal)
        .map_err(|e| LocalAgentStoreError::new("conversation_delete_directory_in_use", e))?;
    tx.commit().map_err(db_error)?;
    Ok(Vec::new())
}

/// Release vendor-owned resources while their member homes and the durable
/// deletion fence still exist. Each confirmed root can be skipped after restart.
pub(crate) async fn release_vendor_threads(catalog: &Path, scope: &str) -> Result<(), String> {
    let routes = {
        let db = catalog_connection(catalog)?;
        let mut q=db.prepare("SELECT member,storage,driver,session,executable FROM collab_vendor_routes WHERE scope=? AND parent IS NULL AND state='owned' AND driver='codex' ORDER BY member,session").map_err(|e|e.to_string())?;
        let rows = q
            .query_map([scope], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, String>(4)?,
                ))
            })
            .map_err(|e| e.to_string())?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())?;
        rows
    };
    for (member, storage, driver, thread, program) in routes {
        #[cfg(unix)]
        {
            crate::external_agent::history::delete_codex(
                catalog, scope, &member, &storage, &program, &thread,
            )
            .await
            .map_err(|e| format!("成员 {member} 的 {driver} 会话 {thread} 删除待重试：{e}"))?;
            let db = catalog_connection(catalog)?;
            db.execute("WITH RECURSIVE tree(session) AS (SELECT ?5 UNION SELECT r.session FROM collab_vendor_routes r JOIN tree t ON r.parent=t.session WHERE r.scope=?1 AND r.member=?2 AND r.storage=?3 AND r.driver=?4)
          UPDATE collab_vendor_routes SET state='released' WHERE scope=?1 AND member=?2 AND storage=?3 AND driver=?4 AND session IN tree",
          params![scope,member,storage,driver,thread]).map_err(|e|e.to_string())?;
        }
        #[cfg(not(unix))]
        {
            // No vendor execution backend can own these threads on this platform yet.
            // Report the bound route instead of marking it released without deleting it.
            let _ = (storage, program);
            return Err(format!(
                "成员 {member} 的 {driver} 会话 {thread} 需要支持该厂商的执行平台。"
            ));
        }
    }
    Ok(())
}

pub(crate) fn remove_roots(catalog: &Path, member: &Member) -> Result<(), String> {
    let runtime = catalog.parent().ok_or("Catalog directory missing")?;
    let db = catalog_connection(catalog)?;
    // Earlier intents predate private CLI homes. Only clean a home captured at admission.
    let external_home = crate::external_agent::session_home_path(runtime, &member.id);
    let home_reserved: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM session_cleanup_directory_identity WHERE session_id=? AND path=?)",
        params![member.id, external_home.to_string_lossy()], |row| row.get(0)
    ).map_err(|error| error.to_string())?;
    for path in std::iter::once(&member.output)
        .chain(std::iter::once(&member.attachment))
        .chain(member.workdir.iter())
        .chain(home_reserved.then_some(&external_home))
    {
        let key=db.query_row("SELECT file_key FROM session_cleanup_directory_identity WHERE session_id=?1 AND path=?2",params![member.id,path.to_string_lossy()],|row|row.get::<_,Option<String>>(0)).optional().map_err(|e|e.to_string())?.flatten();
        private_root::access(runtime, path, private_root::Action::Remove(key.as_deref()))
            .map_err(|e| format!("{} [private directory {}] {e}", member.id, path.display()))?;
    }
    Ok(())
}

/// Serialize retries for a single family without holding a mutex across service I/O.
pub(crate) struct ActiveDeletion((PathBuf, String));
fn active() -> &'static std::sync::Mutex<HashSet<(PathBuf, String)>> {
    static ACTIVE: std::sync::OnceLock<std::sync::Mutex<HashSet<(PathBuf, String)>>> =
        std::sync::OnceLock::new();
    ACTIVE.get_or_init(Default::default)
}
impl ActiveDeletion {
    pub(crate) fn claim(path: &Path, root: &str) -> Option<Self> {
        let key = (path.to_path_buf(), root.to_owned());
        let claimed = active()
            .lock()
            .expect("active session deletion")
            .insert(key.clone());
        claimed.then(|| Self(key))
    }
}
impl Drop for ActiveDeletion {
    fn drop(&mut self) {
        active()
            .lock()
            .expect("active session deletion")
            .remove(&self.0);
    }
}

#[cfg(test)]
mod tests {
    use super::ActiveDeletion;
    use std::path::Path;

    #[test]
    fn a_concurrent_retry_cannot_release_the_original_cleanup_claim() {
        let catalog = Path::new("/isolated-catalog");
        let requested = "session:pending-root";
        let first = ActiveDeletion::claim(catalog, requested).unwrap();
        assert!(ActiveDeletion::claim(catalog, requested).is_none());
        assert!(ActiveDeletion::claim(catalog, requested).is_none());
        assert!(ActiveDeletion::claim(catalog, "session:other-root").is_some());
        drop(first);
        assert!(ActiveDeletion::claim(catalog, requested).is_some());
    }
}
