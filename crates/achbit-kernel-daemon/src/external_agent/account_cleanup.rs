//! Local Codex authentication entries, scoped to this registration's private CODEX_HOME.
//! Names match openai/codex 3bfb8fc4, login/src/auth/storage.rs and secrets/src/lib.rs.
use sha2::{Digest, Sha256};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

pub(crate) fn clear_registration_credentials(
    data: &Path,
    storage_key: &str,
    kind: &str,
) -> Result<(), String> {
    if kind != "codex" {
        return Ok(());
    }
    let official = std::env::var_os("CODEX_HOME").map(PathBuf::from);
    let default = std::env::home_dir().map(|dir| dir.join(".codex"));
    clear_private_profile(
        data,
        storage_key,
        official.iter().chain(default.iter()),
        remove_entry,
    )
}

fn clear_private_profile<'a>(
    data: &Path,
    storage_key: &str,
    official_homes: impl Iterator<Item = &'a PathBuf>,
    mut remove: impl FnMut(&str, &str) -> Result<(), String>,
) -> Result<(), String> {
    let root = fs::canonicalize(data).map_err(|e| e.to_string())?;
    let home = super::account_home_path(&root, storage_key);
    let profile = home.join(".codex");
    for path in [home.parent().unwrap(), home.as_path(), profile.as_path()] {
        let meta = match fs::symlink_metadata(path) {
            Ok(meta) => meta,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(format!("Inspect private Codex profile: {e}")),
        };
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt;
            if meta.file_attributes() & 0x400 != 0 {
                return Err("Private Codex profile contains a reparse point".into());
            }
        }
        if !meta.is_dir() || meta.is_symlink() {
            return Err("Private Codex profile contains an alias or is not a directory".into());
        }
    }
    let canonical = profile.canonicalize().map_err(|e| e.to_string())?;
    if canonical != profile {
        return Err("Private Codex profile does not resolve to its assigned location".into());
    }
    for official in official_homes {
        match official.canonicalize() {
            Ok(shared) if shared.starts_with(&home) || home.starts_with(&shared) => {
                return Err("The official Codex profile overlaps this registration directory; move the shared profile before retrying cleanup".into());
            }
            Ok(_) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(format!("Check official Codex profile location: {e}")),
        }
    }
    let hex = format!(
        "{:x}",
        Sha256::digest(canonical.to_string_lossy().as_bytes())
    );
    let home_key = &hex[..16];
    remove("Codex Auth", &format!("cli|{home_key}"))?;
    // The secrets backend encrypts authentication in a file inside this same home;
    // its OS passphrase also protects other Codex namespaces within that home.
    remove("codex", &format!("secrets|{home_key}"))
}

#[cfg(target_os = "macos")]
fn remove_entry(service: &str, account: &str) -> Result<(), String> {
    use security_framework::os::macos::keychain::{SecKeychain, SecPreferencesDomain};
    // keyring 3.6's macOS delete reads the item data and ignores the delete status.
    // Address the same user-domain default keychain with a data-free SecItemDelete.
    let keychain = SecKeychain::default_for_domain(SecPreferencesDomain::User).map_err(|e| {
        format!(
            "Open current user keychain for Codex cleanup ({}): {e}",
            e.code()
        )
    })?;
    remove_from_keychain(&keychain, service, account)
}

#[cfg(target_os = "macos")]
fn remove_from_keychain(
    keychain: &security_framework::os::macos::keychain::SecKeychain,
    service: &str,
    account: &str,
) -> Result<(), String> {
    use security_framework::item::{ItemClass, ItemSearchOptions};
    match ItemSearchOptions::new()
        .keychains(std::slice::from_ref(keychain))
        .class(ItemClass::generic_password())
        .service(service)
        .account(account)
        .delete()
    {
        Ok(()) => Ok(()),
        Err(e) if e.code() == -25300 => Ok(()), // errSecItemNotFound
        Err(e) => Err(format!(
            "Remove private Codex keychain entry ({}): {e}",
            e.code()
        )),
    }
}

#[cfg(not(target_os = "macos"))]
fn remove_entry(service: &str, account: &str) -> Result<(), String> {
    let entry = keyring::Entry::new(service, account).map_err(|e| e.to_string())?;
    match entry.delete_credential() {
        Ok(()) | Err(keyring::Error::NoEntry) => {}
        Err(e) => return Err(format!("Remove private Codex credential: {e}")),
    }
    // Official Linux packages can cache the same credential in a user keyring.
    #[cfg(target_os = "linux")]
    remove_linux_cache(service, account)?;
    Ok(())
}

