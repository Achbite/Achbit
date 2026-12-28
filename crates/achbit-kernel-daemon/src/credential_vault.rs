//! The model store lock serializes writers sharing a configuration root. The index holds
//! opaque entry references and a redo record. Credential values stay in their backend.
use crate::{llm_secret_store_is_current, read_optional_json_file, HostPaths};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::{ErrorKind, Write};
use std::path::Path;

#[cfg(unix)]
mod encrypted_file;

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
pub(crate) use linux::SessionCredentials;

pub(crate) type Changes = BTreeMap<String, Option<String>>;

#[derive(Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum Storage {
    #[default]
    System,
    #[cfg(unix)]
    EncryptedFile,
    #[cfg(target_os = "linux")]
    Ephemeral,
}

impl Storage {
    fn is_system(&self) -> bool {
        *self == Self::System
    }

    fn selected(paths: &HostPaths) -> Result<Self, String> {
        #[cfg(target_os = "linux")]
        return linux::selected(paths);
        #[cfg(not(target_os = "linux"))]
        {
            let _ = paths;
            Ok(native::STORAGE)
        }
    }

    pub(crate) fn name(paths: &HostPaths) -> &'static str {
        match Self::selected(paths) {
            Ok(Self::System) => "systemKeyring",
            #[cfg(unix)]
            Ok(Self::EncryptedFile) => "encryptedFile",
            #[cfg(target_os = "linux")]
            Ok(Self::Ephemeral) => "ephemeral",
            Err(_) => "unavailable",
        }
    }

    pub(crate) fn for_login(paths: &HostPaths) -> Result<Self, String> {
        let storage = Self::selected(paths)?;
        #[cfg(target_os = "linux")]
        linux::preflight(paths, storage)?;
        Ok(storage)
    }
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Item {
    id: String,
    parts: usize,
    #[serde(default, skip_serializing_if = "Storage::is_system")]
    storage: Storage,
}

impl Item {
    fn new(value: &str, storage: Storage) -> Result<Self, String> {
        Ok(Self {
            id: crate::new_runtime_ref("entry")?,
            parts: if storage.is_system() {
                value.len().div_ceil(PART_SIZE)
            } else {
                1
            },
            storage,
        })
    }
}

#[derive(Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Index {
    items: BTreeMap<String, Item>,
    garbage: Vec<Item>,
    profiles_to_install: Option<Value>,
    remove_legacy: bool,
    #[serde(default)]
    legacy_retired: bool,
    // Preallocate one opaque destination for each remaining legacy reference.
    // A denied write or interrupted read-back reuses that destination on retry.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pending_imports: Option<BTreeMap<String, Item>>,
    // Set only while advancing a legacy file. Preserve a replaced file for review.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    import_source: Option<LegacySource>,
}

#[derive(PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct LegacySource {
    bytes: u64,
    modified: std::time::SystemTime,
}

fn legacy_source(path: &Path) -> Result<LegacySource, String> {
    let metadata = fs::metadata(path).map_err(|e| e.to_string())?;
    Ok(LegacySource {
        bytes: metadata.len(),
        modified: metadata.modified().map_err(|e| e.to_string())?,
    })
}

// Windows Credential Manager permits 2560 bytes per entry. Keep the remainder
// as bytes so a boundary inside a UTF-8 character round-trips unchanged.
const PART_SIZE: usize = if cfg!(any(windows, test)) {
    2048
} else {
    usize::MAX
};

fn service(legacy: &Path) -> String {
    let parent = legacy.parent().unwrap();
    let root = parent.canonicalize().unwrap_or_else(|_| parent.to_owned());
    let hash = Sha256::digest(root.as_os_str().as_encoded_bytes());
    format!("com.achbite.achbit.model-credentials.v1.{hash:x}")
}

fn account(item: &Item, part: usize) -> String {
    format!("{}-{part}", item.id)
}

#[cfg(not(test))]
mod native {
    use keyring::{Entry, Error};

    #[cfg(target_os = "macos")]
    pub(super) const STORAGE: super::Storage = super::Storage::EncryptedFile;
    #[cfg(not(target_os = "macos"))]
    pub(super) const STORAGE: super::Storage = super::Storage::System;

    fn explain(error: Error) -> String {
        #[cfg(target_os = "macos")]
        if let Some(status) = std::error::Error::source(&error)
            .and_then(|cause| cause.downcast_ref::<security_framework::base::Error>())
        {
            return format!("macOS Keychain access failed (OSStatus {}). Check Keychain permissions for the current user and retry. System message: {status}", status.code());
        }
        format!("System credential store unavailable. Check the user credential service or unlock the vault. {error}")
    }

