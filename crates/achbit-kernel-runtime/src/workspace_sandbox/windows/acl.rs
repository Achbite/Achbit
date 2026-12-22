//! Capability-scoped ACEs. A grant is written only when the suspended child's
//! actual token lacks the access; afterwards the ACE stays and later invocations
//! with the same admitted path reuse it without walking the tree again. Remove
//! only our SIDs, never restore a stale copy of someone else's DACL.
use super::os::*;
use super::profile::sid_string;
use super::state::{Entry, State};
use super::windows_policy::{Access, Grant};
use crate::executors::KernelCancellationToken;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::ptr::{null, null_mut};
use std::sync::Mutex;
use windows_sys::Win32::{
    Foundation::*,
    Security::{Authorization::*, *},
    Storage::FileSystem::*,
    System::{SystemServices::SECURITY_DESCRIPTOR_REVISION, Threading::*},
};

const READ: u32 = FILE_GENERIC_READ | FILE_GENERIC_EXECUTE;
const TRAVERSE: u32 = FILE_TRAVERSE | FILE_READ_ATTRIBUTES;
// Delete the admitted objects, without extending authority through their parent.
const WRITE: u32 =
    FILE_WRITE_DATA | FILE_APPEND_DATA | FILE_WRITE_EA | FILE_WRITE_ATTRIBUTES | DELETE;

/// Optional paths this process could not grant: not retried or reported again.
static UNGRANTABLE: Mutex<Option<HashSet<PathBuf>>> = Mutex::new(None);

mod tag_lease;
#[cfg(feature = "windows-mxc")]
pub(crate) use tag_lease::TagTransaction;
mod tree;
pub use tag_lease::capture_tag_grant;
pub(super) use tag_lease::{call_name, TagLease};

/// Make every grant effective for the suspended child's token. Returns warnings
/// for skipped optional grants (each reported once per process).
pub(super) fn ensure(
    grants: &[(&Grant, PSID)],
    token: HANDLE,
    state: &State,
) -> Result<Vec<String>, String> {
    let runtime = RuntimeAccess::new(token)?;
    let mut lock = None;
    let mut warnings = Vec::new();
    for (grant, sid) in grants {
        state.check_launch()?;
        let skipped = |reason: String, warnings: &mut Vec<String>| {
            let mut known = UNGRANTABLE
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if known
                .get_or_insert_with(HashSet::new)
                .insert(grant.path.clone())
                && grant.access != Access::Traverse
            {
                warnings.push(format!(
                    "Skipped optional sandbox read access to {}: {reason}",
                    crate::file_access::process_visible_path(&grant.path).display()
                ));
            }
        };
        if grant.optional
            && UNGRANTABLE
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .as_ref()
                .is_some_and(|known| known.contains(&grant.path))
        {
            continue;
        }
        match std::fs::metadata(&grant.path) {
            Ok(_) => {}
            Err(error)
                if error.kind() == std::io::ErrorKind::NotFound
                    && matches!(grant.access, Access::Read | Access::Traverse) =>
            {
                continue
            }
            Err(error) if grant.optional => {
                skipped(error.to_string(), &mut warnings);
                continue;
            }
            Err(error) => {
                return Err(format!(
                    "Inspect sandbox path {}: {error}",
                    grant.path.display()
                ))
            }
        };
        let mask = match grant.access {
            Access::Read => READ,
            Access::Traverse => TRAVERSE,
            Access::Write => READ | WRITE,
            Access::GitDirectory => {
                return Err("A tag grant requires its own one-call lease".into())
            }
        };
        // A normal user's Everyone/Users/AAP access is not proof of LPAC access.
        // Query the suspended child, including its package claims and capabilities.
        let satisfied = runtime.allows(&grant.path, mask);
        match satisfied {
            Ok(true) => continue,
            Ok(false) => {}
            Err(error) if grant.optional => {
                skipped(error, &mut warnings);
                continue;
            }
            Err(error) => return Err(error),
        }
        if lock.is_none() {
            lock = Some(AclLock::acquire_for_launch(state.cancellation.as_ref())?);
            // Another worker may have completed this same tree while we waited.
            if matches!(runtime.allows(&grant.path, mask), Ok(true)) {
                continue;
            }
        }
        let handle = match open_for_dacl(&grant.path) {
            Ok(handle) => handle,
            Err(error) if grant.optional => {
                skipped(error, &mut warnings);
                continue;
            }
            Err(error) => return Err(error),
        };
        let propagate = grant.access != Access::Traverse;
        if !grant.ephemeral {
            state.record(Entry {
                path: grant.path.clone(),
                sid: sid_string(*sid)?,
                propagate,
            })?;
        }
        let applied = if propagate {
            tree::update_checked(&grant.path, *sid, Some(mask), || state.check_launch())
        } else {
            edit(handle.0, *sid, GRANT_ACCESS, mask, NO_INHERITANCE, false)
        };
        match applied {
            Ok(()) => {}
            Err(error) if error == super::LAUNCH_CANCELLED => return Err(error),
            Err(error) => {
                let error = format!("Grant sandbox path {}: {error}", grant.path.display());
                if !grant.optional {
                    return Err(error);
                }
                skipped(error, &mut warnings);
            }
        }
    }
    Ok(warnings)
}

