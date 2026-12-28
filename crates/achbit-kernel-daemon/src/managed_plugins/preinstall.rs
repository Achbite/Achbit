//! A read-only, versioned source of the same releases as managed installs.
//! Only the small pinned inventory is kept in memory. Program bytes are
//! still bound and validated by the ordinary independent execution path.
use super::{access, catalog, status_projection, store, NativePlugin, Release};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs,
    io::Read,
    path::{Path, PathBuf},
    sync::OnceLock,
};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Inventory {
    schema_version: u32,
    target: String,
    revision: u64,
    index_sha256: String,
    plugins: BTreeMap<String, Release>,
    guide: BTreeMap<String, String>,
}
struct Baseline {
    root: PathBuf,
    inventory: Inventory,
    index: Vec<u8>,
}

fn read(path: &Path, digest: &str) -> Result<Vec<u8>, String> {
    let mut opts = fs::File::options();
    opts.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let file = opts
        .open(path)
        .map_err(|e| format!("Missing application resource {}: {e}", path.display()))?;
    if !file.metadata().map_err(|e| e.to_string())?.is_file() {
        return Err("Expected a regular application resource".into());
    }
    const LIMIT: u64 = 2 * 1024 * 1024;
    let mut bytes = Vec::new();
    file.take(LIMIT + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    if bytes.len() as u64 > LIMIT || format!("{:x}", Sha256::digest(&bytes)) != digest {
        return Err("Preinstalled resource differs from this application build".into());
    }
    Ok(bytes)
}

fn load() -> Result<Baseline, String> {
    let pin = option_env!("ACHBIT_PREINSTALL_SHA256").ok_or("Missing desktop preinstall lock")?;
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let dir = exe.parent().ok_or("Missing application directory")?;
    let root = achbit_host_connection::runtime_root(dir)
        .map_err(|e| e.to_string())?
        .join("preinstalled");
    let inventory: Inventory = serde_json::from_slice(&read(&root.join("preinstall.json"), pin)?)
        .map_err(|e| e.to_string())?;
    if inventory.schema_version != 1
        || inventory.target != catalog::target()
        || inventory.plugins.len() != NativePlugin::ALL.iter().filter(|p| p.bundled()).count()
    {
        return Err("Unexpected desktop preinstall contract".into());
    }
    let index = read(&root.join("plugins.json"), &inventory.index_sha256)?;
    catalog::verify_baseline(&index, inventory.revision, &inventory.plugins)?;
    Ok(Baseline {
        root,
        inventory,
        index,
    })
}
fn baseline() -> Result<&'static Baseline, String> {
    static BASE: OnceLock<Result<Baseline, String>> = OnceLock::new();
    BASE.get_or_init(load).as_ref().map_err(Clone::clone)
}
pub(super) fn signed_index() -> Result<Option<&'static [u8]>, String> {
    if option_env!("ACHBIT_PREINSTALL_SHA256").is_none() {
        return Ok(None);
    }
    Ok(Some(&baseline()?.index))
}
pub(super) fn release(plugin: NativePlugin) -> Result<Option<&'static Release>, String> {
    if !plugin.bundled() {
        return Ok(None);
    }
    Ok(Some(
        baseline()?
            .inventory
            .plugins
            .get(plugin.slug())
            .ok_or("Missing preinstalled release")?,
    ))
}
pub(super) fn path(plugin: NativePlugin) -> Result<PathBuf, String> {
    Ok(baseline()?.root.join(plugin.slug()).join(format!(
        "{}{}",
        plugin.entry(),
        std::env::consts::EXE_SUFFIX
    )))
}
pub(super) fn validate(plugin: NativePlugin, full: bool) -> Result<PathBuf, String> {
    let item = release(plugin)?.ok_or("No application copy available")?;
    let file = path(plugin)?;
    if file.parent().is_some_and(Path::is_symlink) {
        return Err("Expected preinstalled plugin directory".into());
    }
    catalog::check_installed(plugin, item)?;
    access::check_file(&file, item.executable_size)?;
    crate::local_agent_cli::NativeExecutable::check_runtime(plugin)?;
    if full {
        access::verify_digest(&file, &item.executable_sha256)?;
    }
    Ok(file)
}
pub(super) fn status(plugin: NativePlugin) -> Result<(), String> {
    let path = validate(plugin, false)?;
    let release = release(plugin)?.ok_or("No application copy available")?;
    status_projection::digest(plugin, &path, &release.executable_sha256, true)
}

fn guide_available() -> Result<(), String> {
    let plugin = NativePlugin::Documents;
    let reg = store::registry(&store::root(plugin)?)?;
    if reg.removed || reg.current.is_some() || !plugin.bundled() {
        return Err("Application document guide not selected".into());
    }
    #[cfg(test)]
    if option_env!("ACHBIT_PREINSTALL_SHA256").is_none() {
        return Ok(());
    }
    validate(plugin, false).map(|_| ())
}
pub(crate) fn has_bundled_guide() -> bool {
    guide_available().is_ok()
}
pub(crate) fn bundled_guide(path: &str) -> Result<String, String> {
    guide_available()?;
    #[cfg(test)]
    if option_env!("ACHBIT_PREINSTALL_SHA256").is_none() {
        return baseline_guide(path);
    }
    status(NativePlugin::Documents)?;
    let content = baseline_guide(path)?;
    guide_available()?;
    Ok(content)
}
pub(super) fn baseline_guide(path: &str) -> Result<String, String> {
    #[cfg(test)]
    if option_env!("ACHBIT_PREINSTALL_SHA256").is_none() {
        let base = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../skills/achbit-documents");
        if Path::new(path)
            .components()
            .any(|c| !matches!(c, std::path::Component::Normal(_)))
        {
            return Err("Invalid guide entry".into());
        }
        return fs::read_to_string(base.join(path)).map_err(|e| e.to_string());
    }
    let base = baseline()?;
    let hash = base
        .inventory
        .guide
        .get(path)
        .ok_or("Unknown document guide entry")?;
    let bytes = read(&base.root.join("documents/guide").join(path), hash)?;
    String::from_utf8(bytes).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_the_exact_pinned_bytes_may_be_used_offline() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("proof");
        let hash = format!("{:x}", Sha256::digest(b"abc"));
        assert!(read(&file, &hash).is_err());
        fs::write(&file, b"abc").unwrap();
        assert_eq!(read(&file, &hash).unwrap(), b"abc");
        fs::write(&file, b"abd").unwrap();
        assert!(read(&file, &hash).is_err());
        assert!(read(dir.path(), &hash).is_err());
    }
}
