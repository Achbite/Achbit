//! A user-approved write to tag entries only. Bind the repository before
//! approval; pin the same directories until this command's job is reaped.
use super::*;
use crate::file_access::GitTagGrant;
use std::fmt::Write;
#[cfg(feature = "windows-mxc")]
mod transaction;
#[cfg(feature = "windows-mxc")]
pub(crate) use transaction::TagTransaction;

pub(in super::super) fn call_name() -> Result<String, String> {
    let mut id = windows_sys::core::GUID::default();
    // Fail closed rather than issue a repeated identity if UUID creation fails.
    let status = unsafe { windows_sys::Win32::System::Rpc::UuidCreate(&mut id) };
    if status != 0 {
        return Err(format!("Create one-call tag capability: {status}"));
    }
    let mut s = format!(
        "Achbit.GitTagCall.{:08x}{:04x}{:04x}",
        id.data1, id.data2, id.data3
    );
    for b in id.data4 {
        write!(s, "{b:02x}").unwrap();
    }
    Ok(s)
}

fn pin(metadata: &Path, for_write: bool) -> Result<(Vec<Handle>, Vec<String>), String> {
    let project = metadata.parent().ok_or("Missing bound project")?;
    if metadata.file_name().and_then(|s| s.to_str()) != Some(".git") || !project.is_absolute() {
        return Err("Not an ordinary bound repository".into());
    }
    let leaf = metadata.join("refs/tags");
    let mut pins = Vec::new();
    let mut ids = Vec::new();
    for path in leaf
        .ancestors()
        .filter(|p| p.parent().is_some())
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
    {
        // Metadata-only opens do not participate in delete sharing on Windows.
        // Directory traversal is enough to hold a real no-delete-share pin;
        // these Host-side handles neither list parents nor grant child access.
        let mut access = FILE_TRAVERSE | FILE_READ_ATTRIBUTES;
        if for_write && path == leaf {
            access |= READ_CONTROL | WRITE_DAC;
        }
        let h = unsafe {
            CreateFileW(
                wide(path).as_ptr(),
                access,
                FILE_SHARE_READ | FILE_SHARE_WRITE,
                null(),
                OPEN_EXISTING,
                FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT,
                null_mut(),
            )
        };
        if h == INVALID_HANDLE_VALUE {
            return Err(error("Pin tag directory chain"));
        }
        let h = Handle(h);
        let mut attr = FILE_ATTRIBUTE_TAG_INFO::default();
        if unsafe {
            GetFileInformationByHandleEx(
                h.0,
                FileAttributeTagInfo,
                (&mut attr as *mut FILE_ATTRIBUTE_TAG_INFO).cast(),
                std::mem::size_of_val(&attr) as u32,
            )
        } == 0
            || attr.FileAttributes & FILE_ATTRIBUTE_REPARSE_POINT != 0
            || attr.FileAttributes & FILE_ATTRIBUTE_DIRECTORY == 0
        {
            return Err("Tag directory chain is redirected or unavailable".into());
        }
        if path.starts_with(project) {
            let mut info = FILE_ID_INFO::default();
            if unsafe {
                GetFileInformationByHandleEx(
                    h.0,
                    FileIdInfo,
                    (&mut info as *mut FILE_ID_INFO).cast(),
                    std::mem::size_of_val(&info) as u32,
                )
            } == 0
            {
                return Err(error("Identify bound tag directory"));
            }
            let mut id = format!("{:016x}", info.VolumeSerialNumber);
            for b in info.FileId.Identifier {
                write!(id, "{b:02x}").unwrap();
            }
            ids.push(id);
        }
        pins.push(h);
    }
    if ids.len() != 4 {
        return Err("Cannot identify all four bound directories".into());
    }
    Ok((pins, ids))
}

pub fn capture_tag_grant(metadata: &Path) -> Result<GitTagGrant, String> {
    let (_pins, directory_ids) = pin(metadata, false)?;
    Ok(GitTagGrant {
        metadata: metadata.to_owned(),
        directory_ids,
        creation: None,
    })
}

pub(in super::super) struct TagLease {
    pins: Vec<Handle>,
    entry: Entry,
}
impl TagLease {
    pub(in super::super) fn install(
        grant: &GitTagGrant,
        cap: PSID,
        token: HANDLE,
        state: &State,
    ) -> Result<Self, String> {
        if grant.creation.is_some() {
            return Err(
                "A create-only tag transaction cannot become an LPAC directory lease".into(),
            );
        }
        let (pins, ids) = pin(&grant.metadata, true)?;
        if ids != grant.directory_ids {
            return Err("The approved tag directory identity changed".into());
        }
        let entry = Entry {
            path: grant.metadata.join("refs/tags"),
            sid: sid_string(cap)?,
            propagate: false,
        };
        let lease = Self { pins, entry };
        let _lock = AclLock::acquire_for_launch(state.cancellation.as_ref())?;
        // Ledger first: after an unclean worker exit this unique SID is never
        // issued again, and reset can remove its residual ACE. No broad restore.
        state.record(lease.entry.clone())?;
        let mask = FILE_ADD_FILE | FILE_DELETE_CHILD;
        let applied = edit(
            lease.pins.last().unwrap().0,
            cap,
            GRANT_ACCESS,
            mask,
            NO_INHERITANCE,
            false,
        )
        .and_then(|()| {
            if RuntimeAccess::new(token)?.allows(&lease.entry.path, mask)? {
                Ok(())
            } else {
                Err("Tag entry rights were not effective".into())
            }
        });
        if let Err(cause) = applied {
            return match lease.release(state) {
                Ok(()) => Err(cause),
                Err(e) => Err(format!("{cause}; tag lease cleanup: {e}")),
            };
        }
        Ok(lease)
    }
    pub(in super::super) fn release(self, state: &State) -> Result<(), String> {
        let _lock = AclLock::acquire()?;
        let s = sid(&self.entry.sid)?;
        edit(
            self.pins.last().unwrap().0,
            s.0,
            REVOKE_ACCESS,
            0,
            NO_INHERITANCE,
            false,
        )?;
        state.forget_entry(&self.entry)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pinned_directory_cannot_move_and_a_replacement_needs_another_decision() {
        let root = std::env::temp_dir().join(call_name().unwrap());
        let metadata = root.join(".git");
        let tags = metadata.join("refs/tags");
        std::fs::create_dir_all(&tags).unwrap();
        let metadata = metadata.canonicalize().unwrap();
        let before = capture_tag_grant(&metadata).unwrap();
        let kept = tags.with_file_name("saved-fixture-tags");
        let (handles, ids) = pin(&metadata, false).unwrap();
        assert_eq!(ids, before.directory_ids);
        assert!(std::fs::rename(&tags, &kept).is_err());
        drop(handles);
        std::fs::rename(&tags, &kept).unwrap();
        std::fs::create_dir(&tags).unwrap();
        let replaced = capture_tag_grant(&metadata).unwrap();
        assert_eq!(&replaced.directory_ids[..3], &before.directory_ids[..3]);
        assert_ne!(replaced.directory_ids[3], before.directory_ids[3]);
        assert_ne!(call_name().unwrap(), call_name().unwrap());
        std::fs::remove_dir_all(root).unwrap();
    }
}
