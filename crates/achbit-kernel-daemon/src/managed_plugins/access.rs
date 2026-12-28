//! Re-check revocation at consumption, including after a disable/enable cycle.
use super::{
    catalog, preinstall,
    store::{self, Installed, Registry},
    NativePlugin,
};
use crate::{read_optional_json_file, HostPaths};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    fs,
    path::{Path, PathBuf},
};

pub(crate) enum Selection {
    Removed,
    Installed {
        executable: PathBuf,
        lease: std::sync::Arc<super::ReaderLease>,
        sha256: String,
        generation: u64,
    },
}

pub(super) fn disabled(settings: &Value) -> Result<Vec<String>, String> {
    match settings.get("plugins.disabled") {
        None => Ok(Vec::new()),
        Some(Value::String(text)) => serde_json::from_str(text).map_err(|e| e.to_string()),
        Some(_) => Err("Invalid plugins.disabled preference".into()),
    }
}

pub(super) fn settings_file() -> Result<PathBuf, String> {
    let dirs = achbit_host_connection::UserDirectories::resolve().map_err(|e| e.to_string())?;
    Ok(HostPaths::in_directories(&dirs).settings_path)
}

fn epoch(plugin: NativePlugin, settings: &Path) -> Result<u64, String> {
    let value = read_optional_json_file(
        &settings.with_file_name(format!("{}-revocation.json", plugin.slug())),
    )?;
    match value {
        None => Ok(0),
        Some(v) => v
            .as_u64()
            .ok_or_else(|| format!("Invalid {} revocation counter", plugin.name())),
    }
}

fn settings_lock_file(path: &Path) -> Result<fs::File, String> {
    let parent = path.parent().ok_or("Missing settings directory")?;
    fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(path.with_file_name("settings-write.lock"))
        .map_err(|e| e.to_string())
}

// Credential retirement already holds GUI state and the model store lock.
pub(crate) fn guard_preferences(path: &Path) -> Result<(fs::File, Value), String> {
    let lock = settings_lock_file(path)?;
    fs2::FileExt::try_lock_exclusive(&lock).map_err(|e| {
        if e.raw_os_error() == fs2::lock_contended_error().raw_os_error() {
            "Preferences are busy. Try again.".to_owned()
        } else {
            e.to_string()
        }
    })?;
    Ok((lock, preferences(path)?))
}

fn lock_settings(path: &Path) -> Result<fs::File, String> {
    let lock = settings_lock_file(path)?;
    fs2::FileExt::lock_exclusive(&lock).map_err(|e| e.to_string())?;
    Ok(lock)
}

pub(crate) fn launch_guard() -> Result<(fs::File, std::sync::MutexGuard<'static, ()>), String> {
    // Final authorization and process creation share a generation.
    // Lock order: configuration, catalog publication, registry reads.
    let lock = lock_settings(&settings_file()?)?;
    Ok((lock, catalog::publication_guard()?))
}

fn effective(raw: &Value) -> Result<Value, String> {
    if !raw.is_object() {
        return Err("Invalid user settings".into());
    }
    disabled(raw)?;
    let mut settings = crate::settings_api::default_user_settings();
    crate::merge_object(&mut settings, raw);
    Ok(settings)
}

// Keep the raw snapshot for write conflicts. An absent key and its explicit
// default display identically but are distinct editor baselines.
pub(crate) fn preference_snapshot(path: &Path) -> Result<(Value, Value), String> {
    let raw = read_optional_json_file(path)?.unwrap_or_else(|| json!({}));
    let current = effective(&raw)?;
    Ok((raw, current))
}

pub(crate) fn preferences(path: &Path) -> Result<Value, String> {
    preference_snapshot(path).map(|(_, settings)| settings)
}