    #[cfg(not(windows))]
    pub(super) fn set(service: &str, id: &str, value: &[u8]) -> Result<(), String> {
        Entry::new(service, id)
            .map_err(explain)?
            .set_secret(value)
            .map_err(explain)
    }

    #[cfg(windows)]
    pub(super) fn set(service: &str, id: &str, value: &[u8]) -> Result<(), String> {
        use windows_sys::Win32::Security::Credentials::{
            CredWriteW, CREDENTIALW, CRED_MAX_CREDENTIAL_BLOB_SIZE, CRED_PERSIST_LOCAL_MACHINE,
            CRED_TYPE_GENERIC,
        };

        const _: () = assert!(super::PART_SIZE <= CRED_MAX_CREDENTIAL_BLOB_SIZE as usize);
        if value.len() > CRED_MAX_CREDENTIAL_BLOB_SIZE as usize {
            return Err(
                "Credential chunk exceeds the Windows Credential Manager size limit.".into(),
            );
        }
        // Keep the existing keyring target name so persisted references still resolve.
        // keyring's set_secret writes with enterprise persistence, which may roam.
        let entry =
            keyring::windows::WinCredential::new_with_target(None, service, id).map_err(explain)?;
        let mut target: Vec<u16> = entry.target_name.encode_utf16().chain(Some(0)).collect();
        let mut user: Vec<u16> = entry.username.encode_utf16().chain(Some(0)).collect();
        let credential = CREDENTIALW {
            Type: CRED_TYPE_GENERIC,
            TargetName: target.as_mut_ptr(),
            UserName: user.as_mut_ptr(),
            CredentialBlobSize: value.len() as u32,
            CredentialBlob: value.as_ptr().cast_mut(),
            Persist: CRED_PERSIST_LOCAL_MACHINE,
            ..Default::default()
        };
        // CredWriteW consumes an input-only structure. The buffers stay alive for
        // the synchronous call, and its size-delimited blob may contain any bytes.
        if unsafe { CredWriteW(&credential, 0) } == 0 {
            let error = std::io::Error::last_os_error();
            return Err(explain(Error::PlatformFailure(Box::new(error))));
        }
        Ok(())
    }

    pub(super) fn get(service: &str, id: &str) -> Result<Vec<u8>, String> {
        Entry::new(service, id)
            .map_err(explain)?
            .get_secret()
            .map_err(|error| match error {
                Error::NoEntry => {
                    "Configured credential missing from the system store. Configure it again."
                        .into()
                }
                _ => explain(error),
            })
    }

    #[cfg(target_os = "macos")]
    pub(super) use crate::macos_keychain::remove_entry as remove;

    #[cfg(not(target_os = "macos"))]
    pub(super) fn remove(service: &str, id: &str) -> Result<(), String> {
        match Entry::new(service, id)
            .map_err(explain)?
            .delete_credential()
        {
            Ok(()) | Err(Error::NoEntry) => Ok(()),
            Err(error) => Err(explain(error)),
        }
    }
}

#[cfg(test)]
mod native {
    // This backend simulates a lockable system credential store on every test host.
    pub(super) const STORAGE: super::Storage = super::Storage::System;
    use std::collections::HashMap;
    use std::sync::{LazyLock, Mutex};
    static LOCKED: LazyLock<Mutex<std::collections::HashSet<String>>> =
        LazyLock::new(Default::default);
    pub(super) fn lock(service: &str, locked: bool) {
        let mut services = LOCKED.lock().unwrap();
        if locked {
            services.insert(service.to_owned());
        } else {
            services.remove(service);
        }
    }
    fn check(service: &str) -> Result<(), String> {
        if LOCKED.lock().unwrap().contains(service) {
            Err("fixture vault locked".into())
        } else {
            Ok(())
        }
    }

    static ITEMS: LazyLock<Mutex<HashMap<(String, String), Vec<u8>>>> =
        LazyLock::new(Default::default);

    pub(super) fn set(service: &str, id: &str, value: &[u8]) -> Result<(), String> {
        check(service)?;
        check(&format!("{service}/{id}"))?;
        ITEMS
            .lock()
            .unwrap()
            .insert((service.into(), id.into()), value.to_vec());
        Ok(())
    }
    pub(super) fn get(service: &str, id: &str) -> Result<Vec<u8>, String> {
        check(service)?;
        check(&format!("{service}/{id}"))?;
        ITEMS
            .lock()
            .unwrap()
            .get(&(service.into(), id.into()))
            .cloned()
            .ok_or("missing fixture entry".into())
    }
    pub(super) fn remove(service: &str, id: &str) -> Result<(), String> {
        check(service)?;
        check(&format!("{service}/{id}"))?;
        ITEMS.lock().unwrap().remove(&(service.into(), id.into()));
        Ok(())
    }
}

