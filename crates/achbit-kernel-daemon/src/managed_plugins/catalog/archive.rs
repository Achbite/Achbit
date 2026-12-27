//! Accept exactly one signed manifest and one executable. No path from a ZIP
//! ever determines an output directory, command line or permissions.
use super::{check_release, signed, Manifest, NativePlugin, Release, Trust, MAX_MANIFEST, MAX_ZIP};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
};
use zip::ZipArchive;

fn checked_file(path: &Path) -> Result<fs::File, String> {
    let meta = path.symlink_metadata().map_err(|e| e.to_string())?;
    if !meta.is_file() || meta.len() > MAX_ZIP {
        return Err("Expected a native plugin ZIP file no larger than 65 MiB".into());
    }
    fs::File::open(path).map_err(|e| e.to_string())
}

fn copy(
    mut input: impl Read,
    mut destination: impl Write,
    limit: u64,
) -> Result<(u64, String), String> {
    let mut size = 0;
    let mut hash = Sha256::new();
    let mut buffer = [0u8; 32 * 1024];
    loop {
        let n = input.read(&mut buffer).map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        size += n as u64;
        if size > limit {
            return Err("native plugin transfer exceeds allowed size".into());
        }
        destination
            .write_all(&buffer[..n])
            .map_err(|e| e.to_string())?;
        hash.update(&buffer[..n]);
    }
    Ok((size, format!("{:x}", hash.finalize())))
}

fn native_entry<'a>(
    archive: &'a mut ZipArchive<fs::File>,
    name: &str,
) -> Result<impl Read + 'a, String> {
    let entry = archive.by_name(name).map_err(|e| e.to_string())?;
    if !entry.is_file()
        || entry.is_symlink()
        || entry.encrypted()
        || entry
            .unix_mode()
            .is_some_and(|mode| !matches!(mode & 0o170000, 0 | 0o100000))
    {
        return Err("Expected a regular unencrypted file in native plugin package".into());
    }
    Ok(entry)
}

fn archive(
    source: impl Read,
    expected: Option<&Release>,
) -> Result<(u64, String, ZipArchive<fs::File>), String> {
    // Bound the snapshot and authenticate the same bytes we subsequently
    // unpack. This also handles an offline file changing during inspection.
    let mut snapshot = tempfile::tempfile().map_err(|e| e.to_string())?;
    let (size, sha256) = copy(source, &mut snapshot, expected.map_or(MAX_ZIP, |r| r.size))?;
    if expected.is_some_and(|r| r.size != size || r.sha256 != sha256) {
        return Err("native plugin ZIP size or SHA-256 mismatch".into());
    }
    // The release format uses a single-disk ZIP without ZIP64 or comments.
    // Some ZIP readers de-duplicate names in by_name, so check both counts.
    let mut footer = [0u8; 22];
    snapshot
        .seek(SeekFrom::End(-22))
        .and_then(|_| snapshot.read_exact(&mut footer))
        .map_err(|e| e.to_string())?;
    if &footer[..12] != b"PK\x05\x06\0\0\0\0\x02\0\x02\0" || footer[20..] != [0, 0] {
        return Err("native plugin must contain exactly two files".into());
    }
    let zip = ZipArchive::new(snapshot).map_err(|e| e.to_string())?;
    if zip.len() != 2 || zip.offset() != 0 {
        return Err("Invalid native plugin ZIP layout".into());
    }
    Ok((size, sha256, zip))
}

fn unpack(
    plugin: NativePlugin,
    source: impl Read,
    expected: Option<&Release>,
    staging: Option<&Path>,
) -> Result<(Release, Option<PathBuf>), String> {
    let trust = Trust::load()?;
    let (size, sha256, mut zip) = archive(source, expected)?;
    let mut manifest = String::new();
    native_entry(&mut zip, "achbit-native.json")?
        .take(MAX_MANIFEST + 1)
        .read_to_string(&mut manifest)
        .map_err(|e| e.to_string())?;
    if manifest.len() as u64 > MAX_MANIFEST {
        return Err("native plugin manifest too large".into());
    }
    let m: Manifest = signed(manifest.as_bytes(), &trust.publisher)?;
    let r = Release {
        sha256,
        size,
        manifest,
        target: m.target,
        version: m.version,
        executable_sha256: m.executable_sha256,
        executable_size: m.executable_size,
        download_url: expected.and_then(|r| r.download_url.clone()),
    };
    if expected.is_some_and(|selection| selection != &r) {
        return Err("native plugin release has changed. Review the installation again.".into());
    }
    check_release(plugin, &r)?;
    let entry = native_entry(&mut zip, &m.entry)?;
    let mut program = match staging {
        Some(dir) => tempfile::NamedTempFile::new_in(dir),
        None => tempfile::NamedTempFile::new(),
    }
    .map_err(|e| e.to_string())?;
    let (size, hash) = copy(entry, &mut program, r.executable_size)?;
    if size != r.executable_size || hash != r.executable_sha256 {
        return Err("native plugin executable size or SHA-256 mismatch".into());
    }
    let path = if let Some(staging) = staging {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            program
                .as_file()
                .set_permissions(fs::Permissions::from_mode(0o500))
                .map_err(|e| e.to_string())?;
        }
        program.as_file().sync_all().map_err(|e| e.to_string())?;
        let path = staging.join(m.entry);
        program
            .persist_noclobber(&path)
            .map_err(|e| e.to_string())?;
        Some(path)
    } else {
        None
    };
    Ok((r, path))
}

