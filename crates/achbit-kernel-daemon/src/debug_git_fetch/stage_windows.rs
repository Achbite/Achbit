//! A protected, inheritable owner DACL is installed with directory creation.
use super::*;
use std::ffi::OsString;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use windows_sys::Win32::{
    Foundation::LocalFree,
    Security::{
        Authorization::{ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1},
        SECURITY_ATTRIBUTES,
    },
    Storage::FileSystem::CreateDirectoryW,
    System::Com::CoTaskMemFree,
    UI::Shell::{FOLDERID_LocalAppData, SHGetKnownFolderPath},
};

pub(super) fn validate_parent(parent: &Path) -> Res<()> {
    let mut raw = std::ptr::null_mut();
    if unsafe { SHGetKnownFolderPath(&FOLDERID_LocalAppData, 0, std::ptr::null_mut(), &mut raw) }
        < 0
        || raw.is_null()
    {
        unsafe {
            CoTaskMemFree(raw.cast());
        }
        return Err("git_fetch_stage_scope_invalid");
    }
    // The Shell returns a NUL-terminated PWSTR owned by the caller.
    let known = unsafe {
        let mut length = 0;
        while *raw.add(length) != 0 {
            length += 1;
        }
        let path = OsString::from_wide(std::slice::from_raw_parts(raw, length));
        CoTaskMemFree(raw.cast());
        PathBuf::from(path)
    };
    let known = known
        .canonicalize()
        .map_err(|_| "git_fetch_stage_scope_invalid")?;
    let designated = known.join("Temp");
    let tmp = designated
        .canonicalize()
        .map_err(|_| "git_fetch_stage_scope_invalid")?;
    if !tmp.starts_with(&known) || !parent.starts_with(tmp) {
        return Err("git_fetch_stage_scope_invalid");
    }
    Ok(())
}

pub(super) fn create(outer: &Path) -> Res<PathBuf> {
    let path = outer.join("operation");
    let name: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
    let sddl: Vec<u16> = "D:P(A;OICI;FA;;;OW)\0".encode_utf16().collect();
    let mut descriptor = std::ptr::null_mut();
    if unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            sddl.as_ptr(),
            SDDL_REVISION_1,
            &mut descriptor,
            std::ptr::null_mut(),
        )
    } == 0
    {
        return Err("git_fetch_stage_failed");
    }
    let attributes = SECURITY_ATTRIBUTES {
        nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: descriptor,
        bInheritHandle: 0,
    };
    let created = unsafe { CreateDirectoryW(name.as_ptr(), &attributes) };
    unsafe {
        LocalFree(descriptor);
    }
    if created == 0 {
        Err("git_fetch_stage_failed")
    } else {
        Ok(path)
    }
}
