//! The account command and its worker resolve the same owner, member and registration.
use super::{account_codex, account_dsh, registration_storage_key, session_home, Kind};
use serde_json::Value;
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{Arc, LazyLock, Mutex, Weak},
};
use tokio::sync::{Mutex as AsyncMutex, OwnedMutexGuard};

type ScopeLock = AsyncMutex<()>;
static SCOPES: LazyLock<Mutex<HashMap<(PathBuf, String), Weak<ScopeLock>>>> =
    LazyLock::new(Default::default);

pub(crate) async fn member_account_lock(
    catalog: &Path,
    scope: &str,
) -> Result<OwnedMutexGuard<()>, String> {
    let key = (
        catalog.canonicalize().map_err(|e| e.to_string())?,
        scope.to_owned(),
    );
    let lock = {
        let mut scopes = SCOPES.lock().map_err(|_| "external_account_scope_lock")?;
        scopes.retain(|_, lock| lock.strong_count() > 0);
        let current = scopes.entry(key).or_default();
        current.upgrade().unwrap_or_else(|| {
            let lock = Arc::new(ScopeLock::new(()));
            *current = Arc::downgrade(&lock);
            lock
        })
    };
    Ok(lock.lock_owned().await)
}

pub(super) fn resolve_member_account_home(
    catalog: &Path,
    data_root: &Path,
    registration: &Value,
    input: &Value,
) -> Result<PathBuf, String> {
    let runtime = catalog
        .parent()
        .ok_or("external_agent_runtime_directory_invalid")?;
    if runtime.canonicalize().map_err(|e| e.to_string())?
        != data_root
            .join("agent-runtime")
            .canonicalize()
            .map_err(|e| e.to_string())?
    {
        return Err("external_agent_runtime_directory_invalid".into());
    }
    crate::collaboration::verify_member_account(catalog, registration, input)?;
    let kind = Kind::parse(
        registration["kind"]
            .as_str()
            .ok_or("external_account_registration_invalid")?,
    )?;
    let home = session_home::private_home(
        runtime,
        input["scopeSessionId"]
            .as_str()
            .ok_or("external_account_missing_scope")?,
        input["memberId"]
            .as_str()
            .ok_or("external_account_missing_member")?,
        &registration_storage_key(registration)?,
    )
    .map_err(|e| e.to_string())?;
    session_home::prepare_login(kind, &home).map_err(|e| e.to_string())?;
    Ok(home)
}

fn digest_dirs(root: &Path) -> Result<Vec<PathBuf>, String> {
    match std::fs::symlink_metadata(root) {
        Ok(meta) if meta.is_dir() => {}
        Ok(_) => return Err("external_agent_private_directory_invalid".into()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e.to_string()),
    }
    let mut result = Vec::new();
    for entry in std::fs::read_dir(root).map_err(|e| e.to_string())? {
        let entry = entry.map_err(|e| e.to_string())?;
        if entry
            .file_name()
            .to_str()
            .is_some_and(|v| v.len() == 64 && v.bytes().all(|b| b.is_ascii_hexdigit()))
            && entry.file_type().map_err(|e| e.to_string())?.is_dir()
        {
            result.push(entry.path());
        }
    }
    Ok(result)
}

/// Deletion has already admitted the family. Existing account commands finish before owners drain,
/// and future commands reject the durable deletion intent under this same scope lock.
pub(crate) async fn release_member_accounts_in_scope(
    catalog: &Path,
    scope: &str,
) -> Result<(), String> {
    let _lock = member_account_lock(catalog, scope).await?;
    let runtime = catalog
        .parent()
        .ok_or("external_agent_runtime_directory_invalid")?;
    let root =
        session_home::session_home_path(&runtime.canonicalize().map_err(|e| e.to_string())?, scope);
    for member in digest_dirs(&root)? {
        drain_member(&member).await?;
    }
    Ok(())
}

async fn drain_member(member: &Path) -> Result<(), String> {
    for home in digest_dirs(member)? {
        account_codex::release(&home).await?;
        account_dsh::release(&home).await?;
    }
    Ok(())
}

/// Retiring a member stops its login callback services. Its signed-in profile and its
/// vendor history retain their existing parent-session lifetime.
pub(crate) async fn release_retiring_member_account(
    catalog: &Path,
    scope: &str,
    member: &str,
) -> Result<(), String> {
    let _lock = member_account_lock(catalog, scope).await?;
    let runtime = catalog
        .parent()
        .ok_or("external_agent_runtime_directory_invalid")?;
    let root =
        session_home::session_home_path(&runtime.canonicalize().map_err(|e| e.to_string())?, scope);
    drain_member(&root.join(session_home::digest(member))).await
}

const DSH_ACCOUNT_ROUTE: &str = ".achbit-dsh-account-selected";

/// This marks only the user's choice of the official account route; the vendor owns the credential.
pub(super) fn select_dsh_account(home: &Path) -> Result<(), String> {
    match std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(home.join(DSH_ACCOUNT_ROUTE))
    {
        Ok(_) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
            if dsh_account_selected(home)? {
                Ok(())
            } else {
                Err("external_dsh_member_route_invalid".into())
            }
        }
        Err(e) => Err(e.to_string()),
    }
}

pub(super) fn dsh_account_selected(home: &Path) -> Result<bool, String> {
    match std::fs::symlink_metadata(home.join(DSH_ACCOUNT_ROUTE)) {
        Ok(meta) if meta.is_file() => Ok(true),
        Ok(_) => Err("external_dsh_member_route_invalid".into()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e.to_string()),
    }
}