pub(crate) fn index_path(legacy: &Path) -> std::path::PathBuf {
    legacy.with_file_name("credential-vault-v1.json")
}

fn load(legacy: &Path) -> Result<Option<Index>, String> {
    read_optional_json_file(&index_path(legacy))?
        .map(|value| {
            serde_json::from_value(value).map_err(|e| format!("Invalid credential index: {e}"))
        })
        .transpose()
}

fn sync_directory(path: &Path) -> Result<(), String> {
    #[cfg(unix)]
    fs::File::open(path)
        .and_then(|dir| dir.sync_all())
        .map_err(|e| e.to_string())?;
    let _ = path;
    Ok(())
}

fn persist(path: &Path, value: &impl Serialize) -> Result<(), String> {
    persist_commit(path, value).map_err(String::from)
}

fn persist_commit(path: &Path, value: &impl Serialize) -> Result<(), UpdateError> {
    let parent = path
        .parent()
        .ok_or_else(|| "Configuration directory missing.".to_owned())?;
    fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    let mut file = tempfile::NamedTempFile::new_in(parent).map_err(|e| e.to_string())?;
    serde_json::to_writer_pretty(&mut file, value).map_err(|e| e.to_string())?;
    file.flush()
        .and_then(|()| file.as_file().sync_all())
        .map_err(|e| e.to_string())?;
    file.persist(path).map_err(|e| e.to_string())?;
    sync_directory(parent).map_err(UpdateError::AfterCommit)
}

fn remove_file(path: &Path) -> Result<(), String> {
    match fs::remove_file(path) {
        Ok(()) => sync_directory(path.parent().unwrap()),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(()),
        Err(e) => Err(format!("Failed to clean up {}: {e}", path.display())),
    }
}

pub(crate) struct ModelStoreLock {
    _file: fs::File,
}

/// Hosts can share a configuration directory even when their data roots
/// (and hence their lifetime leases) are different. Never wait for another
/// Host's credential prompt while holding a GUI or runtime transition lock.
pub(crate) fn lock_model_store(paths: &HostPaths) -> Result<ModelStoreLock, String> {
    try_lock_model_store(paths)?
        .ok_or_else(|| "Model configuration is busy in another Host. Try again.".to_owned())
}

pub(crate) fn try_lock_model_store(paths: &HostPaths) -> Result<Option<ModelStoreLock>, String> {
    let directory = &paths.directories.config_dir;
    fs::create_dir_all(directory).map_err(|e| e.to_string())?;
    let lock = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(directory.join("model-write.lock"))
        .map_err(|e| e.to_string())?;
    match fs2::FileExt::try_lock_exclusive(&lock) {
        Ok(()) => Ok(Some(ModelStoreLock { _file: lock })),
        Err(e) if e.raw_os_error() == fs2::lock_contended_error().raw_os_error() => Ok(None),
        Err(e) => Err(e.to_string()),
    }
}

/// Clear any committed redo under the model store lock before comparing
/// the previous profile, without touching the credential backends.
pub(crate) fn install_pending_profile(paths: &HostPaths) -> Result<(), String> {
    if let Some(mut index) = load(&paths.llm_secrets_path)? {
        install_profile(paths, &mut index)?;
    }
    Ok(())
}

fn install_profile(paths: &HostPaths, index: &mut Index) -> Result<(), String> {
    if let Some(profiles) = &index.profiles_to_install {
        persist(&paths.llm_profiles_path, profiles)?;
        index.profiles_to_install = None;
        // Further profile-only edits must never be overwritten by cleanup replay.
        persist(&index_path(&paths.llm_secrets_path), index)?;
    }
    Ok(())
}

fn install_files(paths: &HostPaths, index: &mut Index) -> Result<(), String> {
    install_profile(paths, index)?;
    if index.remove_legacy {
        let legacy = &paths.llm_secrets_path;
        remove_file(&legacy.with_extension("json.tmp"))?;
        remove_file(legacy)?;
        index.remove_legacy = false;
        persist(&index_path(legacy), index)?;
    }
    Ok(())
}

fn remove_item(paths: &HostPaths, item: &Item) -> Result<(), String> {
    match item.storage {
        Storage::System => {
            let service = service(&paths.llm_secrets_path);
            (0..item.parts).try_for_each(|part| native::remove(&service, &account(item, part)))
        }
        #[cfg(unix)]
        Storage::EncryptedFile => encrypted_file::remove(paths, item),
        #[cfg(target_os = "linux")]
        Storage::Ephemeral => {
            paths.session_credentials.remove(item);
            Ok(())
        }
    }
}

