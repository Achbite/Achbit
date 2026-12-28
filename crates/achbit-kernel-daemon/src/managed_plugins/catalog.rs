//! The v2 market signs a versioned index, while a separate publisher signs the
//! executable identity. A ZIP is an offline import of that same signed identity.
mod archive;
mod source;
use super::NativePlugin;

pub(crate) use archive::{inspect_offline, prepare, prepare_offline};
use base64::{engine::general_purpose::STANDARD, Engine};
use ring::signature::{UnparsedPublicKey, ED25519};
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use serde_json::{value::RawValue, Value};
use sha2::{Digest, Sha256};
use source::Trust;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::Write,
    path::{Path, PathBuf},
    sync::Mutex,
    time::{SystemTime, UNIX_EPOCH},
};

const MAX_INDEX: u64 = 2 * 1024 * 1024;
const MAX_MANIFEST: u64 = 16 * 1024;
const MAX_PROGRAM: u64 = 64 * 1024 * 1024;
const MAX_ZIP: u64 = 65 * 1024 * 1024;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Release {
    pub(crate) version: String,
    pub(crate) target: String,
    pub(crate) sha256: String,
    pub(crate) size: u64,
    pub(crate) executable_sha256: String,
    pub(crate) executable_size: u64,
    download_url: Option<String>,
    manifest: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Manifest {
    schema_version: u32,
    publisher_id: String,
    id: String,
    manifest_id: String,
    uri: String,
    effect: String,
    host_api: u32,
    runtime: String,
    entry: String,
    license: String,
    source_commit: String,
    target: String,
    version: String,
    min_glibc: Option<[u32; 2]>,
    executable_sha256: String,
    executable_size: u64,
    expires_at: u64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Envelope<'a> {
    #[serde(borrow)]
    payload: &'a RawValue,
    signature: String,
}

fn signed<T: DeserializeOwned>(bytes: &[u8], key: &[u8; 32]) -> Result<T, String> {
    let envelope: Envelope<'_> = serde_json::from_slice(bytes).map_err(|e| e.to_string())?;
    let signature = STANDARD
        .decode(&envelope.signature)
        .map_err(|e| e.to_string())?;
    // Authenticate the exact bytes, independent of JSON field ordering or escaping.
    let bytes = envelope.payload.get().as_bytes();
    UnparsedPublicKey::new(&ED25519, key)
        .verify(bytes, &signature)
        .map_err(|_| "Invalid signature on plugin metadata")?;
    serde_json::from_slice(bytes).map_err(|e| e.to_string())
}

pub(crate) fn target() -> String {
    let arch = match std::env::consts::ARCH {
        "x86_64" => "x64",
        "aarch64" => "arm64",
        other => other,
    };
    format!("{}-{arch}", std::env::consts::OS)
}

pub(crate) fn local_preinstall_only() -> bool {
    option_env!("ACHBIT_DEV_PREINSTALL") == Some("1")
}

pub(super) fn can_install_from_market() -> bool {
    // Local development signers only attest preinstalls. They cannot authorize a download.
    signed_source_requested() && Trust::load().is_ok_and(|trust| trust.publisher != trust.market)
}

// An invalid or incomplete signed source must fail closed, never silently
// switch directory or trust level after a failed lookup.
pub(super) fn signed_source_requested() -> bool {
    // Development keys authenticate only the local baseline.
    if local_preinstall_only() {
        return false;
    }
    option_env!("ACHBIT_MARKET_PUBLIC_KEY").is_some()
        || option_env!("ACHBIT_NATIVE_PUBLIC_KEY").is_some()
        || option_env!("ACHBIT_PDF_PUBLIC_KEY").is_some()
        || (cfg!(debug_assertions) && std::env::var_os("ACHBIT_PILOT_MARKET_URL").is_some())
}

pub(crate) fn configured() -> bool {
    !local_preinstall_only() && Trust::load().is_ok()
}

fn now() -> Result<u64, String> {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .map_err(|e| e.to_string())
}

fn version(value: &str) -> Result<[u32; 3], String> {
    let mut parts = value.split('.');
    let mut numbers = [0; 3];
    for n in &mut numbers {
        let part = parts.next().unwrap_or_default();
        if part.is_empty()
            || part.len() > 9
            || part.starts_with('0') && part.len() > 1
            || !part.bytes().all(|c| c.is_ascii_digit())
        {
            return Err("Invalid native plugin version".into());
        }
        *n = part.parse().map_err(|_| "Invalid native plugin version")?;
    }
    if parts.next().is_some() {
        return Err("Invalid native plugin version".into());
    }
    Ok(numbers)
}

fn hex(s: &str) -> bool {
    s.bytes()
        .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
}

#[cfg(all(target_os = "linux", target_env = "gnu"))]
fn glibc_compatible(minimum: Option<[u32; 2]>) -> bool {
    // glibc returns a process-lifetime, NUL-terminated version string.
    let raw = unsafe { std::ffi::CStr::from_ptr(libc::gnu_get_libc_version()) };
    let Ok(text) = raw.to_str() else {
        return false;
    };
    let Some((major, minor)) = text.split_once('.') else {
        return false;
    };
    let (Ok(major), Ok(minor)) = (major.parse::<u32>(), minor.parse::<u32>()) else {
        return false;
    };
    minimum.is_some_and(|floor| floor <= [major, minor])
}

#[cfg(not(all(target_os = "linux", target_env = "gnu")))]
fn glibc_compatible(minimum: Option<[u32; 2]>) -> bool {
    !cfg!(target_os = "linux") && minimum.is_none()
}

impl Release {
    fn verify(&self, plugin: NativePlugin, trust: &Trust) -> Result<Manifest, String> {
        if self.manifest.len() as u64 > MAX_MANIFEST {
            return Err("Oversized native plugin manifest".into());
        }
        let m: Manifest = signed(self.manifest.as_bytes(), &trust.publisher)?;
        version(&m.version)?;
        if m.schema_version != 1
            || m.id != plugin.id()
            || m.publisher_id != "achbite"
            || m.manifest_id != plugin.slug()
            || m.uri != plugin.uri()
            || m.host_api != 2
            || m.effect != plugin.descriptor().effect
            || m.runtime != plugin.descriptor().runtime
            || m.license != "MIT"
            || !matches!(m.source_commit.len(), 40 | 64)
            || !hex(&m.source_commit)
            || m.entry
                != format!(
                    "{}{}",
                    plugin.entry(),
                    if m.target.starts_with("windows-") {
                        ".exe"
                    } else {
                        ""
                    }
                )
            || m.target != self.target
            || m.version != self.version
            || m.executable_sha256 != self.executable_sha256
            || m.executable_size != self.executable_size
            || self.sha256.len() != 64
            || !hex(&self.sha256)
            || self.executable_sha256.len() != 64
            || !hex(&self.executable_sha256)
            || !(1..=MAX_PROGRAM).contains(&self.executable_size)
            || !(1..=MAX_ZIP).contains(&self.size)
        {
            return Err(
                "Invalid native plugin identity, effect, compatibility or artifact metadata".into(),
            );
        }
        Ok(m)
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Index {
    schema_version: u32,
    revision: u64,
    issued_at: u64,
    expires_at: u64,
    revoked: BTreeSet<String>,
    plugins: Vec<Value>,
}

#[derive(Debug)]
pub(crate) struct Catalog {
    pub(super) revision: u64,
    pub(super) rows: Vec<Value>,
    versions: BTreeMap<NativePlugin, Vec<Release>>,
}

impl Catalog {
    pub(crate) fn releases(&self, plugin: NativePlugin) -> &[Release] {
        self.versions
            .get(&plugin)
            .map(Vec::as_slice)
            .unwrap_or_default()
    }
}

struct Snapshot {
    issued_at: u64,
    expires_at: u64,
    // Last expiry among compatible, unrevoked releases on this Host.
    installable_until: BTreeMap<NativePlugin, u64>,
    revision: u64,
    digest: [u8; 32],
    revoked: BTreeSet<(NativePlugin, String)>,
    // Retain even revoked versions. Rewrapping their signed manifest in a new
    // ZIP must not let an offline import escape a known withdrawal.
    identities: BTreeMap<(NativePlugin, String, String), String>,
}

fn parse_index(
    bytes: &[u8],
    trust: &Trust,
    fresh_at: Option<u64>,
) -> Result<(Snapshot, Catalog), String> {
    let index: Index = signed(bytes, &trust.market)?;
    if index.schema_version != 2
        || index.revision == 0
        || index.expires_at <= index.issued_at
        || index.expires_at - index.issued_at > 31 * 86400
        || fresh_at
            .is_some_and(|at| index.issued_at > at.saturating_add(300) || index.expires_at <= at)
    {
        return Err("Unsupported, stale or not-yet-valid v2 marketplace index".into());
    }
    let mut ids = BTreeSet::new();
    let mut identities = BTreeMap::new();
    let mut versions = BTreeMap::new();
    let mut installable_until = BTreeMap::new();
    // The original v2 consumer only knows the PDF directory and rejects
    // unknown top-level hashes. Other publishers scope withdrawals to their entry.
    let mut revoked = index
        .revoked
        .into_iter()
        .map(|digest| (NativePlugin::Pdf, digest))
        .collect::<BTreeSet<_>>();
    for plugin in &index.plugins {
        let id = plugin["id"]
            .as_str()
            .filter(|id| !id.is_empty())
            .ok_or("Missing directory ID")?;
        if !ids.insert(id) {
            return Err("Duplicate directory ID".into());
        }
        let Some(kind) = NativePlugin::from_id(id) else {
            continue;
        };
        if let Some(values) = plugin.get("revoked") {
            if kind == NativePlugin::Pdf {
                return Err("PDF withdrawals belong in the legacy v2 field".into());
            }
            let digests: BTreeSet<String> =
                serde_json::from_value(values.clone()).map_err(|e| e.to_string())?;
            revoked.extend(digests.into_iter().map(|digest| (kind, digest)));
        }
        let mut selected = BTreeMap::new();
        if plugin["publisherId"] != "achbite" || plugin["kind"] != "cli" {
            return Err("Invalid native plugin publisher or kind".into());
        }
        let items = plugin["versions"]
            .as_array()
            .ok_or("Missing native plugin releases")?;
        for item in items {
            let r: Release = serde_json::from_value(item.clone()).map_err(|e| e.to_string())?;
            let manifest = r.verify(kind, trust)?;
            trust.download_url(kind, &r)?;
            let key = (kind, r.target.clone(), r.version.clone());
            if identities.insert(key, r.sha256.clone()).is_some() {
                return Err("Duplicate native plugin version for target".into());
            }
            if r.target == target()
                && glibc_compatible(manifest.min_glibc)
                && !fresh_at.is_some_and(|at| manifest.expires_at <= at)
                && !revoked.contains(&(kind, r.sha256.clone()))
            {
                let until = installable_until.entry(kind).or_insert(0);
                *until = (*until).max(manifest.expires_at);
                selected.insert(version(&r.version)?, r);
            }
        }
        versions.insert(kind, selected.into_values().rev().collect());
    }
    if revoked.iter().any(|(kind, hash)| {
        !identities
            .iter()
            .any(|((registered, _, _), known)| registered == kind && known == hash)
    }) {
        return Err("Unknown native plugin revocation".into());
    }
    Ok((
        Snapshot {
            issued_at: index.issued_at,
            expires_at: index.expires_at,
            installable_until,
            revision: index.revision,
            digest: Sha256::digest(bytes).into(),
            revoked,
            identities,
        },
        Catalog {
            revision: index.revision,
            rows: index.plugins,
            versions,
        },
    ))
}

// Expiry governs acquisition, not reopening an installed application offline.
pub(super) fn verify_baseline(
    bytes: &[u8],
    revision: u64,
    plugins: &BTreeMap<String, Release>,
) -> Result<(), String> {
    let (snapshot, catalog) = parse_index(bytes, &Trust::load()?, None)?;
    if catalog.revision != revision {
        return Err("Preinstalled catalog revision mismatch".into());
    }
    for plugin in NativePlugin::ALL {
        let release = plugins.get(plugin.slug());
        if release.is_some() != plugin.bundled() {
            return Err("Preinstalled set differs from this Host".into());
        }
        if let Some(release) = release {
            verify_identity(plugin, release, &snapshot, &catalog)?;
        }
    }
    Ok(())
}

// Compare signed descriptors before filtering by this machine's ABI.
// check_installed applies the ABI requirement only to the affected plugin.
fn verify_identity(
    plugin: NativePlugin,
    release: &Release,
    snapshot: &Snapshot,
    catalog: &Catalog,
) -> Result<(), String> {
    snapshot.check(plugin, release)?;
    let published = catalog
        .rows
        .iter()
        .find(|row| row["id"] == plugin.id())
        .and_then(|row| row["versions"].as_array());
    let expected = serde_json::to_value(release).map_err(|e| e.to_string())?;
    if release.target != target() || published.is_none_or(|items| !items.contains(&expected)) {
        return Err("Preinstalled release differs from its signed marketplace identity".into());
    }
    Ok(())
}

// No queries or network requests during discovery. A fresh verified snapshot
// can rule out an impossible offer. On a cold/expired cache the existing
// approval must still precede downloading the current index.
pub(super) fn installation_possible(plugin: NativePlugin) -> Result<bool, String> {
    let trust = Trust::load()?;
    let at = now()?;
    with_snapshot(&trust, |_, cache| {
        Ok(cache
            .as_ref()
            .and_then(|(_, snapshot)| snapshot.availability(plugin, at))
            != Some(false))
    })
}

impl Snapshot {
    fn availability(&self, plugin: NativePlugin, at: u64) -> Option<bool> {
        if self.issued_at > at.saturating_add(300) || self.expires_at <= at {
            return None;
        }
        Some(
            self.installable_until
                .get(&plugin)
                .is_some_and(|until| *until > at),
        )
    }

    fn supersedes(&self, previous: &Self) -> Result<(), String> {
        if self.revision < previous.revision
            || self.revision == previous.revision && self.digest != previous.digest
            || !self.revoked.is_superset(&previous.revoked)
        {
            return Err("Marketplace revision or revocation rollback refused".into());
        }
        // The latest signed snapshot is the only history retained on disk.
        // A withdrawal keeps its descriptor so a later index cannot reuse it.
        for (key, digest) in &previous.identities {
            let Some(current) = self.identities.get(key) else {
                return Err("Marketplace omitted a published native plugin version".into());
            };
            if current != digest {
                return Err("Published native plugin version changed its digest".into());
            }
        }
        Ok(())
    }

    fn check(&self, kind: NativePlugin, r: &Release) -> Result<(), String> {
        let digest = &r.sha256;
        if self.revoked.contains(&(kind, digest.clone())) {
            return Err("This native plugin version has been revoked".into());
        }
        let key = (kind, r.target.clone(), r.version.clone());
        if self
            .identities
            .get(&key)
            .is_some_and(|known| known != digest)
        {
            return Err("native plugin package differs from its published release".into());
        }
        Ok(())
    }
}

// The daemon already has exclusive ownership of its user data root. Serialize
// concurrent refreshes after all network I/O and projection work has finished.
static LAST_INDEX: Mutex<Option<(PathBuf, Snapshot)>> = Mutex::new(None);

fn with_snapshot<T>(
    trust: &Trust,
    f: impl FnOnce(&Path, &mut Option<(PathBuf, Snapshot)>) -> Result<T, String>,
) -> Result<T, String> {
    // Local builds use ephemeral signers. Never publish their index into a user's
    // signed release history or reuse the previous development key.
    if local_preinstall_only() {
        let (snapshot, _) = parse_index(
            super::preinstall::signed_index()?.ok_or("Missing local index")?,
            trust,
            None,
        )?;
        return f(Path::new(""), &mut Some((PathBuf::new(), snapshot)));
    }
    let path = achbit_host_connection::UserDirectories::resolve()
        .map_err(|e| e.to_string())?
        .data_dir
        .join("plugins/managed/marketplace-v2.json");
    let mut cache = LAST_INDEX
        .lock()
        .map_err(|_| "Marketplace cache unavailable")?;
    if cache.as_ref().is_none_or(|(cached, _)| cached != &path) {
        *cache = None;
        if let Some(file) = open_snapshot(&path)? {
            use std::io::Read;
            let mut bytes = Vec::new();
            file.take(MAX_INDEX + 1)
                .read_to_end(&mut bytes)
                .map_err(|e| e.to_string())?;
            if bytes.len() as u64 > MAX_INDEX {
                return Err("Oversized marketplace snapshot".into());
            }
            // Expiry prevents new online installs. A previously accepted
            // revocation continues to apply while offline.
            *cache = Some((path.clone(), parse_index(&bytes, trust, None)?.0));
        }
        // Preserve newer withdrawals from either app updates or online refreshes.
        let merge = (|| -> Result<(), String> {
            let Some(bytes) = super::preinstall::signed_index()? else {
                return Ok(());
            };
            let (next, _) = parse_index(bytes, trust, None)?;
            if let Some((_, previous)) = cache.as_ref() {
                if previous.revision >= next.revision {
                    return previous.supersedes(&next);
                }
                next.supersedes(previous)?;
            }
            persist(&path, bytes)?;
            *cache = Some((path.clone(), next));
            Ok(())
        })();
        if let Err(error) = merge {
            *cache = None;
            return Err(error);
        }
    }
    f(&path, &mut cache)
}

fn open_snapshot(path: &Path) -> Result<Option<fs::File>, String> {
    let parent = path.parent().ok_or("Missing plugin data root")?;
    super::store::check_storage(parent.parent().ok_or("Missing plugins root")?, parent)?;
    let mut opts = fs::File::options();
    opts.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    match opts.open(path) {
        Ok(file) if file.metadata().map_err(|e| e.to_string())?.is_file() => Ok(Some(file)),
        Ok(_) => Err("Expected regular marketplace snapshot".into()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.to_string()),
    }
}

fn persist(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let parent = path.parent().ok_or("Missing plugin data root")?;
    fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    let mut temp = tempfile::NamedTempFile::new_in(parent).map_err(|e| e.to_string())?;
    temp.write_all(bytes)
        .and_then(|_| temp.as_file().sync_all())
        .map_err(|e| e.to_string())?;
    temp.persist(path).map_err(|e| e.to_string())?;
    Ok(())
}
static PUBLICATION: Mutex<()> = Mutex::new(());
static CHANGES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

pub(super) fn publication_guard() -> Result<std::sync::MutexGuard<'static, ()>, String> {
    PUBLICATION.lock().map_err(|e| e.to_string())
}

pub(super) fn changes() -> u64 {
    CHANGES.load(std::sync::atomic::Ordering::Acquire)
}

pub(crate) fn fetch() -> Result<Catalog, String> {
    let (_sender, mut receiver) = tokio::sync::watch::channel(());
    fetch_for_operation(&mut receiver)
}

fn fetch_for_operation(
    cancelled: &mut tokio::sync::watch::Receiver<()>,
) -> Result<Catalog, String> {
    let trust = Trust::load()?;
    if local_preinstall_only() {
        return Err("Local builds cannot fetch signed production updates".into());
    }
    let bytes = trust.index(cancelled)?;
    let (next, catalog) = parse_index(&bytes, &trust, Some(now()?))?;
    let _publish = publication_guard()?;
    with_snapshot(&trust, |path, cache| {
        if let Some((_, previous)) = cache {
            next.supersedes(previous)?;
            if next.digest == previous.digest {
                return Ok(());
            }
        }
        persist(path, &bytes)?;
        *cache = Some((path.to_owned(), next));
        CHANGES.fetch_add(1, std::sync::atomic::Ordering::Release);
        Ok(())
    })?;
    Ok(catalog)
}

fn check(plugin: NativePlugin, r: &Release, installing: bool) -> Result<(), String> {
    let trust = Trust::load()?;
    let manifest = r.verify(plugin, &trust)?;
    if r.target != target() || !glibc_compatible(manifest.min_glibc) {
        return Err("native plugin platform or ABI does not match this Host".into());
    }
    if installing && manifest.expires_at <= now()? {
        return Err("native plugin installation metadata has expired".into());
    }
    with_snapshot(&trust, |_, cache| {
        if let Some((_, s)) = cache {
            s.check(plugin, r)?;
        }
        Ok(())
    })
}

pub(crate) fn check_installed(plugin: NativePlugin, release: &Release) -> Result<(), String> {
    check(plugin, release, false)
}

pub(crate) fn check_release(plugin: NativePlugin, release: &Release) -> Result<(), String> {
    check(plugin, release, true)
}

#[cfg(test)]
mod tests;
