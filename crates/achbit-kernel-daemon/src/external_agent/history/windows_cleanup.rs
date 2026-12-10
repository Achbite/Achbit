//! Release is Session-scoped: the runtime never opens a registration's account home.
use super::{CodexDelete, Kind};
use crate::external_agent::{protocol::Wire, session_home};
use std::path::{Path, PathBuf};
use tokio::io::{split, BufReader};

pub(crate) async fn delete_codex(
    catalog: &Path,
    scope: &str,
    member: &str,
    storage: &str,
    program: &str,
    thread: &str,
) -> Result<CodexDelete, String> {
    let catalog = catalog.to_owned();
    let scope = scope.to_owned();
    let member = member.to_owned();
    let storage = storage.to_owned();
    let program = PathBuf::from(program);
    let thread = thread.to_owned();
    let handle = tokio::runtime::Handle::current();
    tokio::task::spawn_blocking(move || {
        let runtime = catalog.parent().ok_or("missing_catalog_directory")?;
        let home = session_home::existing(runtime, &scope, &member, &storage)
            .map_err(|e| e.to_string())?;
        let profile = home.join(".codex");
        let _pins = crate::session_deletion::pin_cleanup_profile(&catalog, &scope, &profile)?;
        let temp = tempfile::Builder::new()
            .prefix("achbit-release-")
            .tempdir()
            .map_err(|e| e.to_string())?;
        let mut released = true;
        let result = achbit_kernel_runtime::workspace_sandbox::windows::member_release::codex(
            &program,
            &profile,
            temp.path(),
            handle,
            &mut released,
            |stream| async move {
                let (r, w) = split(stream);
                Wire::new(Kind::Codex, BufReader::new(r), w)
                    .delete_thread(&thread)
                    .await
            },
        );
        if !released {
            let _ = temp.keep();
        }
        result
    })
    .await
    .map_err(|e| format!("external_cleanup_worker_join: {e}"))?
}

#[cfg(all(test, feature = "debug-control"))]
#[path = "windows_cleanup_tests.rs"]
mod tests;