fn finish(paths: &HostPaths, index: &mut Index) -> Result<(), String> {
    install_files(paths, index)?;
    if index.garbage.is_empty() {
        return Ok(());
    }
    let legacy = &paths.llm_secrets_path;
    let mut pending = Vec::new();
    for item in index.garbage.drain(..) {
        if let Err(error) = remove_item(paths, &item) {
            eprintln!("Credential cleanup record retained for retry: {error}");
            pending.push(item);
        }
    }
    index.garbage = pending;
    persist(&index_path(legacy), index)?;
    Ok(())
}

fn read_item(paths: &HostPaths, item: &Item) -> Result<String, String> {
    #[cfg(target_os = "linux")]
    if item.storage == Storage::Ephemeral {
        return paths.session_credentials.read(item);
    }
    #[cfg(unix)]
    if item.storage == Storage::EncryptedFile {
        return encrypted_file::read(paths, item);
    }
    let service = service(&paths.llm_secrets_path);
    let mut bytes = Vec::new();
    for part in 0..item.parts {
        bytes.extend(native::get(&service, &account(item, part))?);
    }
    String::from_utf8(bytes).map_err(|_| "Invalid credential encoding in system store.".into())
}

#[cfg(test)]
fn get(paths: &HostPaths, key: &str, storage: Storage) -> Result<Option<String>, String> {
    Ok(get_entry(paths, key, storage)?.map(|(value, _)| value))
}

fn get_entry(
    paths: &HostPaths,
    key: &str,
    storage: Storage,
) -> Result<Option<(String, String)>, String> {
    let Some(mut index) = load(&paths.llm_secrets_path)? else {
        return Ok(None);
    };
    let Some(item) = index.items.get(key) else {
        return Ok(None);
    };
    let value = read_item(paths, item)?;
    let mut revision = item.id.clone();
    if item.storage.is_system() && !storage.is_system() {
        // The old item remains authoritative until its encrypted replacement reads back.
        finish(paths, &mut index)?;
        let replacement = [(key.to_owned(), Some(value.clone()))].into();
        change(paths, index, None, replacement, storage).map_err(String::from)?;
        revision = load(&paths.llm_secrets_path)?
            .and_then(|mut index| index.items.remove(key))
            .ok_or("The migrated credential is missing.")?
            .id;
    }
    Ok(Some((value, revision)))
}

/// A read can complete a pending migration and its associated profile install.
pub(crate) fn read(paths: &HostPaths, key: &str) -> Result<Option<String>, String> {
    Ok(read_with_revision(paths, key)?.map(|(value, _)| value))
}

// Capture the exact entry that supplied the token, even if another Host
// signs in with identical values before a refresh request completes.
pub(crate) fn read_with_revision(
    paths: &HostPaths,
    key: &str,
) -> Result<Option<(String, String)>, String> {
    let legacy = &paths.llm_secrets_path;
    let has_legacy = legacy.try_exists().map_err(|e| e.to_string())?;
    let _migration = (has_legacy || !native::STORAGE.is_system())
        .then(|| lock_model_store(paths))
        .transpose()?;
    if has_legacy {
        prepare_inner(paths, Some(key)).map_err(String::from)?;
    } else if load(legacy)?
        .and_then(|index| index.pending_imports)
        .is_some_and(|pending| pending.contains_key(key))
    {
        return Err("Restore the missing legacy credential file before retrying migration.".into());
    }
    get_entry(paths, key, native::STORAGE)
        .map_err(|error| format!("Cannot read credentials for the current connection: {error}"))
}

pub(crate) fn keys(legacy: &Path) -> Result<BTreeSet<String>, String> {
    Ok(revisions(legacy, None)?.into_keys().collect())
}

/// Read only opaque entry identifiers from the vault index. A summary and
/// its logout bindings must describe the same committed credential versions.
pub(crate) fn active_revisions(paths: &HostPaths) -> Result<BTreeMap<String, String>, String> {
    revisions(&paths.llm_secrets_path, Some(paths))
}

fn revisions(legacy: &Path, _host: Option<&HostPaths>) -> Result<BTreeMap<String, String>, String> {
    if let Some(mut index) = load(legacy)? {
        // A failed first migration leaves a cleanup intent with no installed entries.
        if index.legacy_retired || !index.items.is_empty() || index.pending_imports.is_some() {
            index
                .items
                .extend(index.pending_imports.into_iter().flatten());
            #[cfg(target_os = "linux")]
            if let Some(host) = _host {
                index.items.retain(|_, item| {
                    item.storage != Storage::Ephemeral || host.session_credentials.contains(item)
                });
            }
            return Ok(index
                .items
                .into_iter()
                .map(|(key, item)| (key, item.id))
                .collect());
        }
    }
    Ok(legacy_values(legacy)?
        .into_keys()
        .map(|key| (key, String::new()))
        .collect())
}