// Apply just the keys explicitly submitted. Starting from the latest raw file
// preserves both missing keys and values committed by another Host.
pub(crate) fn publish_preferences(
    path: &Path,
    previous_raw: &Value,
    patch: &Value,
    expected: Option<&Value>,
    expected_revision: Option<(NativePlugin, u64)>,
) -> Result<(), String> {
    let _lock = lock_settings(path)?;
    let mut merged = read_optional_json_file(path)?.unwrap_or_else(|| json!({}));
    let current = effective(&merged)?;
    if &merged != previous_raw || expected.is_some_and(|v| v != &current["plugins.disabled"]) {
        return Err("Preferences changed. Refresh settings before saving.".into());
    }
    if let Some((plugin, planned)) = expected_revision {
        if planned != revision(plugin, &store::registry(&store::root(plugin)?)?)? {
            return Err(format!(
                "{} changed since confirmation. Review a new plan.",
                plugin.name()
            ));
        }
    }
    // A model-only save still checks its snapshot under the lock, but must
    // not create or rewrite an otherwise untouched settings file.
    if patch.as_object().is_some_and(|fields| fields.is_empty()) {
        return Ok(());
    }
    crate::merge_object(&mut merged, patch);
    let old = disabled(&current)?;
    let updated = disabled(&merged)?;
    if expected.is_none() && old.iter().any(|id| !updated.contains(id)) {
        return Err("This window cannot safely remove disabled entries. Use the current plugin management page.".into());
    }
    for plugin in NativePlugin::ALL {
        let was_disabled = old.iter().any(|id| id == plugin.uri());
        let now_disabled = updated.iter().any(|id| id == plugin.uri());
        if !was_disabled && now_disabled {
            crate::atomic_write_json(
                &path.with_file_name(format!("{}-revocation.json", plugin.slug())),
                &json!(epoch(plugin, path)?
                    .checked_add(1)
                    .ok_or("Revocation overflow")?),
            )?;
        }
    }
    crate::atomic_write_json(path, &merged)
}

pub(crate) fn enabled(plugin: NativePlugin) -> Result<bool, String> {
    let settings = read_optional_json_file(&settings_file()?)?.unwrap_or_else(|| json!({}));
    Ok(!disabled(&settings)?.iter().any(|id| id == plugin.uri()))
}

fn exposure(plugin: NativePlugin, reg: &Registry) -> Result<u64, String> {
    let epoch = epoch(plugin, &settings_file()?)?;
    Ok((epoch << 32) | reg.generation)
}

pub(super) fn revision(plugin: NativePlugin, reg: &Registry) -> Result<u64, String> {
    // Keep JSON integers exactly representable by all clients.
    let bytes = Sha256::digest(
        format!(
            "{}:{}:{}:{}",
            preinstall::release(plugin)
                .map(|r| r.map_or("absent", |r| r.sha256.as_str()))
                .unwrap_or("invalid"),
            reg.revision,
            exposure(plugin, reg)?,
            enabled(plugin)?
        )
        .as_bytes(),
    );
    Ok(u64::from_le_bytes(bytes[..8].try_into().unwrap()) & ((1u64 << 52) - 1))
}

pub(super) fn executable(
    plugin: NativePlugin,
    root: &Path,
    item: &Installed,
) -> Result<PathBuf, String> {
    if !store::instance_id(&item.instance) {
        return Err("Invalid Native plugin instance".into());
    }
    let directory = store::objects(plugin, root)?.join(&item.instance);
    if directory.is_symlink() {
        return Err("Native plugin instance must not be a link.".into());
    }
    Ok(directory.join(format!(
        "{}{}",
        plugin.entry(),
        std::env::consts::EXE_SUFFIX
    )))
}

