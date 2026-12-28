use super::*;
use achbit_host_connection::credential_mode::CredentialMode;

/// Owned by one Host and scoped to its configuration lease. Keep values out of Debug.
#[derive(Default)]
pub(crate) struct SessionCredentials {
    values: parking_lot::Mutex<BTreeMap<String, String>>,
    lease: std::sync::OnceLock<fs::File>,
}

impl std::fmt::Debug for SessionCredentials {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("SessionCredentials(..)")
    }
}

impl SessionCredentials {
    pub(super) fn write(&self, item: &Item, value: &str) {
        self.values.lock().insert(item.id.clone(), value.to_owned());
    }

    pub(super) fn read(&self, item: &Item) -> Result<String, String> {
        self.values.lock().get(&item.id).cloned().ok_or_else(|| {
            "The Host session ended. Sign in again or supply the API key again.".into()
        })
    }

    pub(super) fn contains(&self, item: &Item) -> bool {
        self.values.lock().contains_key(&item.id)
    }

    pub(super) fn remove(&self, item: &Item) {
        self.values.lock().remove(&item.id);
    }
}

pub(super) fn expire_session(paths: &HostPaths) -> Result<(), String> {
    // Only the first live Host may expire old entries. The model write lock
    // serializes startup while we convert this Linux directory lease to shared.
    let lease = fs::File::open(&paths.directories.config_dir).map_err(|e| e.to_string())?;
    let first = match fs2::FileExt::try_lock_exclusive(&lease) {
        Ok(()) => true,
        Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => false,
        Err(e) => return Err(e.to_string()),
    };
    fs2::FileExt::try_lock_shared(&lease).map_err(|e| e.to_string())?;
    paths.session_credentials.lease.get_or_init(|| lease);
    if !first {
        return Ok(());
    }
    let legacy = &paths.llm_secrets_path;
    if let Some(mut index) = load(legacy)? {
        // The profile retains its reference, preventing accidental use of a global API key.
        let before = index.items.len();
        index
            .items
            .retain(|_, item| item.storage != Storage::Ephemeral);
        if index.items.len() != before {
            persist(&index_path(legacy), &index)?;
        }
    }
    Ok(())
}

pub(super) fn selected(paths: &HostPaths) -> Result<Storage, String> {
    match CredentialMode::read(&paths.directories.data_dir)
        .map_err(|e| format!("Cannot read credential storage preference: {e}"))?
    {
        CredentialMode::Auto | CredentialMode::Keyring => Ok(Storage::System),
        CredentialMode::File => Ok(Storage::EncryptedFile),
        CredentialMode::Ephemeral => Ok(Storage::Ephemeral),
    }
}

pub(super) fn write_error(paths: &HostPaths, error: String) -> String {
    if matches!(
        CredentialMode::read(&paths.directories.data_dir),
        Ok(CredentialMode::Auto)
    ) {
        format!("{error} On a headless Host, choose `achbit-cli auth storage ephemeral` (memory only) or `achbit-cli auth storage file` (encrypted on this server), then retry.")
    } else {
        error
    }
}