// Scan the old JSON map while leaving the other values unmaterialized.
fn selected_legacy_value(legacy: &Path, selected: &str) -> Result<String, String> {
    use serde::de::{Deserializer, Error, IgnoredAny, MapAccess, Visitor};
    struct Selected<'a>(&'a str);
    impl<'de> Visitor<'de> for Selected<'_> {
        type Value = String;
        fn expecting(&self, fmt: &mut std::fmt::Formatter) -> std::fmt::Result {
            fmt.write_str("a legacy credential map")
        }
        fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<String, A::Error> {
            let mut found = None;
            while let Some(name) = map.next_key::<String>()? {
                if name == self.0 {
                    found = Some(map.next_value::<String>()?);
                } else {
                    map.next_value::<IgnoredAny>()?;
                }
            }
            found
                .filter(|value| !value.trim().is_empty())
                .ok_or_else(|| {
                    A::Error::custom("Credential awaiting migration is empty or removed.")
                })
        }
    }
    let file = fs::File::open(legacy).map_err(|e| e.to_string())?;
    let mut decoder = serde_json::Deserializer::from_reader(std::io::BufReader::new(file));
    // A malformed legacy value may contain secret text. Return only a location.
    let clean_error = |e: serde_json::Error| {
        format!(
            "Invalid legacy credential file (line {}, column {}).",
            e.line(),
            e.column()
        )
    };
    let value = (&mut decoder)
        .deserialize_map(Selected(selected))
        .map_err(clean_error)?;
    decoder.end().map_err(clean_error)?;
    Ok(value)
}

fn legacy_values(legacy: &Path) -> Result<BTreeMap<String, String>, String> {
    match read_optional_json_file(legacy)? {
        Some(value) if llm_secret_store_is_current(&value) => {
            serde_json::from_value(value).map_err(|e| e.to_string())
        }
        Some(_) => Err("Invalid legacy credential file. Original retained.".into()),
        None => Ok(BTreeMap::new()),
    }
}

#[derive(Debug)]
enum MigrationError {
    Deferred(String),
    Configuration(String),
}

impl From<String> for MigrationError {
    fn from(error: String) -> Self {
        Self::Configuration(error)
    }
}

impl From<MigrationError> for String {
    fn from(error: MigrationError) -> Self {
        match error {
            MigrationError::Deferred(message) | MigrationError::Configuration(message) => message,
        }
    }
}

/// Apply committed configuration before opening profiles. An unavailable keyring
/// can delay the first secret import without obstructing local conversation history.
pub(crate) fn prepare_startup(paths: &HostPaths) -> Result<(), String> {
    #[cfg(target_os = "linux")]
    linux::expire_session(paths)?;
    match prepare_inner(paths, None) {
        Err(MigrationError::Deferred(message)) => {
            eprintln!("System credential migration pending retry: {message}");
            Ok(())
        }
        other => other.map_err(String::from),
    }
}

#[cfg(test)]
fn prepare(paths: &HostPaths) -> Result<(), String> {
    prepare_inner(paths, None).map_err(String::from)
}