/// Remove one recorded ACE (allow or deny) for exactly this SID.
pub(super) fn revoke(entry: &Entry) -> Result<(), String> {
    if !entry.path.try_exists().map_err(|e| e.to_string())? {
        return Ok(());
    }
    let sid = sid(&entry.sid)?;
    if entry.propagate {
        return tree::update(&entry.path, sid.0, None)
            .map_err(|error| format!("Revoke sandbox grant {}: {error}", entry.path.display()));
    }
    let handle = open_for_dacl(&entry.path)?;
    edit(handle.0, sid.0, REVOKE_ACCESS, 0, NO_INHERITANCE, false)
        .map_err(|error| format!("Revoke sandbox grant {}: {error}", entry.path.display()))
}

/// Serialize DACL edits with other processes, revoking parents first so their
/// inherited ACEs leave the subtree before child entries are processed.
pub(super) fn revoke_all(entries: &mut [Entry]) -> Vec<(Entry, String)> {
    let _lock = match AclLock::acquire() {
        Ok(lock) => lock,
        Err(error) => {
            return entries
                .iter()
                .map(|entry| (entry.clone(), error.clone()))
                .collect()
        }
    };
    entries.sort_by_key(|entry| entry.path.components().count());
    entries
        .iter()
        .filter_map(|entry| revoke(entry).err().map(|error| (entry.clone(), error)))
        .collect()
}

fn open_acl_handle(path: &Path, access: u32) -> std::io::Result<Handle> {
    use std::os::windows::{fs::OpenOptionsExt, io::IntoRawHandle};

    // The standard library opens absolute long paths in Win32 verbatim form.
    // Keep the same share flags and directory semantics as the ACL edit path.
    std::fs::OpenOptions::new()
        .access_mode(access)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
        .open(path)
        .map(|file| Handle(file.into_raw_handle()))
}

fn open_for_dacl(path: &Path) -> Result<Handle, String> {
    open_acl_handle(path, READ_CONTROL | WRITE_DAC).map_err(|error| {
        format!(
            "Open sandbox ACL {} (the current user must be able to grant this resource): {error}",
            path.display()
        )
    })
}

// GetSecurityInfo(SE_FILE_OBJECT) reconstructs inherited flags on legacy
// ACLs. After changing a parent it can even report an untouched child as
// protected. Read the stored descriptor before editing or comparing it.
fn stored_descriptor(handle: HANDLE) -> Result<Vec<u32>, String> {
    let mut buffer = vec![0u32; 256];
    loop {
        let mut needed = 0;
        let len = (buffer.len() * 4) as u32;
        if unsafe {
            GetKernelObjectSecurity(
                handle,
                DACL_SECURITY_INFORMATION,
                buffer.as_mut_ptr().cast(),
                len,
                &mut needed,
            )
        } != 0
        {
            return Ok(buffer);
        }
        if unsafe { GetLastError() } != ERROR_INSUFFICIENT_BUFFER || needed <= len {
            return Err(error("Read stored DACL"));
        }
        buffer.resize((needed as usize).div_ceil(4), 0);
    }
}

