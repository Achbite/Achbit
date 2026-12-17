//! Delete only vendor routes frozen by the Host, before removing their private homes.
use crate::conversation_catalog::catalog_connection;
#[cfg(any(unix, test))]
use crate::external_agent::history::CodexDelete;
use rusqlite::params;
#[cfg(any(unix, test))]
use rusqlite::Connection;
// Without a deletion transport, pending routes must fail and stay owned.
#[cfg(not(any(unix, test)))]
use std::convert::Infallible as CodexDelete;
use std::path::Path;

#[derive(Clone)]
struct Route {
    member: String,
    storage: String,
    thread: String,
    #[cfg(any(unix, all(windows, test, feature = "debug-control")))]
    program: String,
    #[cfg(unix)]
    profile: Option<std::path::PathBuf>,
}

// A vendor root deletion covers its official descendants; an exact not-found
// receipt only covers one ID. Remaining owned children must be checked,
// including children whose root was already removed before a Host restart.
async fn drain<F: std::future::Future<Output = Result<CodexDelete, String>>>(
    catalog: &Path,
    scope: &str,
    mut release: impl FnMut(&Route) -> F,
) -> Result<(), String> {
    let db = catalog_connection(catalog)?;
    let routes = {
        let fenced: bool = db
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM session_family_cleanup WHERE session_id=?)",
                [scope],
                |r| r.get(0),
            )
            .map_err(|e| e.to_string())?;
        if !fenced {
            return Err("external_cleanup_fence_missing".into());
        }
        let has_attempts: bool = db
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE name='collab_attempts')",
                [],
                |r| r.get(0),
            )
            .map_err(|e| e.to_string())?;
        let query = if has_attempts {
            "SELECT r.member,r.storage,r.session,r.executable,a.data->>'$.executionBackend.profilePath'
             FROM collab_vendor_routes r LEFT JOIN collab_attempts a ON a.project=r.project AND a.id=r.attempt
             WHERE r.scope=?1 AND r.driver='codex' AND r.state='owned'
             ORDER BY r.parent IS NOT NULL,r.member,r.storage,r.session"
        } else {
            "SELECT member,storage,session,executable,NULL FROM collab_vendor_routes
             WHERE scope=?1 AND driver='codex' AND state='owned' ORDER BY parent IS NOT NULL,member,storage,session"
        };
        let mut q = db.prepare(query).map_err(|e| e.to_string())?;
        let rows = q
            .query_map([scope], |r| {
                Ok(Route {
                    member: r.get(0)?,
                    storage: r.get(1)?,
                    thread: r.get(2)?,
                    #[cfg(any(unix, all(windows, test, feature = "debug-control")))]
                    program: r.get(3)?,
                    #[cfg(unix)]
                    profile: r.get::<_, Option<String>>(4)?.map(Into::into),
                })
            })
            .map_err(|e| e.to_string())?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())?;
        rows
    };
    // The deletion fence prevents new deliveries, but a successful root can
    // settle children from this snapshot without another vendor launch.
    for route in routes {
        let pending: bool=db.query_row("SELECT EXISTS(SELECT 1 FROM collab_vendor_routes
            WHERE scope=?1 AND member=?2 AND storage=?3 AND driver='codex' AND session=?4 AND state='owned')",params![scope,route.member,route.storage,route.thread],|r|r.get(0)).map_err(|e|e.to_string())?;
        if !pending {
            continue;
        }
        match release(&route).await {
            #[cfg(any(unix, test))]
            Ok(receipt) => commit(&db, scope, &route, receipt).map_err(|e| e.to_string())?,
            #[cfg(not(any(unix, test)))]
            Ok(never) => match never {},
            Err(e) => {
                return Err(format!(
                    "Deletion of member {} Codex session {} pending retry: {e}",
                    route.member, route.thread
                ))
            }
        }
    }
    Ok(())
}

#[cfg(any(unix, test))]
fn commit(
    db: &Connection,
    scope: &str,
    route: &Route,
    receipt: CodexDelete,
) -> rusqlite::Result<()> {
    let cascade = matches!(receipt, CodexDelete::DeletedTree);
    db.execute("WITH RECURSIVE tree(session) AS (
      SELECT ?4 UNION SELECT r.session FROM collab_vendor_routes r JOIN tree t ON r.parent=t.session
      WHERE ?5 AND r.scope=?1 AND r.member=?2 AND r.storage=?3 AND r.driver='codex')
      UPDATE collab_vendor_routes SET state='released' WHERE scope=?1 AND member=?2 AND storage=?3 AND driver='codex' AND session IN tree",
      params![scope,route.member,route.storage,route.thread,cascade])?;
    Ok(())
}

pub(crate) async fn release_vendor_threads(catalog: &Path, scope: &str) -> Result<(), String> {
    drain(catalog, scope, |r| {
        let route = r.clone();
        async move {
            #[cfg(any(unix, all(windows, test, feature = "debug-control")))]
            {
                crate::external_agent::history::delete_codex(
                    catalog,
                    scope,
                    &route.member,
                    &route.storage,
                    &route.program,
                    &route.thread,
                    #[cfg(unix)]
                    route.profile.as_deref(),
                )
                .await
            }
            #[cfg(not(any(unix, all(windows, test, feature = "debug-control"))))]
            {
                let _ = route;
                Err("external_agent_vendor_cleanup_unsupported".into())
            }
        }
    })
    .await
}

#[cfg(test)]
#[path = "vendor_tests.rs"]
mod tests;
