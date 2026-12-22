//! Reconcile legacy device:inode receipts once, under the Host's startup lease.
//! An individual inode is not evidence of a volume change.
use super::error;
use crate::session_deletion::private_root::{access, macos, Action};
use rusqlite::{params, Connection};
use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::Path;

struct Receipt {
    session: String,
    kind: String,
    path: String,
    key: String,
    bound_workdir: bool,
}

impl Receipt {
    fn legacy_key(&self) -> Option<(libc::dev_t, u64)> {
        let (device, inode) = self.key.split_once(':')?;
        let device = device.parse().ok()?;
        let inode = inode.parse().ok()?;
        (device > 0 && inode > 0 && self.key == format!("{device}:{inode}"))
            .then_some((device, inode))
    }

    fn owned_path(&self, runtime: &Path, workdirs: &Path, same_device: bool) -> bool {
        let path = Path::new(&self.path);
        let expected = match self.kind.as_str() {
            "outputs" => runtime.join("tool-record.outputs").join(
                crate::local_agent_kernel::output_directory_key(&self.session),
            ),
            "attachments" => crate::conversation_api::session_attachment_root(
                &runtime.join("attachments"),
                &self.session,
            ),
            "external" => crate::external_agent::session_home_path(runtime, &self.session),
            // An interrupted workdir creation can lack its workspace binding.
            // Such a receipt must still match both original numbers.
            "workdir" => {
                return (self.bound_workdir || same_device)
                    && path.parent() == Some(workdirs)
                    && path
                        .file_name()
                        .and_then(|name| name.to_str())
                        .is_some_and(|name| name.starts_with("workspace-"))
            }
            _ => return false,
        };
        path.as_os_str() == expected.as_os_str()
    }
}

pub(crate) fn upgrade_private_roots(db: &Connection, catalog: &Path) -> Result<(), String> {
    let tx = db.unchecked_transaction().map_err(error)?;
    let receipts = {
        let mut scan = tx.prepare(
            "SELECT r.session_id,r.kind,r.path,r.file_key,
                    EXISTS(SELECT 1 FROM workspaces w JOIN session_workdirs USING(workspace_id)
                           WHERE w.canonical_root=r.path AND w.owner_session_id=r.session_id)
             FROM storage_private_roots r JOIN session_catalog USING(session_id)
             WHERE r.file_key GLOB '[0-9]*:*'
               AND NOT EXISTS(SELECT 1 FROM session_cleanup_directory_identity d
                              WHERE d.path=r.path AND (d.session_id!=r.session_id OR d.file_key IS NOT r.file_key))"
        ).map_err(error)?;
        let rows = scan
            .query_map([], |row| {
                Ok(Receipt {
                    session: row.get(0)?,
                    kind: row.get(1)?,
                    path: row.get(2)?,
                    key: row.get(3)?,
                    bound_workdir: row.get(4)?,
                })
            })
            .map_err(error)?;
        rows.collect::<Result<Vec<_>, _>>().map_err(error)?
    };
    if receipts.is_empty() {
        return Ok(());
    }
    let runtime = catalog.parent().ok_or("storage_runtime_unavailable")?;
    let anchor = File::options()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
        .open(runtime)
        .map_err(error)?;
    let Some(volume) = macos::volume_uuid(&anchor).map_err(error)? else {
        return Ok(());
    };
    let device = anchor.metadata().map_err(error)?.dev() as libc::dev_t;
    let workdirs = runtime
        .canonicalize()
        .map_err(error)?
        .join("session-workdirs");
    let mut evidence: HashMap<_, HashSet<_>> = HashMap::new();
    let mut verified = Vec::new();
    for receipt in receipts {
        let Some((previous, inode)) = receipt.legacy_key() else {
            continue;
        };
        if !receipt.owned_path(runtime, &workdirs, previous == device) {
            continue;
        }
        // Compare the opened leaf to the runtime volume and the ORIGINAL inode.
        // Never pin a newly observed identity just because its path matches.
        let key = macos::persistent_key(volume, inode);
        let path = Path::new(&receipt.path);
        if let Ok(Some(_)) = access(runtime, path, Action::Verify(&key)) {
            evidence.entry(previous).or_default().insert(inode);
            verified.push((receipt, previous, key));
        }
    }
    for (receipt, previous, key) in verified {
        if previous != device && evidence[&previous].len() < 2 {
            continue;
        }
        let args = params![receipt.session, receipt.path, receipt.key, key];
        tx.execute(
            "UPDATE storage_private_roots SET file_key=?4
                    WHERE session_id=?1 AND path=?2 AND file_key=?3",
            args,
        )
        .map_err(error)?;
        tx.execute(
            "UPDATE session_cleanup_directory_identity SET file_key=?4
                    WHERE session_id=?1 AND path=?2 AND file_key=?3",
            args,
        )
        .map_err(error)?;
    }
    tx.commit().map_err(error)
}