fn stored_acl(sd: PSECURITY_DESCRIPTOR) -> Result<*mut ACL, String> {
    let (mut present, mut defaulted, mut acl) = (0, 0, null_mut());
    if unsafe { GetSecurityDescriptorDacl(sd, &mut present, &mut acl, &mut defaulted) } == 0
        || present == 0
    {
        return Err(error("Read stored DACL entries"));
    }
    Ok(acl)
}

fn trustee(sid: PSID) -> TRUSTEE_W {
    TRUSTEE_W {
        pMultipleTrustee: null_mut(),
        MultipleTrusteeOperation: NO_MULTIPLE_TRUSTEE,
        TrusteeForm: TRUSTEE_IS_SID,
        TrusteeType: TRUSTEE_IS_UNKNOWN,
        ptstrName: sid.cast(),
    }
}

fn edit(
    handle: HANDLE,
    sid: PSID,
    mode: ACCESS_MODE,
    mask: u32,
    inheritance: u32,
    propagate: bool,
) -> Result<(), String> {
    let mut buffer = stored_descriptor(handle)?;
    let descriptor = buffer.as_mut_ptr().cast();
    let acl = stored_acl(descriptor)?;
    // A null DACL grants unrestricted access and cannot express a read boundary.
    if acl.is_null() {
        return Err("The path has no discretionary access control list".into());
    }
    let entry = EXPLICIT_ACCESS_W {
        grfAccessPermissions: mask,
        grfAccessMode: mode,
        grfInheritance: inheritance,
        Trustee: trustee(sid),
    };
    let mut updated = null_mut();
    code("Build sandbox ACL", unsafe {
        SetEntriesInAclW(1, &entry, acl, &mut updated)
    })?;
    let _updated = Local(updated.cast());
    if !propagate {
        return set_directory_metadata_dacl(handle, updated, descriptor);
    }
    code("Apply sandbox ACL", unsafe {
        SetSecurityInfo(
            handle,
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION,
            null_mut(),
            null_mut(),
            updated,
            null_mut(),
        )
    })
}

// SetSecurityInfo propagates every existing inheritable ACE, even when the new
// ACE is not inheritable. Set only this directory's DACL through the native
// handle API, preserving inherited entries and the current protection state.
// MAXIMUM_ALLOWED handles also suppress propagation, but request DELETE access
// and conflict with ordinary open working-directory handles.
fn set_directory_metadata_dacl(
    handle: HANDLE,
    acl: *mut ACL,
    original: PSECURITY_DESCRIPTOR,
) -> Result<(), String> {
    #[link(name = "ntdll")]
    unsafe extern "system" {
        fn NtSetSecurityObject(
            handle: HANDLE,
            information: u32,
            descriptor: PSECURITY_DESCRIPTOR,
        ) -> i32;
    }
    let mut descriptor: SECURITY_DESCRIPTOR = unsafe { std::mem::zeroed() };
    let pointer = (&mut descriptor as *mut SECURITY_DESCRIPTOR).cast();
    if unsafe { InitializeSecurityDescriptor(pointer, SECURITY_DESCRIPTOR_REVISION) } == 0
        || unsafe { SetSecurityDescriptorDacl(pointer, 1, acl, 0) } == 0
    {
        return Err(error("Build ancestor metadata DACL"));
    }
    let mut control = 0;
    let mut revision = 0;
    let mask = SE_DACL_AUTO_INHERITED | SE_DACL_AUTO_INHERIT_REQ | SE_DACL_PROTECTED;
    if unsafe { GetSecurityDescriptorControl(original, &mut control, &mut revision) } == 0 {
        return Err(error("Read directory DACL inheritance flags"));
    }
    // AUTO_INHERITED describes the stored DACL. On a native set it also
    // needs AUTO_INHERIT_REQ in the input, or Windows clears it on disk.
    let mut input = control & mask;
    if input & SE_DACL_AUTO_INHERITED != 0 {
        input |= SE_DACL_AUTO_INHERIT_REQ;
    }
    if unsafe { SetSecurityDescriptorControl(pointer, mask, input) } == 0 {
        return Err(error("Preserve directory DACL inheritance flags"));
    }
    let status = unsafe { NtSetSecurityObject(handle, DACL_SECURITY_INFORMATION, pointer) };
    if status < 0 {
        Err(format!(
            "Apply ancestor metadata DACL: NTSTATUS {status:#x}"
        ))
    } else {
        Ok(())
    }
}

