//! Propagate only our capability, never ask Windows to re-inherit the
//! parent's whole DACL. Keep a directory handle pinned during each walk.
//! A reset always edits the live ACL so unrelated changes survive.
use super::*;
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::os::windows::io::AsRawHandle;
use std::{fs, io};

fn open(path: &Path, directory: bool) -> io::Result<fs::File> {
    // A metadata-only handle does not prevent a directory rename.
    let pin = if directory { FILE_TRAVERSE } else { 0 };
    fs::OpenOptions::new()
        .access_mode(READ_CONTROL | WRITE_DAC | FILE_READ_ATTRIBUTES | pin)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
}

pub(super) fn update(path: &Path, sid: PSID, grant: Option<u32>) -> Result<(), String> {
    update_checked(path, sid, grant, || Ok(()))
}

pub(super) fn update_checked(
    path: &Path,
    sid: PSID,
    grant: Option<u32>,
    mut check: impl FnMut() -> Result<(), String>,
) -> Result<(), String> {
    check()?;
    let meta = fs::symlink_metadata(path).map_err(|e| e.to_string())?;
    let root = open(path, meta.is_dir()).map_err(|e| e.to_string())?;
    let mut stack = Vec::new();
    // The effective access check on the root is the fast path for future
    // launches. Publish it only after the entire pinned subtree was visited.
    let defer = meta.is_dir() && grant.is_some();
    if node(&root, sid, grant, true, defer)? {
        stack.push((
            root.try_clone().map_err(|e| e.to_string())?,
            fs::read_dir(path).map_err(|e| e.to_string())?,
        ));
    }
    let mut failure = None;
    while let Some((_, children)) = stack.last_mut() {
        check()?;
        let Some(entry) = children.next() else {
            stack.pop();
            continue;
        };
        let result = (|| -> Result<_, String> {
            let entry = entry.map_err(|e| e.to_string())?;
            let ty = entry.file_type().map_err(|e| e.to_string())?;
            if ty.is_symlink() {
                return Ok(None);
            }
            let path = entry.path();
            let file = match open(&path, ty.is_dir()) {
                Ok(file) => file,
                Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
                // A child with a private ACL may deny this user WRITE_DAC.
                // Never make it accessible by changing its parent instead.
                Err(e) if grant.is_some() && e.kind() == io::ErrorKind::PermissionDenied => {
                    return Ok(None)
                }
                Err(e) => return Err(format!("Open {}: {e}", path.display())),
            };
            if node(&file, sid, grant, false, false)? {
                Ok(Some((file, fs::read_dir(path).map_err(|e| e.to_string())?)))
            } else {
                Ok(None)
            }
        })();
        match result {
            Ok(Some(next)) => stack.push(next),
            Ok(None) => {}
            Err(e) => {
                failure.get_or_insert(e);
            }
        }
    }
    failure.map_or(Ok(()), Err)?;
    if defer {
        check()?;
        node(&root, sid, grant, true, false)?;
    }
    Ok(())
}

fn node(
    file: &fs::File,
    sid: PSID,
    grant: Option<u32>,
    root: bool,
    validate_only: bool,
) -> Result<bool, String> {
    let h = file.as_raw_handle();
    let meta = file.metadata().map_err(|e| e.to_string())?;
    if meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return if root {
            Err("Refuse redirected capability path".into())
        } else {
            Ok(false)
        };
    }
    if grant.is_some() && !meta.is_dir() {
        let mut info = BY_HANDLE_FILE_INFORMATION::default();
        if unsafe { GetFileInformationByHandle(h, &mut info) } == 0 {
            return Err(error("Check capability file link count"));
        }
        if info.nNumberOfLinks != 1 {
            return if root {
                Err("Refuse a multiply linked capability target".into())
            } else {
                Ok(false)
            };
        }
    }
    let mut descriptor = stored_descriptor(h)?;
    let sd = descriptor.as_mut_ptr().cast();
    let acl = stored_acl(sd)?;
    if acl.is_null() {
        return if root {
            Err("Missing capability DACL".into())
        } else {
            Ok(false)
        };
    }
    let (mut control, mut rev) = (0, 0);
    if unsafe { GetSecurityDescriptorControl(sd, &mut control, &mut rev) } == 0 {
        return Err(error("Read DACL protection"));
    }
    if !root && grant.is_some() && control & SE_DACL_PROTECTED != 0 {
        return Ok(false);
    }
    if validate_only {
        return Ok(meta.is_dir());
    }
    let mut retained = Vec::new();
    let mut found = false;
    let count = unsafe { (*acl).AceCount };
    let mut size = std::mem::size_of::<ACL>();
    for i in 0..u32::from(count) {
        let mut p = null_mut();
        if unsafe { GetAce(acl, i, &mut p) } == 0 {
            return Err(error("Read capability ACE"));
        }
        let header = unsafe { *p.cast::<ACE_HEADER>() };
        let len = u32::from(header.AceSize);
        // This ledger only adds ordinary allow entries. Never erase a deny,
        // callback or object-specific ACE for the same principal.
        if header.AceType == 0 && len >= 16 {
            let other = unsafe { p.cast::<u8>().add(8) }.cast();
            if unsafe { EqualSid(other, sid) } != 0 {
                found = true;
                continue;
            }
        }
        retained.push((p, len, u32::from(header.AceFlags) & INHERITED_ACE != 0));
        size += len as usize;
    }
    if grant.is_none() && !found {
        return Ok(meta.is_dir());
    }
    if grant.is_some() {
        size += 8 + unsafe { GetLengthSid(sid) } as usize;
    }
    if size > u16::MAX as usize {
        return Err("Capability ACL too large".into());
    }
    let mut buf = vec![0u32; size.div_ceil(4)];
    let new = buf.as_mut_ptr().cast::<ACL>();
    let revision = u32::from(unsafe { (*acl).AclRevision });
    if unsafe { InitializeAcl(new, size as u32, revision) } == 0 {
        return Err(error("Initialize capability ACL"));
    }
    let flags = if meta.is_dir() {
        SUB_CONTAINERS_AND_OBJECTS_INHERIT
    } else {
        NO_INHERITANCE
    } | if root { 0 } else { INHERITED_ACE };
    let add = |mask| {
        if unsafe { AddAccessAllowedAceEx(new, revision, flags, mask, sid) } == 0 {
            return Err(error("Append capability ACE"));
        }
        Ok(())
    };
    let mut pending = grant;
    for (ace, len, inherited) in retained {
        if root && inherited {
            if let Some(mask) = pending.take() {
                add(mask)?;
            }
        }
        if unsafe { AddAce(new, revision, u32::MAX, ace, len) } == 0 {
            return Err(error("Preserve existing ACE"));
        }
    }
    if let Some(mask) = pending {
        add(mask)?;
    }
    set_directory_metadata_dacl(h, new, sd)?;
    Ok(meta.is_dir())
}
