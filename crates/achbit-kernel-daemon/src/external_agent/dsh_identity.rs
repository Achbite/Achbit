//! Locate the vendor-managed login separately from writable member conversations.
use super::{account_dsh, member_account, session_home};
use std::{
    fs, io,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
};
use tokio::sync::Mutex;

const FILE: &str = ".credentials.yaml";
static SELECT: Mutex<()> = Mutex::const_new(());

fn file_present(path: &Path) -> Result<bool, String> {
    match fs::symlink_metadata(path) {
        Ok(m)
            if m.is_file()
                && m.nlink() == 1
                && path.canonicalize().as_deref().ok() == Some(path) =>
        {
            Ok(true)
        }
        Ok(_) => Err("dsh_account_store_invalid".into()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e.to_string()),
    }
}

pub(super) fn personal_store() -> Option<PathBuf> {
    let base = std::env::var_os("DSH_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|v| PathBuf::from(v).join(".dsh")))?;
    base.canonicalize().ok().map(|dir| dir.join(FILE))
}

pub(super) fn personal_login_path() -> Result<PathBuf, String> {
    if let Some(store) = personal_store() {
        return Ok(store);
    }
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .ok_or("dsh_account_home_invalid")?;
    let base = std::env::var_os("DSH_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join(".dsh"));
    if !base.is_absolute() {
        return Err("dsh_account_home_invalid".into());
    }
    fs::create_dir_all(&base).map_err(|e| e.to_string())?;
    personal_store().ok_or_else(|| "dsh_account_home_invalid".into())
}

fn private(parent: &Path, child: &str) -> Result<PathBuf, String> {
    session_home::directory(parent, child.as_ref()).map_err(|e| e.to_string())
}

async fn signed(program: &Path, file: &Path) -> Result<bool, String> {
    if !file_present(file)? {
        return Ok(false);
    }
    account_dsh::credential_stored(program, file).await
}

fn legacy_members(catalog: &Path, key: &str) -> Result<Vec<PathBuf>, String> {
    use rusqlite::{Connection, OpenFlags};
    let runtime = catalog
        .parent()
        .ok_or("external_agent_runtime_directory_invalid")?;
    let db = Connection::open_with_flags(catalog, OpenFlags::SQLITE_OPEN_READ_ONLY)
        .map_err(|e| e.to_string())?;
    let mut stmt = db
        .prepare(
            "SELECT d.session, m.id FROM collab_members m
        JOIN collab_scope_domains d ON d.domain=m.project
        WHERE m.data->>'$.registrationId'=? AND m.data->>'$.enabled'=1
        AND COALESCE(m.data->>'$.lifecycle','active')='active'
        AND NOT EXISTS(SELECT 1 FROM session_family_cleanup WHERE session_id=d.session)",
        )
        .map_err(|e| e.to_string())?;
    let members = stmt
        .query_map([key.split('\0').next().unwrap_or(key)], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        })
        .map_err(|e| e.to_string())?;
    let mut homes = Vec::new();
    for row in members {
        let (scope, member) = row.map_err(|e| e.to_string())?;
        match session_home::existing(runtime, &scope, &member, key) {
            Ok(home) if member_account::dsh_account_selected(&home)? => homes.push(home),
            Ok(_) => (),
            Err(e) if e.kind() == io::ErrorKind::NotFound => (),
            Err(e) => return Err(e.to_string()),
        }
    }
    Ok(homes)
}

fn login_id(member_home: &Path) -> Result<String, String> {
    let parent = member_home
        .parent()
        .ok_or("external_agent_private_directory_invalid")?;
    let member = parent
        .file_name()
        .and_then(|v| v.to_str())
        .ok_or("external_agent_private_directory_invalid")?;
    let scope = parent
        .parent()
        .and_then(Path::file_name)
        .and_then(|v| v.to_str())
        .ok_or("external_agent_private_directory_invalid")?;
    Ok(session_home::digest(&format!("{scope}/{member}")))
}

async fn migrate(
    program: &Path,
    root: &Path,
    member_home: &Path,
) -> Result<Option<PathBuf>, String> {
    let old = member_home.join(".dsh").join(FILE);
    if !member_account::dsh_account_selected(member_home)? || !signed(program, &old).await? {
        return Ok(None);
    }
    account_dsh::release(member_home).await?;
    let owner = private(root, &login_id(member_home)?)?;
    let target = private(&owner, ".dsh")?.join(FILE);
    // This Host-owned directory belongs to exactly this old membership. Never replace a second login.
    if file_present(&target)? {
        return Err("dsh_account_store_conflict".into());
    }
    fs::rename(&old, &target).map_err(|e| format!("dsh_account_store_move_failed: {e}"))?;
    Ok(Some(target))
}

pub(super) async fn credential_path(
    program: &Path,
    catalog: &Path,
    registration_home: &Path,
    member_home: &Path,
    storage_key: &str,
    account_profile: &str,
) -> Result<Option<PathBuf>, String> {
    let _guard = SELECT.lock().await;
    let root = private(registration_home, "dsh-logins")?;
    let own = root.join(login_id(member_home)?).join(".dsh").join(FILE);
    if let Some(moved) = migrate(program, &root, member_home).await? {
        return Ok(Some(moved));
    }
    if signed(program, &own).await? {
        return Ok(Some(own));
    }

    let registration = registration_home.join(".dsh").join(FILE);
    let personal = personal_store();
    let mut primary = vec![Some(registration), personal];
    if account_profile == "official" {
        primary.reverse();
    }
    for file in primary.into_iter().flatten() {
        if signed(program, &file).await? {
            return Ok(Some(file));
        }
    }

    // Earlier releases logged in inside the individual member. A single existing
    // login for this registration can serve new members without choosing an identity.
    let mut saved = Vec::new();
    for entry in fs::read_dir(&root).map_err(|e| e.to_string())? {
        let entry = entry.map_err(|e| e.to_string())?;
        if !entry.file_type().map_err(|e| e.to_string())?.is_dir() {
            continue;
        }
        let path = entry.path().join(".dsh").join(FILE);
        if signed(program, &path).await? {
            saved.push(path);
        }
    }
    let mut legacy = Vec::new();
    for home in legacy_members(catalog, storage_key)? {
        if signed(program, &home.join(".dsh").join(FILE)).await? {
            legacy.push(home);
        }
    }
    match (saved.as_slice(), legacy.as_slice()) {
        ([file], []) => Ok(Some(file.clone())),
        ([], [home]) => migrate(program, &root, home).await,
        ([], []) => Ok(None),
        _ => Err("dsh_multiple_legacy_logins_use_official_profile".into()),
    }
}