// Use the real child token: Store runtime access also depends on package claims.
// AccessCheck preserves LPAC restrictions and handles inherited deny ACEs that
// GetEffectiveRightsFromAcl rejects as ERROR_INVALID_ACL. Never impersonate the
// child on the worker thread while changing ACLs.
struct RuntimeAccess(Handle);

#[cfg(feature = "debug-git-verifier")]
pub(super) fn check_verifier_stage(
    token: HANDLE,
    stage: &Path,
    quarantine: &Path,
) -> Result<(), String> {
    let token = RuntimeAccess::new(token)?;
    let private = |path: &Path| -> Result<(), String> {
        for right in [
            FILE_READ_DATA,
            FILE_WRITE_DATA,
            FILE_APPEND_DATA,
            FILE_DELETE_CHILD,
            DELETE,
            WRITE_DAC,
            WRITE_OWNER,
        ] {
            if token.allows(path, right)? {
                return Err("Offline verifier has unexpected access to a controller path".into());
            }
        }
        Ok(())
    };
    private(stage)?;
    for entry in std::fs::read_dir(stage).map_err(|e| e.to_string())? {
        let path = entry.map_err(|e| e.to_string())?.path();
        if path != quarantine {
            private(&path)?;
        }
    }
    Ok(())
}

impl RuntimeAccess {
    fn new(token: HANDLE) -> Result<Self, String> {
        let mut impersonation = null_mut();
        if unsafe { DuplicateToken(token, SecurityIdentification, &mut impersonation) } == 0 {
            return Err(error("Duplicate LPAC token for runtime access checks"));
        }
        Ok(Self(Handle(impersonation)))
    }

    /// Whether the child token holds every right in `mask` on this path. Ask for
    /// exact rights: MAXIMUM_ALLOWED does not reflect the AppContainer check.
    fn allows(&self, path: &Path, mask: u32) -> Result<bool, String> {
        self.check(path, mask)
            .map_err(|error| format!("Check LPAC runtime access {}: {error}", path.display()))
    }

    fn check(&self, path: &Path, mask: u32) -> Result<bool, String> {
        let handle = open_acl_handle(path, READ_CONTROL)
            .map_err(|e| format!("Open runtime path DACL: {e}"))?;
        let (mut descriptor, mut acl) = (null_mut(), null_mut());
        code("Read runtime path DACL", unsafe {
            GetSecurityInfo(
                handle.0,
                SE_FILE_OBJECT,
                OWNER_SECURITY_INFORMATION | GROUP_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
                null_mut(),
                null_mut(),
                &mut acl,
                null_mut(),
                &mut descriptor,
            )
        })?;
        let _descriptor = Local(descriptor);
        if acl.is_null() {
            return Err("The path has no discretionary access control list".into());
        }
        let mapping = GENERIC_MAPPING {
            GenericRead: FILE_GENERIC_READ,
            GenericWrite: FILE_GENERIC_WRITE,
            GenericExecute: FILE_GENERIC_EXECUTE,
            GenericAll: FILE_ALL_ACCESS,
        };
        let mut privileges: PRIVILEGE_SET = unsafe { std::mem::zeroed() };
        let mut length = std::mem::size_of_val(&privileges) as u32;
        let (mut rights, mut allowed) = (0, 0);
        if unsafe {
            AccessCheck(
                descriptor,
                self.0 .0,
                mask,
                &mapping,
                &mut privileges,
                &mut length,
                &mut rights,
                &mut allowed,
            )
        } == 0
        {
            return Err(error("Evaluate runtime access"));
        }
        Ok(allowed != 0 && rights & mask == mask)
    }
}