// Keep discovery bounded even if a receipt has become a pipe or a huge file.
fn receipt(path: &Path) -> Result<Value, String> {
    use std::io::Read;
    let file = path.with_file_name("release.json");
    let mut opts = fs::File::options();
    opts.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let problem = "Missing or changed Native plugin receipt. Repair the installed version.";
    if file.is_symlink() {
        return Err(problem.into());
    }
    let input = opts.open(file).map_err(|e| format!("{problem} {e}"))?;
    if !input.metadata().map_err(|e| e.to_string())?.is_file() {
        return Err(problem.into());
    }
    let mut bytes = Vec::new();
    // Even the whole market index is capped at 2 MiB.
    const LIMIT: u64 = 4 * 1024 * 1024;
    input
        .take(LIMIT + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    if bytes.len() as u64 > LIMIT {
        return Err(problem.into());
    }
    serde_json::from_slice(&bytes).map_err(|e| format!("{problem} {e}"))
}

fn checked_path(plugin: NativePlugin, root: &Path, item: &Installed) -> Result<PathBuf, String> {
    catalog::check_installed(plugin, &item.release)?;
    let file = executable(plugin, root, item)?;
    check_file(&file, item.release.executable_size)?;
    Ok(file)
}
pub(super) fn check_file(file: &Path, expected_size: u64) -> Result<(), String> {
    let meta = file
        .symlink_metadata()
        .map_err(|e| format!("Native plugin: {e}"))?;
    if !meta.is_file() || meta.len() != expected_size {
        return Err("Native plugin file has changed. Repair the installed version.".into());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if meta.permissions().mode() & 0o111 == 0 {
            return Err("Native plugin is not executable".into());
        }
    }
    Ok(())
}

pub(super) fn validate(
    plugin: NativePlugin,
    root: &Path,
    item: &Installed,
    full: bool,
) -> Result<PathBuf, String> {
    let file = checked_path(plugin, root, item)?;
    if receipt(&file)? != json!(item.release) {
        return Err(
            "Missing or changed Native plugin receipt. Repair the installed version.".into(),
        );
    }
    if full {
        verify_digest(&file, &item.release.executable_sha256)?;
    }
    Ok(file)
}

pub(super) fn verify_digest(file: &Path, expected: &str) -> Result<(), String> {
    let mut opts = fs::File::options();
    opts.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let mut reader = opts.open(file).map_err(|e| e.to_string())?;
    if !reader.metadata().map_err(|e| e.to_string())?.is_file() {
        return Err("Expected a regular native program".into());
    }
    let mut hash = Sha256::new();
    std::io::copy(&mut reader, &mut hash).map_err(|e| e.to_string())?;
    if format!("{:x}", hash.finalize()) != expected {
        return Err("Native plugin digest mismatch. Repair the installed version.".into());
    }
    Ok(())
}

pub(crate) fn selection(plugin: NativePlugin) -> Result<Selection, String> {
    let root = store::root(plugin)?;
    let _selection = catalog::publication_guard()?;
    let reg = store::registry(&root)?;
    let generation = exposure(plugin, &reg)?;
    match reg.current {
        Some(item) => Ok(Selection::Installed {
            executable: {
                crate::local_agent_cli::NativeExecutable::check_runtime(plugin)?;
                let program = validate(plugin, &root, &item, false)?;
                super::status_projection::reject_known_damage(
                    plugin,
                    &program,
                    &item.release.executable_sha256,
                    false,
                )?;
                program
            },
            lease: super::ReaderLease::acquire(
                store::objects(plugin, &root)?.join(&item.instance),
            )?,
            sha256: item.release.executable_sha256,
            generation,
        }),
        None if reg.removed || !plugin.bundled() => Ok(Selection::Removed),
        None => {
            #[cfg(test)]
            if option_env!("ACHBIT_PREINSTALL_SHA256").is_none() {
                let executable = PathBuf::from(plugin.entry());
                return Ok(Selection::Installed {
                    lease: super::ReaderLease::acquire(executable.clone())?,
                    executable,
                    sha256: String::new(),
                    generation,
                });
            }
            let executable = preinstall::validate(plugin, false)?;
            let lease = super::ReaderLease::acquire(
                executable
                    .parent()
                    .ok_or("Missing application directory")?
                    .to_owned(),
            )?;
            let release = preinstall::release(plugin)?.ok_or("Missing desktop plugin")?;
            super::status_projection::reject_known_damage(
                plugin,
                &executable,
                &release.executable_sha256,
                true,
            )?;
            Ok(Selection::Installed {
                executable,
                lease,
                sha256: release.executable_sha256.clone(),
                generation,
            })
        }
    }
}

fn verify_selection(plugin: NativePlugin, generation: u64) -> Result<(), String> {
    let reg = store::registry(&store::root(plugin)?)?;
    if generation != exposure(plugin, &reg)? || reg.removed || !enabled(plugin)? {
        return Err("Native plugin selection was revoked. Select it again.".into());
    }
    Ok(())
}

pub(crate) fn verify_execution(
    plugin: NativePlugin,
    path: &Path,
    sha256: &str,
    generation: u64,
) -> Result<(), String> {
    verify_selection(plugin, generation)?;
    #[cfg(test)]
    if option_env!("ACHBIT_PREINSTALL_SHA256").is_none()
        && plugin.bundled()
        && path == Path::new(plugin.entry())
        && sha256.is_empty()
    {
        return Ok(());
    }
    if plugin.bundled() && preinstall::path(plugin).as_deref() == Ok(path) {
        let release = preinstall::release(plugin)?.ok_or("Missing application release")?;
        if release.executable_sha256 != sha256 || preinstall::validate(plugin, false)? != path {
            return Err("The application release no longer matches the request".into());
        }
        return Ok(());
    }
    let root = store::root(plugin)?;
    let directory = path.parent().ok_or("Missing Native plugin directory")?;
    let release = receipt(path)?;
    let item = Installed {
        instance: directory
            .file_name()
            .and_then(|v| v.to_str())
            .ok_or("Invalid Native plugin path")?
            .to_owned(),
        release: serde_json::from_value(release).map_err(|e| e.to_string())?,
    };
    if item.release.executable_sha256 != sha256 || checked_path(plugin, &root, &item)? != path {
        return Err("Native plugin no longer matches the prepared request".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn receipt_is_bounded_to_a_regular_file_next_to_the_program() {
        let root = tempfile::tempdir().unwrap();
        let program = root.path().join("achbit-plugin-pdf");
        let file = root.path().join("release.json");
        assert!(receipt(&program).is_err());
        fs::write(&file, b"{}").unwrap();
        assert_eq!(receipt(&program).unwrap(), json!({}));
        fs::File::create(&file)
            .unwrap()
            .set_len(5 * 1024 * 1024)
            .unwrap();
        assert!(receipt(&program).is_err());
        #[cfg(unix)]
        {
            fs::remove_file(&file).unwrap();
            fs::write(&program, b"{}").unwrap();
            std::os::unix::fs::symlink(&program, &file).unwrap();
            assert!(receipt(&program).is_err());
        }
    }

    #[test]
    fn stale_windows_cannot_reenable_pdf_or_overwrite_unrelated_preferences() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("settings.json");
        let raw = json!({"plugins.disabled":"[]","choice":"old"});
        let old = raw.clone();
        let disabled_raw =
            json!({"plugins.disabled":json!([NativePlugin::Pdf.uri()]).to_string(),"choice":"old"});
        let off = disabled_raw.clone();
        crate::atomic_write_json(&path, &raw).unwrap();
        publish_preferences(
            &path,
            &preference_snapshot(&path).unwrap().0,
            &json!({"plugins.disabled":off["plugins.disabled"]}),
            Some(&old["plugins.disabled"]),
            None,
        )
        .unwrap();
        assert!(publish_preferences(&path, &off, &raw, None, None).is_err());
        let generation = epoch(NativePlugin::Pdf, &path).unwrap();
        assert_eq!(generation, 1);
        assert!(publish_preferences(&path, &old, &raw, None, None).is_err());
        assert!(
            publish_preferences(&path, &off, &raw, Some(&old["plugins.disabled"]), None).is_err()
        );
        assert_eq!(
            read_optional_json_file(&path).unwrap(),
            Some(disabled_raw.clone())
        );
        publish_preferences(&path, &off, &raw, Some(&off["plugins.disabled"]), None).unwrap();
        assert_eq!(epoch(NativePlugin::Pdf, &path).unwrap(), generation);
        let changed = json!({"plugins.disabled":"[]","choice":"latest"});
        crate::atomic_write_json(&path, &changed).unwrap();
        let mut competing = off.clone();
        competing["choice"] = json!("another");
        assert!(publish_preferences(
            &path,
            &old,
            &competing,
            Some(&old["plugins.disabled"]),
            None
        )
        .is_err());
        assert_eq!(read_optional_json_file(&path).unwrap(), Some(changed));
        publish_preferences(
            &path,
            &preference_snapshot(&path).unwrap().0,
            &json!({"plugins.disabled":off["plugins.disabled"]}),
            Some(&old["plugins.disabled"]),
            None,
        )
        .unwrap();
        let after = read_optional_json_file(&path).unwrap().unwrap();
        assert_eq!(after["choice"], "latest");
        assert_eq!(after["plugins.disabled"], off["plugins.disabled"]);
    }

    #[test]
    fn disabling_one_provider_never_revokes_the_other_provider() {
        let parent = tempfile::tempdir().unwrap();
        let file = parent.path().join("settings.json");
        for (disabled, expected) in [
            (vec![NativePlugin::Arxiv.uri()], (0, 1)),
            (
                vec![NativePlugin::Pdf.uri(), NativePlugin::Arxiv.uri()],
                (1, 1),
            ),
            (vec![NativePlugin::Pdf.uri()], (1, 1)),
            (vec![NativePlugin::Arxiv.uri()], (1, 2)),
        ] {
            let (raw, current) = preference_snapshot(&file).unwrap();
            let change = json!({"plugins.disabled":json!(disabled).to_string()});
            publish_preferences(
                &file,
                &raw,
                &change,
                Some(&current["plugins.disabled"]),
                None,
            )
            .unwrap();
            assert_eq!(
                (
                    epoch(NativePlugin::Pdf, &file).unwrap(),
                    epoch(NativePlugin::Arxiv, &file).unwrap()
                ),
                expected
            );
        }
    }
}