fn prepare_inner(paths: &HostPaths, selected: Option<&str>) -> Result<(), MigrationError> {
    let legacy = &paths.llm_secrets_path;
    let dest = index_path(legacy);
    let mut index = load(legacy)?.unwrap_or_default();
    if selected.is_some() {
        install_files(paths, &mut index)?;
    } else {
        finish(paths, &mut index)?;
    }
    if legacy.try_exists().map_err(|e| e.to_string())? {
        if index.legacy_retired || !index.items.is_empty() && index.pending_imports.is_none() {
            return Err(MigrationError::Configuration(
                "Legacy plaintext file found alongside a system credential index. Review the old configuration first.".into(),
            ));
        }
        if let (Some(key), Some(pending)) = (selected, index.pending_imports.as_ref()) {
            if !pending.contains_key(key) {
                return Ok(());
            }
        }
        let source = legacy_source(legacy)?;
        if index
            .import_source
            .as_ref()
            .is_some_and(|expected| expected != &source)
        {
            return Err(MigrationError::Deferred(
                "Legacy file changed during migration. Original file and verified system credentials retained.".into(),
            ));
        }
        let values = match (selected, &index.pending_imports) {
            (Some(key), Some(_)) => {
                BTreeMap::from([(key.to_owned(), selected_legacy_value(legacy, key)?)])
            }
            _ => legacy_values(legacy)?,
        };
        // Never retire a durable plaintext source into a process-only store.
        let import_storage = match Storage::selected(paths).map_err(MigrationError::Deferred)? {
            #[cfg(target_os = "linux")]
            Storage::Ephemeral => native::STORAGE,
            storage => storage,
        };
        if index.pending_imports.is_none() {
            let mut pending = BTreeMap::new();
            for (key, value) in &values {
                pending.insert(key.clone(), Item::new(value, import_storage)?);
            }
            index.pending_imports = Some(pending);
            index.import_source = Some(source);
            persist(&dest, &index)?;
        }
        let pending = index.pending_imports.as_ref().expect("initialized import");
        let keys: Vec<_> = pending
            .keys()
            .filter(|key| selected.is_none_or(|selected| key.as_str() == selected))
            .cloned()
            .collect();
        for key in keys {
            let item = &index.pending_imports.as_ref().unwrap()[&key];
            let value = values.get(&key).ok_or_else(|| {
                MigrationError::Deferred("A credential disappeared from the legacy configuration. Other entries retained.".into())
            })?;
            if item.storage.is_system() && value.len().div_ceil(PART_SIZE) != item.parts {
                return Err(MigrationError::Deferred(
                    "Credential length changed during migration. Legacy configuration retained."
                        .into(),
                ));
            }
            // An interrupted older import may already have staged a native entry.
            if item.storage.is_system() && !import_storage.is_system() {
                let replacement = Item::new(value, import_storage)?;
                let old = index
                    .pending_imports
                    .as_mut()
                    .unwrap()
                    .insert(key.clone(), replacement)
                    .unwrap();
                index.garbage.push(old);
                persist(&dest, &index)?;
            }
            write_verified(paths, &index.pending_imports.as_ref().unwrap()[&key], value)?;
            let item = index
                .pending_imports
                .as_mut()
                .unwrap()
                .remove(&key)
                .unwrap();
            index.items.insert(key, item);
            persist(&dest, &index)?;
        }
        if index
            .pending_imports
            .as_ref()
            .is_some_and(BTreeMap::is_empty)
        {
            if index.import_source.as_ref() != Some(&legacy_source(legacy)?) {
                return Err(MigrationError::Deferred(
                    "Legacy credential file changed during migration. Original retained.".into(),
                ));
            }
            index.pending_imports = None;
            index.import_source = None;
            index.legacy_retired = true;
            index.remove_legacy = true;
            persist(&dest, &index)?;
            finish(paths, &mut index)?;
        }
    } else if index.pending_imports.is_some() {
        return Err(MigrationError::Deferred(
            "Legacy credential file missing with migrations pending.".into(),
        ));
    } else if legacy
        .with_extension("json.tmp")
        .try_exists()
        .map_err(|e| e.to_string())?
    {
        // This can be the only copy from an interrupted pre-migration save.
        return Err(MigrationError::Configuration(
            "An uncommitted legacy credential file was retained for recovery.".into(),
        ));
    }
    Ok(())
}

#[derive(Debug)]
pub(crate) enum UpdateError {
    BeforeCommit(String),
    AfterCommit(String),
}

impl From<String> for UpdateError {
    fn from(message: String) -> Self {
        Self::BeforeCommit(message)
    }
}

impl From<UpdateError> for String {
    fn from(error: UpdateError) -> Self {
        match error {
            UpdateError::BeforeCommit(message) | UpdateError::AfterCommit(message) => message,
        }
    }
}

fn prepare_update(paths: &HostPaths, changes: &Changes) -> Result<Index, UpdateError> {
    if !changes.is_empty() {
        let legacy = &paths.llm_secrets_path;
        if legacy.try_exists().map_err(|e| e.to_string())? {
            for key in changes.keys() {
                prepare_inner(paths, Some(key)).map_err(String::from)?;
            }
        } else if load(legacy)?
            .and_then(|index| index.pending_imports)
            .is_some_and(|pending| changes.keys().any(|key| pending.contains_key(key)))
        {
            return Err(UpdateError::BeforeCommit(
                "Restore the missing legacy credential file before retrying migration.".into(),
            ));
        }
    }
    let mut index = load(&paths.llm_secrets_path)?.unwrap_or_default();
    finish(paths, &mut index)?;
    Ok(index)
}

pub(crate) fn update(
    paths: &HostPaths,
    profiles: &Value,
    changes: Changes,
    destination: Option<Storage>,
) -> Result<(), UpdateError> {
    let index = prepare_update(paths, &changes)?;
    if changes.is_empty() {
        return persist_commit(&paths.llm_profiles_path, profiles);
    }
    let storage = match destination {
        Some(storage) => storage,
        None if changes.values().any(Option::is_some) => Storage::selected(paths)?,
        None => native::STORAGE,
    };
    change(paths, index, Some(profiles), changes, storage)
}