// The Host and standalone support/reset commands can share this state across
// processes. Serialize DACL and ledger changes, never Shell execution. Windows
// mutexes are recursive on the owning thread, so recording can reuse the lock.
pub(super) struct AclLock(Handle);
impl AclLock {
    pub(super) fn acquire() -> Result<Self, String> {
        Self::acquire_for_launch(None)
    }

    pub(super) fn check(cancel: Option<&KernelCancellationToken>) -> Result<(), String> {
        if cancel.is_some_and(KernelCancellationToken::is_cancelled) {
            return Err(super::LAUNCH_CANCELLED.into());
        }
        Ok(())
    }

    pub(super) fn acquire_for_launch(
        cancel: Option<&KernelCancellationToken>,
    ) -> Result<Self, String> {
        let handle = unsafe {
            CreateMutexW(
                null(),
                0,
                wide(r"Local\Achbit.WorkspaceSandbox.Acl").as_ptr(),
            )
        };
        if handle.is_null() {
            return Err(error("Create sandbox ACL mutex"));
        }
        Self::wait(Handle(handle), cancel)
    }

    fn wait(handle: Handle, cancel: Option<&KernelCancellationToken>) -> Result<Self, String> {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        loop {
            Self::check(cancel)?;
            let remaining = deadline.saturating_duration_since(std::time::Instant::now());
            let slice = if cancel.is_some() { 100 } else { 30_000 };
            let result =
                unsafe { WaitForSingleObject(handle.0, (remaining.as_millis() as u32).min(slice)) };
            match result {
                WAIT_OBJECT_0 | WAIT_ABANDONED => {
                    let lock = Self(handle);
                    Self::check(cancel)?;
                    return Ok(lock);
                }
                WAIT_TIMEOUT if std::time::Instant::now() < deadline => continue,
                _ => return Err(format!("Acquire sandbox ACL mutex: wait result {result}")),
            }
        }
    }
}
impl Drop for AclLock {
    fn drop(&mut self) {
        unsafe {
            ReleaseMutex(self.0 .0);
        }
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    #[test]
    fn contended_launch_observes_cancellation_without_touching_the_global_mutex() {
        let token = KernelCancellationToken::default();
        let worker_token = token.clone();
        let name = wide(&format!("Local\\Achbit.test.{}", random_text()));
        let held = unsafe { CreateMutexW(null(), 1, name.as_ptr()) };
        assert!(!held.is_null());
        let guard = AclLock(Handle(held));
        let (send, recv) = std::sync::mpsc::channel();
        let worker = std::thread::spawn(move || {
            let handle = unsafe { CreateMutexW(null(), 0, name.as_ptr()) };
            assert!(!handle.is_null());
            send.send(()).unwrap();
            AclLock::wait(Handle(handle), Some(&worker_token)).err()
        });
        recv.recv().unwrap();
        std::thread::sleep(std::time::Duration::from_millis(150));
        token.cancel();
        let started = std::time::Instant::now();
        assert!(worker.join().unwrap().unwrap().contains("cancelled"));
        assert!(started.elapsed() < std::time::Duration::from_secs(3));
        drop(guard);
    }

    pub(in super::super) fn contains_sid(path: &Path, sid_text: &str) -> bool {
        let wanted = sid(sid_text).unwrap();
        let (mut descriptor, mut acl) = (null_mut(), null_mut());
        code("Read test DACL", unsafe {
            GetNamedSecurityInfoW(
                wide(path).as_ptr(),
                SE_FILE_OBJECT,
                DACL_SECURITY_INFORMATION,
                null_mut(),
                null_mut(),
                &mut acl,
                null_mut(),
                &mut descriptor,
            )
        })
        .unwrap();
        let _owner = Local(descriptor);
        for index in 0..unsafe { (*acl).AceCount } {
            let mut ace = null_mut();
            assert_ne!(unsafe { GetAce(acl, u32::from(index), &mut ace) }, 0);
            let ace = unsafe { &*ace.cast::<ACCESS_ALLOWED_ACE>() };
            // These test directories use ordinary allow/deny ACE layouts.
            if matches!(ace.Header.AceType, 0 | 1)
                && unsafe { EqualSid((&ace.SidStart as *const u32).cast_mut().cast(), wanted.0) }
                    != 0
            {
                return true;
            }
        }
        false
    }

    #[test]
    fn tree_reset_preserves_flags_ace_order_and_a_foreign_change() {
        fn dacl(path: &Path) -> (u16, Vec<Vec<u8>>) {
            let handle = open_acl_handle(path, READ_CONTROL).unwrap();
            let (mut acl, mut sd) = (null_mut(), null_mut());
            code("Read fixture DACL", unsafe {
                GetSecurityInfo(
                    handle.0,
                    SE_FILE_OBJECT,
                    DACL_SECURITY_INFORMATION,
                    null_mut(),
                    null_mut(),
                    &mut acl,
                    null_mut(),
                    &mut sd,
                )
            })
            .unwrap();
            let _local = Local(sd);
            let (mut flags, mut revision) = (0, 0);
            assert_ne!(
                unsafe { GetSecurityDescriptorControl(sd, &mut flags, &mut revision) },
                0
            );
            let mut aces = Vec::new();
            for i in 0..u32::from(unsafe { (*acl).AceCount }) {
                let mut p = null_mut();
                assert_ne!(unsafe { GetAce(acl, i, &mut p) }, 0);
                aces.push(
                    unsafe {
                        std::slice::from_raw_parts(
                            p.cast::<u8>(),
                            (*p.cast::<ACE_HEADER>()).AceSize as usize,
                        )
                    }
                    .to_vec(),
                );
            }
            (flags, aces)
        }
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("project");
        let sub = root.join("a");
        let file = sub.join("seed");
        let changed = root.join("edited");
        std::fs::create_dir_all(&sub).unwrap();
        let private = root.join("private");
        std::fs::create_dir(&private).unwrap();
        // The creating user's default ACL can make *all* children protected.
        // Explicitly set up one inheriting and one protected branch.
        for (p, protection) in [
            (&sub, UNPROTECTED_DACL_SECURITY_INFORMATION),
            (&private, PROTECTED_DACL_SECURITY_INFORMATION),
        ] {
            let h = open_for_dacl(p).unwrap();
            let mut sd = null_mut();
            let mut acl = null_mut();
            code("Read fixture", unsafe {
                GetSecurityInfo(
                    h.0,
                    SE_FILE_OBJECT,
                    DACL_SECURITY_INFORMATION,
                    null_mut(),
                    null_mut(),
                    &mut acl,
                    null_mut(),
                    &mut sd,
                )
            })
            .unwrap();
            let _owned = Local(sd);
            code("Prepare fixture", unsafe {
                SetSecurityInfo(
                    h.0,
                    SE_FILE_OBJECT,
                    DACL_SECURITY_INFORMATION | protection,
                    null_mut(),
                    null_mut(),
                    acl,
                    null_mut(),
                )
            })
            .unwrap();
        }
        let protected_before = dacl(&private);
        assert_ne!(protected_before.0 & SE_DACL_PROTECTED, 0);
        assert_eq!(dacl(&sub).0 & SE_DACL_PROTECTED, 0);
        for p in [&file, &changed] {
            std::fs::write(p, "ok").unwrap();
        }
        let caps = super::super::profile::Capabilities::derive(&[
            format!("Achbit.test.Read.{}", random_text()),
            format!("Achbit.test.Independent.{}", random_text()),
        ])
        .unwrap();
        let owned = sid_string(caps.sid(0)).unwrap();
        let outside = tmp.path().join("outside");
        std::fs::write(&outside, "outside").unwrap();
        std::fs::hard_link(&outside, sub.join("linked")).unwrap();
        let before = [&root, &sub, &file, &outside].map(|p| dacl(p));
        // Interrupt a real walk, then retry. Partial leaves are covered by
        // the same reset ledger but the root must not advertise completion.
        let mut checks = 0;
        let interrupted = tree::update_checked(&root, caps.sid(0), Some(READ), || {
            checks += 1;
            if checks == 4 {
                Err("cancelled".to_string())
            } else {
                Ok(())
            }
        });
        assert_eq!(interrupted.unwrap_err(), "cancelled");
        assert_eq!(dacl(&root), before[0]);
        assert_eq!(dacl(&outside), before[3]);
        tree::update(&root, caps.sid(0), Some(READ)).unwrap();
        assert_eq!(dacl(&outside), before[3]);
        assert!(tree::update(&outside, caps.sid(0), Some(READ)).is_err());
        assert_eq!(protected_before, dacl(&private));
        for p in [&root, &sub, &file, &changed] {
            assert!(
                contains_sid(p, &owned),
                "missing grant on {:?} (control {:#x})",
                p.file_name(),
                dacl(p).0
            );
        }
        let later = sub.join("created-later");
        std::fs::write(&later, "new").unwrap();
        assert!(contains_sid(&later, &owned));
        let h = open_for_dacl(&changed).unwrap();
        edit(h.0, caps.sid(1), GRANT_ACCESS, READ, NO_INHERITANCE, false).unwrap();
        drop(h);
        tree::update(&root, caps.sid(0), None).unwrap();
        assert_eq!(before, [&root, &sub, &file, &outside].map(|p| dacl(p)));
        assert!(contains_sid(&changed, &sid_string(caps.sid(1)).unwrap()));
        for p in [&changed, &later] {
            assert!(!contains_sid(p, &owned));
        }
        tree::update(&root, caps.sid(0), None).unwrap();
        assert_eq!(before, [&root, &sub, &file, &outside].map(|p| dacl(p)));
    }

    #[test]
    fn noninheriting_grant_keeps_directory_inheritance_state() {
        fn flags(h: HANDLE) -> u16 {
            let mut sd = null_mut();
            code("read DACL", unsafe {
                GetSecurityInfo(
                    h,
                    SE_FILE_OBJECT,
                    DACL_SECURITY_INFORMATION,
                    null_mut(),
                    null_mut(),
                    null_mut(),
                    null_mut(),
                    &mut sd,
                )
            })
            .unwrap();
            let _owned = Local(sd.cast());
            let mut c = 0;
            let mut rev = 0;
            assert_ne!(
                unsafe { GetSecurityDescriptorControl(sd, &mut c, &mut rev) },
                0
            );
            c & (SE_DACL_AUTO_INHERITED | SE_DACL_AUTO_INHERIT_REQ | SE_DACL_PROTECTED)
        }
        let p = std::env::temp_dir().join(format!("achbit-meta-flags-{}", random_text()));
        let child = p.join("tags");
        let descendant = child.join("nested");
        std::fs::create_dir_all(&descendant).unwrap();
        let caps = super::super::profile::Capabilities::derive(&[
            format!("Achbit.test.Flags.{}", random_text()),
            format!("Achbit.test.FixtureRead.{}", random_text()),
        ])
        .unwrap();
        // Match a real workspace: a previously admitted inheritable read ACE
        // was propagated to its existing child, setting AUTO_INHERITED there.
        let parent = open_for_dacl(&p).unwrap();
        edit(
            parent.0,
            caps.sid(1),
            GRANT_ACCESS,
            READ,
            SUB_CONTAINERS_AND_OBJECTS_INHERIT,
            true,
        )
        .unwrap();
        drop(parent);
        let h = open_for_dacl(&child).unwrap();
        let before = flags(h.0);
        assert_ne!(before & SE_DACL_AUTO_INHERITED, 0);
        edit(
            h.0,
            caps.sid(0),
            GRANT_ACCESS,
            FILE_ADD_FILE,
            NO_INHERITANCE,
            false,
        )
        .unwrap();
        assert_eq!(flags(h.0), before);
        let call_sid = sid_string(caps.sid(0)).unwrap();
        assert!(contains_sid(&child, &call_sid));
        assert!(!contains_sid(&descendant, &call_sid));
        edit(h.0, caps.sid(0), REVOKE_ACCESS, 0, NO_INHERITANCE, false).unwrap();
        assert_eq!(flags(h.0), before);
        assert!(!contains_sid(&child, &call_sid));
        drop(h);
        std::fs::remove_dir_all(&p).unwrap();
    }

    #[test]
    fn noninheriting_revoke_keeps_an_intervening_acl_edit() {
        let dir = std::env::temp_dir().join(format!("achbit-meta-overlap-{}", random_text()));
        std::fs::create_dir(&dir).unwrap();
        let caps = super::super::profile::Capabilities::derive(&[
            format!("Achbit.test.Lease.{}", random_text()),
            format!("Achbit.test.Other.{}", random_text()),
        ])
        .unwrap();
        let lease = open_for_dacl(&dir).unwrap();
        edit(
            lease.0,
            caps.sid(0),
            GRANT_ACCESS,
            FILE_ADD_FILE,
            NO_INHERITANCE,
            false,
        )
        .unwrap();
        // An independent handle adds a read ACE while the lease is active.
        // Restoring the descriptor saved at acquisition would erase that edit.
        let other = open_for_dacl(&dir).unwrap();
        edit(
            other.0,
            caps.sid(1),
            GRANT_ACCESS,
            READ,
            NO_INHERITANCE,
            false,
        )
        .unwrap();
        drop(other);
        edit(
            lease.0,
            caps.sid(0),
            REVOKE_ACCESS,
            0,
            NO_INHERITANCE,
            false,
        )
        .unwrap();
        assert!(!contains_sid(&dir, &sid_string(caps.sid(0)).unwrap()));
        assert!(contains_sid(&dir, &sid_string(caps.sid(1)).unwrap()));
        drop(lease);
        std::fs::remove_dir(dir).unwrap();
    }

    #[test]
    fn revoking_one_capability_keeps_other_grants() {
        let root = std::env::temp_dir().join(format!("achbit-acl-{}", random_text()));
        std::fs::create_dir(&root).unwrap();
        let path = root.canonicalize().unwrap();
        let capabilities = super::super::profile::Capabilities::derive(&[
            format!("Achbit.test.Write.{}", random_text()),
            format!("Achbit.test.Read.{}", random_text()),
        ])
        .unwrap();
        let (first, second) = (
            sid_string(capabilities.sid(0)).unwrap(),
            sid_string(capabilities.sid(1)).unwrap(),
        );
        for (sid, mask) in [
            (capabilities.sid(0), READ | WRITE),
            (capabilities.sid(1), READ),
        ] {
            let handle = open_for_dacl(&path).unwrap();
            edit(
                handle.0,
                sid,
                GRANT_ACCESS,
                mask,
                SUB_CONTAINERS_AND_OBJECTS_INHERIT,
                true,
            )
            .unwrap();
        }
        assert!(contains_sid(&path, &first) && contains_sid(&path, &second));
        revoke(&Entry {
            path: path.clone(),
            sid: first.clone(),
            propagate: true,
        })
        .unwrap();
        assert!(!contains_sid(&path, &first));
        assert!(contains_sid(&path, &second));
        std::fs::remove_dir_all(root).unwrap();
    }
}
