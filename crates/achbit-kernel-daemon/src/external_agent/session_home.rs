//! The registration is an account configuration source. Vendor sessions, caches
//! and artifacts are writable only inside this member's own conversation home.
use super::Kind;
use sha2::{Digest, Sha256};
use std::{
    fs, io,
    path::{Path, PathBuf},
};

pub(super) fn digest(id: &str) -> String {
    format!("{:x}", Sha256::digest(id.as_bytes()))
}

pub(crate) fn session_home_path(runtime_dir: &Path, session_id: &str) -> PathBuf {
    runtime_dir
        .join("external-agent-sessions")
        .join(digest(session_id))
}

pub(super) fn directory(parent: &Path, name: &std::ffi::OsStr) -> io::Result<PathBuf> {
    let path = parent.join(name);
    match fs::create_dir(&path) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
        Err(e) => return Err(e),
    }
    if !fs::symlink_metadata(&path)?.is_dir() {
        return Err(io::Error::other("external_agent_private_directory_invalid"));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o700))?;
    }
    Ok(path)
}

pub(super) fn private_home(
    runtime_dir: &Path,
    session: &str,
    member: &str,
    registration: &str,
) -> io::Result<PathBuf> {
    let catalog = runtime_dir.join("catalog.sqlite3");
    if catalog.is_file() {
        crate::storage_management::prepare_root(
            &catalog,
            session,
            "external",
            &session_home_path(runtime_dir, session),
            true,
        )
        .map_err(io::Error::other)?;
    }
    let runtime = runtime_dir.canonicalize()?;
    let base = directory(&runtime, "external-agent-sessions".as_ref())?;
    let expected = session_home_path(&runtime, session);
    let session = directory(&base, expected.file_name().unwrap())?;
    let member = directory(&session, digest(member).as_ref())?;
    directory(&member, digest(registration).as_ref())
}

/// Resolve an existing member profile without creating directories during a history read.
#[cfg(any(unix, all(windows, feature = "debug-control")))]
pub(super) fn existing(
    runtime: &Path,
    session: &str,
    member: &str,
    registration: &str,
) -> io::Result<PathBuf> {
    let home = session_home_path(&runtime.canonicalize()?, session)
        .join(digest(member))
        .join(digest(registration));
    if home.canonicalize()? != home || !home.is_dir() {
        return Err(io::Error::other("external_agent_private_directory_invalid"));
    }
    Ok(home)
}

#[cfg(any(unix, test))]
pub(super) fn workdir(home: &Path) -> io::Result<PathBuf> {
    directory(home, "work".as_ref())
}

/// A previous version copied a registration credential into this directory.
/// Complete that migration once before starting either the official login or its worker.
fn prepare_codex_identity(dir: &Path) -> io::Result<()> {
    static PREPARE: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _guard = PREPARE
        .lock()
        .map_err(|_| io::Error::other("external_agent_profile_lock"))?;
    let receipt = dir.join(".achbit-member-identity-v1");
    match fs::symlink_metadata(&receipt) {
        Ok(meta) if meta.is_file() => return Ok(()),
        Ok(_) => return Err(io::Error::other("external_agent_member_profile_invalid")),
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(e),
    }
    match fs::remove_file(dir.join("auth.json")) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(e),
    }
    fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(receipt)?;
    Ok(())
}

pub(super) fn prepare_login(kind: Kind, home: &Path) -> io::Result<()> {
    if kind == Kind::Codex {
        prepare_codex_identity(&directory(home, ".codex".as_ref())?)?;
    }
    Ok(())
}