#[cfg(target_os = "linux")]
fn remove_linux_cache(service: &str, account: &str) -> Result<(), String> {
    use std::ffi::CString;
    // keyring 3.6.3 keyutils::KeyutilsCredential::new_with_target(None, …).
    let name = CString::new(format!("keyring-rs:{account}@{service}")).unwrap();
    let session = libc::KEY_SPEC_SESSION_KEYRING;
    // As in the upstream builder, link the current user's persistent ring to this
    // session when the kernel supports it. A session-only kernel may lack it.
    // SAFETY: keyctl takes the operation and four machine-word syscall arguments.
    let persistent = unsafe {
        libc::syscall(
            libc::SYS_keyctl,
            libc::KEYCTL_GET_PERSISTENT,
            -1i32,
            session,
            0,
            0,
        )
    };
    if persistent < 0 {
        let e = io::Error::last_os_error();
        if e.raw_os_error() == Some(libc::ENOSYS) {
            return Ok(());
        }
        if !matches!(
            e.raw_os_error(),
            Some(libc::EOPNOTSUPP | libc::EINVAL | libc::ENOKEY)
        ) {
            return Err(format!("Access current user's Codex credential cache: {e}"));
        }
    }
    // Search the two relevant rings by exact type and description, without reading
    // payloads. Older builds using only Secret Service simply have no cache entry.
    for ring in [session as libc::c_long, persistent]
        .into_iter()
        .filter(|ring| *ring == session as libc::c_long || *ring > 0)
    {
        // SAFETY: both strings are NUL terminated and live for the synchronous syscall.
        let key = unsafe {
            libc::syscall(
                libc::SYS_keyctl,
                libc::KEYCTL_SEARCH,
                ring,
                c"user".as_ptr(),
                name.as_ptr(),
                0,
            )
        };
        if key < 0 {
            let e = io::Error::last_os_error();
            if matches!(
                e.raw_os_error(),
                Some(libc::ENOKEY | libc::EKEYEXPIRED | libc::EKEYREVOKED)
            ) {
                continue;
            }
            return Err(format!("Locate private Codex credential cache entry: {e}"));
        }
        // SAFETY: key is the serial returned for this exact credential in the same ring.
        if unsafe { libc::syscall(libc::SYS_keyctl, libc::KEYCTL_INVALIDATE, key, 0, 0, 0) } < 0 {
            let e = io::Error::last_os_error();
            if !matches!(
                e.raw_os_error(),
                Some(libc::ENOKEY | libc::EKEYEXPIRED | libc::EKEYREVOKED)
            ) {
                return Err(format!("Remove private Codex credential cache entry: {e}"));
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    #[test]
    fn missing_private_profile_never_opens_keyring_and_shared_profiles_are_protected() {
        let root = tempfile::tempdir().unwrap();
        let home = super::super::account_home_path(root.path(), "fixture");
        fs::create_dir_all(&home).unwrap();
        let no_delete = |_: &str, _: &str| panic!("unexpected keyring access");
        clear_private_profile(root.path(), "fixture", [].iter(), no_delete).unwrap();

        let profile = home.join(".codex");
        fs::create_dir(&profile).unwrap();
        let error =
            clear_private_profile(root.path(), "fixture", [profile.clone()].iter(), no_delete)
                .unwrap_err();
        assert!(error.contains("official Codex profile"));
        #[cfg(unix)]
        {
            let alias = root.path().join("official-alias");
            std::os::unix::fs::symlink(&profile, &alias).unwrap();
            assert!(
                clear_private_profile(root.path(), "fixture", [alias].iter(), no_delete)
                    .unwrap_err()
                    .contains("official Codex profile")
            );
            let other = super::super::account_home_path(root.path(), "linked");
            std::os::unix::fs::symlink(&home, &other).unwrap();
            assert!(
                clear_private_profile(root.path(), "linked", [].iter(), no_delete)
                    .unwrap_err()
                    .contains("alias")
            );
        }
    }

    #[test]
    fn removes_only_private_direct_and_auth_secrets_then_resumes_after_a_denial() {
        let root = tempfile::tempdir().unwrap();
        let home = super::super::account_home_path(root.path(), "id\0instance-1");
        let profile = home.join(".codex");
        fs::create_dir_all(&profile).unwrap();
        let canonical = profile.canonicalize().unwrap();
        let digest = format!(
            "{:x}",
            Sha256::digest(canonical.to_string_lossy().as_bytes())
        );
        let short = &digest[..16];
        let direct = ("Codex Auth".to_owned(), format!("cli|{short}"));
        let secrets = ("codex".to_owned(), format!("secrets|{short}"));
        let gateway = ("codex".to_owned(), format!("secrets|{short}|gateway-oauth"));
        let shared = ("Codex Auth".to_owned(), "cli|unrelated".to_owned());
        let mut entries = BTreeSet::from([
            direct.clone(),
            secrets.clone(),
            gateway.clone(),
            shared.clone(),
        ]);
        let result = clear_private_profile(
            root.path(),
            "id\0instance-1",
            [].iter(),
            |service, account| {
                if service == "codex" {
                    return Err("fixture: credentials locked".into());
                }
                entries.remove(&(service.to_owned(), account.to_owned()));
                Ok(())
            },
        );
        assert_eq!(result.unwrap_err(), "fixture: credentials locked");
        assert!(!entries.contains(&direct) && entries.contains(&secrets));
        for _ in 0..2 {
            clear_private_profile(
                root.path(),
                "id\0instance-1",
                [].iter(),
                |service, account| {
                    entries.remove(&(service.to_owned(), account.to_owned()));
                    Ok(())
                },
            )
            .unwrap();
        }
        assert_eq!(entries, BTreeSet::from([gateway, shared]));
    }
}