pub(crate) fn inspect_offline(plugin: NativePlugin, path: &Path) -> Result<Release, String> {
    unpack(plugin, checked_file(path)?, None, None).map(|(r, _)| r)
}

pub(crate) fn prepare_offline(
    plugin: NativePlugin,
    path: &Path,
    release: &Release,
    staging: &Path,
) -> Result<PathBuf, String> {
    let (_, path) = unpack(plugin, checked_file(path)?, Some(release), Some(staging))?;
    path.ok_or_else(|| "Missing prepared executable".into())
}

pub(crate) fn prepare(
    plugin: NativePlugin,
    selected: Option<&Release>,
    staging: &Path,
    cancelled: &mut tokio::sync::watch::Receiver<()>,
) -> Result<(Release, PathBuf), String> {
    // A stored management plan must match the fresh index byte for byte.
    // Only a one-shot, approved missing-plugin request can select latest.
    if let Some(pinned) = selected {
        check_release(plugin, pinned)?;
    }
    let catalog = super::fetch_for_operation(cancelled)?;
    let releases = catalog.releases(plugin);
    let release = match selected {
        Some(pinned) if releases.contains(pinned) => pinned,
        Some(_) => return Err("Selected native plugin is no longer offered".into()),
        None => releases
            .first()
            .ok_or_else(|| format!("No compatible {} release on this Host", plugin.name()))?,
    };
    let response = Trust::load()?.download(plugin, release, cancelled)?;
    let (_, path) = unpack(plugin, response, Some(release), Some(staging))?;
    Ok((release.clone(), path.ok_or("Missing prepared executable")?))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;
    use zip::{write::SimpleFileOptions, ZipWriter};

    fn sample(names: &[&str]) -> Vec<u8> {
        let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
        for name in names {
            zip.start_file(*name, SimpleFileOptions::default()).unwrap();
            zip.write_all(b"test").unwrap();
        }
        zip.finish().unwrap().into_inner()
    }

    #[test]
    fn only_bounded_regular_entries_at_the_known_root_are_readable() {
        let bytes = sample(&["achbit-native.json", "achbit-plugin-pdf"]);
        let (_, _, mut zip) = archive(bytes.as_slice(), None).unwrap();
        assert!(native_entry(&mut zip, "achbit-native.json").is_ok());
        let entry = native_entry(&mut zip, "achbit-plugin-pdf").unwrap();
        let mut output = Vec::new();
        assert!(copy(entry, &mut output, 3).is_err());
        assert!(output.is_empty());
        let extra = sample(&["achbit-native.json", "achbit-plugin-pdf", "SKILL.md"]);
        assert!(archive(extra.as_slice(), None).is_err());
        let escaped = sample(&["achbit-native.json", "../achbit-plugin-pdf"]);
        let (_, _, mut zip) = archive(escaped.as_slice(), None).unwrap();
        assert!(native_entry(&mut zip, "achbit-plugin-pdf").is_err());
        let mut links = ZipWriter::new(Cursor::new(Vec::new()));
        links
            .start_file("achbit-native.json", SimpleFileOptions::default())
            .unwrap();
        links
            .add_symlink(
                "achbit-plugin-pdf",
                "/tmp/untrusted",
                SimpleFileOptions::default(),
            )
            .unwrap();
        let data = links.finish().unwrap().into_inner();
        let (_, _, mut zip) = archive(data.as_slice(), None).unwrap();
        assert!(native_entry(&mut zip, "achbit-plugin-pdf").is_err());
    }
}