pub(super) fn preflight(paths: &HostPaths, storage: Storage) -> Result<(), String> {
    // Check the actual Host environment before issuing a device code. In particular,
    // the user's SSH shell and the running Host can have different D-Bus sessions.
    for path in [&paths.llm_secrets_path, &paths.llm_profiles_path] {
        let parent = path.parent().ok_or("Configuration directory missing.")?;
        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        tempfile::NamedTempFile::new_in(parent).map_err(|e| e.to_string())?;
    }
    let sample = "Achbit storage check";
    let item = Item::new(sample, storage)?;
    let check = write_verified(paths, &item, sample).map_err(String::from);
    let cleanup = remove_item(paths, &item);
    check.and(cleanup)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::os::unix::fs::{symlink, PermissionsExt};

    #[test]
    fn no_silent_fallback_and_no_destructive_import_to_memory() {
        let root = tempfile::tempdir().unwrap();
        let paths = HostPaths::at(root.path());
        let legacy = &paths.llm_secrets_path;
        crate::atomic_write_json(legacy, &json!({"one":"existing key"})).unwrap();
        native::lock(&service(legacy), true);
        for mode in [CredentialMode::Auto, CredentialMode::Keyring] {
            mode.save(&paths.directories.data_dir).unwrap();
            let error = Storage::for_login(&paths).err().unwrap();
            assert!(error.contains("locked"));
            assert_eq!(
                error.contains("auth storage file"),
                mode == CredentialMode::Auto
            );
            assert!(!paths
                .directories
                .data_dir
                .join("model-credentials.key")
                .exists());
        }
        CredentialMode::Ephemeral
            .save(&paths.directories.data_dir)
            .unwrap();
        assert!(Storage::for_login(&paths).unwrap() == Storage::Ephemeral);
        prepare_startup(&paths).unwrap();
        assert!(legacy.exists());
        assert!(read(&paths, "one").unwrap_err().contains("locked"));
        CredentialMode::File
            .save(&paths.directories.data_dir)
            .unwrap();
        prepare_startup(&paths).unwrap();
        assert!(!legacy.exists());
        assert_eq!(
            read(&paths, "one").unwrap().as_deref(),
            Some("existing key")
        );
    }

    #[test]
    fn mixed_stores_keep_values_out_of_metadata_and_expire_only_session_keys() {
        let root = tempfile::tempdir().unwrap();
        let paths = HostPaths::at(root.path());
        let legacy = &paths.llm_secrets_path;
        let dir = legacy.with_file_name("encrypted-credentials");
        for (mode, key) in [
            (CredentialMode::File, "saved"),
            (CredentialMode::Ephemeral, "session"),
        ] {
            mode.save(&paths.directories.data_dir).unwrap();
            let changes = [(key.into(), Some(format!("sensitive-{key}")))].into();
            update(&paths, &json!({}), changes, None).unwrap();
            assert_eq!(
                read(&paths, key).unwrap().unwrap(),
                format!("sensitive-{key}")
            );
        }
        assert_eq!(
            fs::metadata(&dir).unwrap().permissions().mode() & 0o777,
            0o700
        );
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
        assert!(!fs::read_to_string(index_path(legacy))
            .unwrap()
            .contains("sensitive-"));
        assert!(!format!("{paths:?}").contains("sensitive-"));
        let reopened = HostPaths::at(root.path());
        prepare_startup(&reopened).unwrap();
        assert_eq!(keys(legacy).unwrap(), BTreeSet::from(["saved".into()]));
        assert_eq!(read(&reopened, "session").unwrap(), None);
        assert_eq!(
            read(&reopened, "saved").unwrap().as_deref(),
            Some("sensitive-saved")
        );
        update(&reopened, &json!({}), [("saved".into(), None)].into(), None).unwrap();
        assert_eq!(fs::read_dir(dir).unwrap().count(), 0);
    }

    #[test]
    fn unsafe_directory_blocks_login_before_credentials_are_requested() {
        let root = tempfile::tempdir().unwrap();
        let paths = HostPaths::at(root.path());
        CredentialMode::File
            .save(&paths.directories.data_dir)
            .unwrap();
        let dir = paths
            .llm_secrets_path
            .with_file_name("encrypted-credentials");
        fs::create_dir_all(&dir).unwrap();
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o755)).unwrap();
        assert!(Storage::for_login(&paths).is_err());
        fs::remove_dir(&dir).unwrap();
        let outside = tempfile::tempdir().unwrap();
        symlink(outside.path(), &dir).unwrap();
        assert!(Storage::for_login(&paths).is_err());
        assert_eq!(fs::read_dir(outside.path()).unwrap().count(), 0);
    }
}