pub(super) fn provision(kind: Kind, account: &Path, home: &Path) -> io::Result<()> {
    let (dirs, files): (&[&str], &[&str]) = match kind {
        Kind::Pi => (
            &[".pi", "agent"],
            &["models.json", "auth.json", "settings.json"],
        ),
        // Windows members manage their vendor login in the private DSH_HOME.
        // A registration dotenv can contain a shared account's credentials.
        #[cfg(windows)]
        Kind::Dsh => (&[".dsh"], &["settings.json", "config.json"]),
        #[cfg(not(windows))]
        Kind::Dsh => (&[".dsh"], &[".env", "settings.json", "config.json"]),
        Kind::Codex => (&[".codex"], &["config.toml"]),
        Kind::Custom => return Ok(()),
    };
    let mut src = account.to_owned();
    let mut dest = home.to_owned();
    let mut present = true;
    for dir in dirs {
        src.push(dir);
        dest = directory(&dest, dir.as_ref())?;
        if present {
            match fs::symlink_metadata(&src) {
                Ok(meta) if meta.is_dir() => {}
                Ok(_) => return Err(io::Error::other("external_agent_account_directory_invalid")),
                Err(e) if e.kind() == io::ErrorKind::NotFound => present = false,
                Err(e) => return Err(e),
            }
        }
    }
    if kind == Kind::Codex {
        prepare_codex_identity(&dest)?;
    }
    for name in files {
        let source = src.join(name);
        let target = dest.join(name);
        let meta = match fs::symlink_metadata(&source) {
            Ok(m) => m,
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                // Revoking account credentials must also revoke prior scoped copies.
                match fs::remove_file(target) {
                    Ok(()) => {}
                    Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                    Err(e) => return Err(e),
                }
                continue;
            }
            Err(e) => return Err(e),
        };
        if !meta.is_file() {
            return Err(io::Error::other("external_agent_account_file_invalid"));
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            if meta.nlink() != 1 {
                return Err(io::Error::other(
                    "external_agent_account_file_has_other_links",
                ));
            }
        }
        // Replace the directory entry, never open a vendor-controlled target for writing.
        let mut tmp = tempfile::NamedTempFile::new_in(&dest)?;
        let mut open = fs::OpenOptions::new();
        open.read(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            open.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
        }
        let mut input = open.open(source)?;
        if !input.metadata()?.is_file() {
            return Err(io::Error::other("external_agent_account_file_invalid"));
        }
        io::copy(&mut input, tmp.as_file_mut())?;
        tmp.persist(target)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(windows)]
    #[test]
    fn dsh_provision_preserves_each_members_own_vendor_login() {
        let area = tempfile::tempdir().unwrap();
        let account = directory(area.path(), "registration".as_ref()).unwrap();
        let shared = directory(&account, ".dsh".as_ref()).unwrap();
        fs::write(shared.join(".env"), "synthetic registration").unwrap();
        fs::write(shared.join("settings.json"), "{}").unwrap();
        for id in ["member-a", "member-b"] {
            let home = private_home(area.path(), "conversation", id, "dsh").unwrap();
            provision(Kind::Dsh, &account, &home).unwrap();
            let dotenv = home.join(".dsh/.env");
            assert!(!dotenv.exists());
            fs::write(&dotenv, id).unwrap();
            provision(Kind::Dsh, &account, &home).unwrap();
            assert_eq!(fs::read_to_string(dotenv).unwrap(), id);
            assert_eq!(
                fs::read_to_string(home.join(".dsh/settings.json")).unwrap(),
                "{}"
            );
        }
    }

    #[test]
    fn two_sessions_keep_vendor_histories_and_workdirs_private_while_loading_the_same_registration()
    {
        let tmp = tempfile::tempdir().unwrap();
        let runtime_root = tmp.path().canonicalize().unwrap();
        let account = tmp.path().join("account");
        fs::create_dir_all(account.join(".codex/sessions")).unwrap();
        fs::write(account.join(".codex/config.toml"), "model = 'test'").unwrap();
        fs::write(
            account.join(".codex/sessions/unrelated"),
            "old registration run",
        )
        .unwrap();
        fs::write(
            account.join(".codex/auth.json"),
            "registered credential fixture",
        )
        .unwrap();
        for s in ["chat-a", "chat-b"] {
            let home = private_home(tmp.path(), s, "worker", "codex").unwrap();
            fs::create_dir(home.join(".codex")).unwrap();
            fs::write(home.join(".codex/auth.json"), "legacy scoped fixture").unwrap();
            provision(Kind::Codex, &account, &home).unwrap();
            assert!(!home.join(".codex/auth.json").exists());
            assert!(home.starts_with(session_home_path(&runtime_root, s)));
            assert_eq!(
                fs::read_to_string(home.join(".codex/config.toml")).unwrap(),
                "model = 'test'"
            );
            assert!(!home.join(".codex/sessions").exists());
            let cwd = workdir(&home).unwrap();
            assert!(!cwd.join("evidence").exists());
            fs::write(cwd.join("evidence"), s).unwrap();
        }
        let a = private_home(tmp.path(), "chat-a", "worker", "codex").unwrap();
        assert_eq!(
            fs::read_to_string(workdir(&a).unwrap().join("evidence")).unwrap(),
            "chat-a"
        );
        fs::remove_file(account.join(".codex/config.toml")).unwrap();
        provision(Kind::Codex, &account, &a).unwrap();
        assert!(!a.join(".codex/config.toml").exists());
        prepare_login(Kind::Codex, &a).unwrap();
        fs::write(
            a.join(".codex/auth.json"),
            "official private sign-in fixture",
        )
        .unwrap();
        provision(Kind::Codex, &account, &a).unwrap();
        assert_eq!(
            fs::read_to_string(a.join(".codex/auth.json")).unwrap(),
            "official private sign-in fixture"
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::symlink;
            fs::create_dir(account.join("elsewhere")).unwrap();
            symlink(account.join("elsewhere"), a.join(".pi")).unwrap();
            assert!(provision(Kind::Pi, &account, &a).is_err());
            symlink(
                account.join(".codex/sessions/unrelated"),
                account.join(".codex/config.toml"),
            )
            .unwrap();
            assert!(provision(Kind::Codex, &account, &a).is_err());
        }
    }
}