// Token rotation has no profile edit. Preserve both the current profile
// document and the original store, including process-only grants.
pub(crate) fn rotate(
    _writer: &ModelStoreLock,
    paths: &HostPaths,
    key: &str,
    revision: &str,
    value: String,
) -> Result<(), UpdateError> {
    let changes = [(key.to_owned(), Some(value))].into();
    let index = prepare_update(paths, &changes)?;
    let item = index
        .items
        .get(key)
        .filter(|item| item.id == revision)
        .ok_or_else(|| "Authorization changed. Retry this operation.".to_owned())?;
    let storage = item.storage;
    change(paths, index, None, changes, storage)
}

fn write_verified(paths: &HostPaths, item: &Item, value: &str) -> Result<(), MigrationError> {
    match item.storage {
        Storage::System => {
            let service = service(&paths.llm_secrets_path);
            for (part, bytes) in value.as_bytes().chunks(PART_SIZE).enumerate() {
                native::set(&service, &account(item, part), bytes).map_err(|e| {
                    #[cfg(target_os = "linux")]
                    let e = linux::write_error(paths, e);
                    MigrationError::Deferred(format!("Failed to write system credential: {e}"))
                })?;
            }
        }
        #[cfg(unix)]
        Storage::EncryptedFile => {
            encrypted_file::write(paths, item, value).map_err(MigrationError::Deferred)?
        }
        #[cfg(target_os = "linux")]
        Storage::Ephemeral => paths.session_credentials.write(item, value),
    }
    let stored = read_item(paths, item).map_err(|e| {
        MigrationError::Deferred(format!("Failed to read back new credential: {e}"))
    })?;
    if stored != value {
        return Err(MigrationError::Configuration(
            "Credential write verification failed.".into(),
        ));
    }
    Ok(())
}

fn change(
    paths: &HostPaths,
    mut index: Index,
    profiles: Option<&Value>,
    changes: Changes,
    storage: Storage,
) -> Result<(), UpdateError> {
    let legacy = &paths.llm_secrets_path;
    let dest = index_path(legacy);
    let mut staged = Vec::new();
    for (key, value) in &changes {
        if let Some(value) = value {
            if value.is_empty() {
                return Err(UpdateError::BeforeCommit(
                    "Credentials cannot be empty.".into(),
                ));
            }
            let item = Item::new(value, storage)?;
            staged.push((key, value, item));
        }
    }
    // Until the second atomic index replacement, every new part is disposable
    // and the old profile and entries are authoritative.
    let previous_garbage = index.garbage.len();
    index
        .garbage
        .extend(staged.iter().map(|(_, _, item)| item.clone()));
    persist(&dest, &index)?;
    for (_, value, item) in &staged {
        write_verified(paths, item, value).map_err(String::from)?;
    }
    index.garbage.truncate(previous_garbage);
    index
        .garbage
        .extend(changes.keys().filter_map(|key| index.items.remove(key)));
    for (key, _, item) in staged {
        index.items.insert(key.clone(), item);
    }
    if let Some(profiles) = profiles {
        index.profiles_to_install = Some(profiles.clone());
    }
    index.legacy_retired = index.pending_imports.is_none();
    // The second index replacement publishes the new credentials and profile
    // together. Installation and cleanup can be retried from that index.
    persist_commit(&dest, &index)?;
    finish(paths, &mut index).map_err(UpdateError::AfterCommit)
}

