//! Prepare the Win32 temporary directory under a freshly created private LOCALAPPDATA.
use std::{ffi::OsString, os::windows::ffi::OsStringExt, path::Path};
use windows_sys::Win32::{
    Foundation::{APPMODEL_ERROR_NO_PACKAGE, ERROR_INSUFFICIENT_BUFFER, ERROR_SUCCESS},
    Storage::Packaging::Appx::GetCurrentPackageFamilyName,
};

/// Call before granting the new local directory to the child. GetTempPathW in
/// an AppContainer redirects underneath AC even when TEMP and TMP are set.
pub fn prepare(local: &Path, network: bool) -> Result<(), String> {
    let profile = super::state::state()?.profile_name(network);
    let packages = local.join("Packages");
    let mut length = 0;
    let status = unsafe { GetCurrentPackageFamilyName(&mut length, std::ptr::null_mut()) };
    let app_container = match status {
        APPMODEL_ERROR_NO_PACKAGE => packages.join(profile).join("AC"),
        ERROR_INSUFFICIENT_BUFFER if length > 1 => {
            let mut family = vec![0u16; length as usize];
            let status = unsafe { GetCurrentPackageFamilyName(&mut length, family.as_mut_ptr()) };
            super::os::code("Read member host package family", status)?;
            let family = OsString::from_wide(&family[..length as usize - 1]);
            packages
                .join(family)
                .join("AC")
                .join(format!("#!{profile}"))
        }
        ERROR_SUCCESS => return Err("Windows returned an empty member host package family".into()),
        error => return Err(format!("Query member host package family: Win32 {error}")),
    };
    std::fs::create_dir_all(app_container.join("Temp"))
        .map_err(|error| format!("Create private AppContainer temporary directory: {error}"))
}
