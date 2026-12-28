//! Preserve read-only desktop references when Documents is disabled. Only
//! inspect a selected, verified image. Never execute it to discover resources.
use super::{access, preinstall, NativePlugin, Selection};
use sha2::{Digest, Sha256};
use std::{fs::File, io::Read, path::Path};

const DOCUMENTS: NativePlugin = NativePlugin::Documents;
const PREFIX: &str = "\0Achbit.Documents.v1/";
const MAX_GUIDE: usize = 512 * 1024;

pub(crate) fn has_bundled_guide() -> bool {
    DOCUMENTS.bundled()
        && matches!(
            access::selection(DOCUMENTS),
            Ok(Selection::Installed { .. })
        )
}

pub(crate) fn bundled_guide(path: &str) -> Result<String, String> {
    if !DOCUMENTS.bundled() || !crate::local_agent_cli::guide_path(path) {
        return Err("Unknown Documents guide path".into());
    }
    if preinstall::has_bundled_guide() {
        return preinstall::bundled_guide(path);
    }
    // A user update can replace an application version. Its guide may differ.
    let Selection::Installed {
        executable,
        sha256,
        lease: _lease,
        generation,
    } = access::selection(DOCUMENTS)?
    else {
        return Err("Documents was removed".into());
    };
    let content = extract(&verified_image(&executable, &sha256)?, path, || {
        preinstall::baseline_guide(path)
    })?;
    // Do not hold the publication lock while reading a potentially large file.
    match access::selection(DOCUMENTS)? {
        Selection::Installed {
            executable: current,
            sha256: digest,
            generation: revision,
            ..
        } if current == executable && digest == sha256 && revision == generation => Ok(content),
        _ => Err("The selected Documents release changed during the read".into()),
    }
}

fn verified_image(path: &Path, expected: &str) -> Result<Vec<u8>, String> {
    let mut opts = File::options();
    opts.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let source = opts.open(path).map_err(|e| e.to_string())?;
    let meta = source.metadata().map_err(|e| e.to_string())?;
    const LIMIT: u64 = 64 * 1024 * 1024;
    if !meta.is_file() || meta.len() > LIMIT {
        return Err("Invalid Documents executable".into());
    }
    let mut bytes = Vec::with_capacity(meta.len() as usize + 1);
    source
        .take(LIMIT + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    if bytes.len() as u64 != meta.len() || format!("{:x}", Sha256::digest(&bytes)) != expected {
        return Err("Documents executable digest mismatch".into());
    }
    Ok(bytes)
}

fn extract(
    image: &[u8],
    path: &str,
    legacy: impl FnOnce() -> Result<String, String>,
) -> Result<String, String> {
    let missing = "No verified static Documents guide for this release";
    let key = format!("{PREFIX}{path}\0");
    let Some(start) = image.windows(key.len()).position(|w| w == key.as_bytes()) else {
        // The first pilot embedded the same bytes without path framing.
        // Never substitute a resource that changed in the selected version.
        let text = legacy()?;
        if !text.is_empty()
            && text.len() <= MAX_GUIDE
            && image.windows(text.len()).any(|w| w == text.as_bytes())
        {
            return Ok(text);
        }
        return Err(missing.into());
    };
    let body = &image[start + key.len()..];
    let end = body
        .iter()
        .take(MAX_GUIDE + 1)
        .position(|&b| b == 0)
        .filter(|&n| n > 0)
        .ok_or(missing)?;
    std::str::from_utf8(&body[..end])
        .map(str::to_owned)
        .map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn static_read_requires_matching_bytes_without_running_the_program() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("not-runnable");
        let bytes = b"\0Achbit.Documents.v1/SKILL.md\0Updated guide\0ignored";
        std::fs::write(&path, bytes).unwrap();
        let expected = format!("{:x}", Sha256::digest(bytes));
        let image = verified_image(&path, &expected).unwrap();
        assert_eq!(
            extract(&image, "SKILL.md", || panic!("read wrong version")).unwrap(),
            "Updated guide"
        );
        std::fs::write(&path, b"changed").unwrap();
        assert!(verified_image(&path, &expected).is_err());
        for invalid in ["../SKILL.md", "unknown", "/etc/hosts", "assets/../SKILL.md"] {
            assert!(bundled_guide(invalid).is_err());
        }
    }

    #[test]
    fn legacy_content_must_match_and_invalid_frames_fail_closed() {
        let old = || Ok("original".to_owned());
        assert_eq!(
            extract(b"prefix original suffix", "SKILL.md", old).unwrap(),
            "original"
        );
        assert!(extract(b"different text", "SKILL.md", old).is_err());
        for bytes in [
            b"\0Achbit.Documents.v1/SKILL.md\0no terminator".as_slice(),
            b"\0Achbit.Documents.v1/SKILL.md\0\xff\0",
            b"\0Achbit.Documents.v1/SKILL.md\0\0",
        ] {
            assert!(extract(bytes, "SKILL.md", old).is_err());
        }
    }
}