#[cfg(test)]
mod startup_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn locked_vault_retains_legacy_values_and_failed_first_save_does_not_block_an_empty_host() {
        let root = tempfile::tempdir().unwrap();
        let paths = HostPaths::at(root.path());
        let legacy = &paths.llm_secrets_path;
        fs::create_dir_all(legacy.parent().unwrap()).unwrap();
        let scope = service(legacy);
        native::lock(&scope, true);
        prepare(&paths).unwrap();
        let updates = [("first".into(), Some("new sample".into()))].into();
        assert!(matches!(
            update(&paths, &json!({}), updates, None),
            Err(UpdateError::BeforeCommit(message)) if message.contains("locked")
        ));
        assert!(!legacy.exists());
        prepare(&paths).unwrap();
        let original = json!({"inherited":"old sample"});
        crate::atomic_write_json(legacy, &original).unwrap();
        assert!(prepare(&paths).unwrap_err().contains("locked"));
        assert_eq!(read_optional_json_file(legacy).unwrap().unwrap(), original);
        native::lock(&scope, false);
        prepare(&paths).unwrap();
        assert!(!legacy.exists());
        assert_eq!(
            get(&paths, "inherited", native::STORAGE)
                .unwrap()
                .as_deref(),
            Some("old sample")
        );
        assert_eq!(get(&paths, "first", native::STORAGE).unwrap(), None);
        assert!(load(legacy).unwrap().unwrap().garbage.is_empty());
    }

    #[test]
    fn migrates_all_legacy_references_removes_plaintext_and_is_instance_scoped() {
        let root = tempfile::tempdir().unwrap();
        let paths = HostPaths::at(root.path());
        let legacy = &paths.llm_secrets_path;
        let oauth = format!(
            "{}授\0{}",
            "x".repeat(PART_SIZE - 1),
            "authorization-fixture授权".repeat(900)
        );
        crate::atomic_write_json(
            legacy,
            &json!({"model": "fixture-model-key", "unused": oauth}),
        )
        .unwrap();
        fs::write(legacy.with_extension("json.tmp"), "old provisional bytes").unwrap();
        prepare(&paths).unwrap();
        assert!(!legacy.exists() && !legacy.with_extension("json.tmp").exists());
        assert_eq!(
            get(&paths, "unused", native::STORAGE).unwrap().unwrap(),
            oauth
        );
        let item = &load(legacy).unwrap().unwrap().items["unused"];
        assert!(item.parts > 1);
        assert_eq!(item.parts, oauth.len().div_ceil(PART_SIZE));
        for (part, expected) in oauth.as_bytes().chunks(PART_SIZE).enumerate() {
            let bytes = native::get(&service(legacy), &account(item, part)).unwrap();
            assert_eq!(bytes, expected);
        }
        assert_eq!(
            keys(legacy).unwrap(),
            BTreeSet::from(["model".into(), "unused".into()])
        );
        let saved = fs::read_to_string(index_path(legacy)).unwrap();
        assert!(!saved.contains("fixture-model-key") && !saved.contains("authorization-fixture"));
        let other_root = tempfile::tempdir().unwrap();
        let other = HostPaths::at(other_root.path());
        persist(
            &index_path(&other.llm_secrets_path),
            &load(legacy).unwrap().unwrap(),
        )
        .unwrap();
        assert!(get(&other, "model", native::STORAGE).is_err());
        prepare(&paths).unwrap();
        crate::atomic_write_json(legacy, &json!({"model":"stale"})).unwrap();
        assert!(prepare(&paths).is_err());
        assert_eq!(
            get(&paths, "model", native::STORAGE).unwrap().as_deref(),
            Some("fixture-model-key")
        );
        assert!(legacy.exists());
    }

    #[test]
    fn revoked_last_credential_cannot_be_restored_by_a_stale_legacy_file() {
        let root = tempfile::tempdir().unwrap();
        let paths = HostPaths::at(root.path());
        let legacy = &paths.llm_secrets_path;
        crate::atomic_write_json(legacy, &json!({"model":"obsolete"})).unwrap();
        prepare(&paths).unwrap();
        update(&paths, &json!({}), [("model".into(), None)].into(), None).unwrap();
        crate::atomic_write_json(legacy, &json!({"model":"obsolete"})).unwrap();
        assert!(prepare(&paths).is_err());
        assert_eq!(get(&paths, "model", native::STORAGE).unwrap(), None);
    }

    #[test]
    fn recovery_discards_uncommitted_parts_and_replays_committed_profile_before_deletion() {
        let root = tempfile::tempdir().unwrap();
        let paths = HostPaths::at(root.path());
        let legacy = &paths.llm_secrets_path;
        let service_name = {
            fs::create_dir_all(legacy.parent().unwrap()).unwrap();
            service(legacy)
        };
        let abandoned = Item {
            id: "fixture-abandoned".into(),
            parts: 2,
            storage: Storage::System,
        };
        native::set(&service_name, &account(&abandoned, 0), b"incomplete").unwrap();
        let mut index = Index {
            garbage: vec![abandoned.clone()],
            ..Default::default()
        };
        persist(&index_path(legacy), &index).unwrap();
        prepare(&paths).unwrap();
        assert!(native::get(&service_name, &account(&abandoned, 0)).is_err());
        let live = Item {
            id: "fixture-live".into(),
            parts: 1,
            storage: Storage::System,
        };
        native::set(&service_name, &account(&live, 0), b"new value").unwrap();
        index.items.insert("active".into(), live);
        index.profiles_to_install = Some(json!({"fixture":"new-profile"}));
        index.remove_legacy = true;
        crate::atomic_write_json(legacy, &json!({"active":"old value"})).unwrap();
        persist(&index_path(legacy), &index).unwrap();
        prepare(&paths).unwrap();
        assert_eq!(
            read_optional_json_file(&paths.llm_profiles_path)
                .unwrap()
                .unwrap()["fixture"],
            "new-profile"
        );
        assert!(!legacy.exists());
        assert_eq!(
            get(&paths, "active", native::STORAGE).unwrap().as_deref(),
            Some("new value")
        );
        assert!(load(legacy).unwrap().unwrap().profiles_to_install.is_none());
    }
}
