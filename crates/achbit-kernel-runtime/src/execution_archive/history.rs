//! Explicit maintenance of previously closed Provider archives. A scan reads
//! just the two boundary records. Revalidate the stream before publication.
use super::*;
use std::io::{BufRead, BufReader, SeekFrom};

#[derive(Debug, PartialEq, Eq)]
pub struct HistoricalTimeline {
    pub bytes: u64,
    pub identity: Value,
    pub modified: SystemTime,
    pub file_id: (u64, u64),
}

fn changed() -> io::Error {
    io::Error::other("archive source changed")
}

fn open(path: &Path) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.custom_flags(windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT);
    }
    let file = options.open(path)?;
    if !file.metadata()?.is_file() {
        return Err(changed());
    }
    Ok(file)
}

#[cfg(unix)]
fn file_id(file: &File) -> io::Result<(u64, u64)> {
    use std::os::unix::fs::MetadataExt;
    let meta = file.metadata()?;
    if meta.nlink() != 1 {
        return Err(changed());
    }
    Ok((meta.dev(), meta.ino()))
}
#[cfg(windows)]
fn file_id(file: &File) -> io::Result<(u64, u64)> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{
        GetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION, FILE_ATTRIBUTE_REPARSE_POINT,
    };
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: file owns the live handle and info is writable for this call.
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0 {
        return Err(io::Error::last_os_error());
    }
    if info.nNumberOfLinks != 1 || info.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Err(changed());
    }
    Ok((
        u64::from(info.dwVolumeSerialNumber),
        u64::from(info.nFileIndexHigh) << 32 | u64::from(info.nFileIndexLow),
    ))
}

impl HistoricalTimeline {
    pub fn inspect(directory: &Path) -> io::Result<Option<Self>> {
        let path = directory.join(TIMELINE);
        if directory.join(COMPRESSED).try_exists()? || !path.try_exists()? {
            return Ok(None);
        }
        let mut file = open(&path)?;
        let meta = file.metadata()?;
        let Ok(file_id) = file_id(&file) else {
            return Ok(None);
        };
        let mut header = Vec::new();
        BufReader::new((&mut file).take(16384)).read_until(b'\n', &mut header)?;
        let Ok(mut first) = serde_json::from_slice::<Value>(&header) else {
            return Ok(None);
        };
        if first["type"] != "archive.opened" || first["sequence"] != 0 || !first["data"].is_object()
        {
            return Ok(None);
        }
        file.seek(SeekFrom::Start(meta.len().saturating_sub(16384)))?;
        let mut tail = Vec::new();
        (&mut file).take(16385).read_to_end(&mut tail)?;
        let Some(line) = tail
            .strip_suffix(b"\n")
            .and_then(|s| s.rsplit(|c| *c == b'\n').next())
        else {
            return Ok(None);
        };
        let Ok(last) = serde_json::from_slice::<Value>(line) else {
            return Ok(None);
        };
        if last["type"] != "archive.closed" || last["data"]["outcome"] != "completed" {
            return Ok(None);
        }
        Ok(Some(Self {
            bytes: meta.len(),
            identity: first["data"].take(),
            modified: meta.modified()?,
            file_id,
        }))
    }

    fn verify(&self, file: &File) -> io::Result<()> {
        let meta = file.metadata()?;
        if file_id(file)? != self.file_id
            || meta.len() != self.bytes
            || meta.modified()? != self.modified
        {
            return Err(changed());
        }
        Ok(())
    }

    pub fn compress(
        &self,
        directory: &Path,
        verify_directory: impl Fn() -> io::Result<()>,
    ) -> io::Result<u64> {
        verify_directory()?;
        let path = directory.join(TIMELINE);
        let mut file = open(&path)?;
        self.verify(&file)?;
        if Self::inspect(directory)?.as_ref() != Some(self) {
            return Err(changed());
        }
        let mut reader = BufReader::new(&mut file);
        let mut line = Vec::new();
        let mut next = 0;
        let mut closed = false;
        #[derive(serde::Deserialize)]
        struct Entry<'a> {
            sequence: u64,
            #[serde(rename = "type")]
            kind: &'a str,
            data: serde::de::IgnoredAny,
        }
        loop {
            line.clear();
            if (&mut reader)
                .take(64 * 1024 * 1024)
                .read_until(b'\n', &mut line)?
                == 0
            {
                break;
            }
            if closed || !line.ends_with(b"\n") {
                return Err(changed());
            }
            let entry: Entry = serde_json::from_slice(&line)?;
            let _ = entry.data;
            if entry.sequence != next || (next == 0) != (entry.kind == "archive.opened") {
                return Err(changed());
            }
            next += 1;
            closed = entry.kind == "archive.closed";
        }
        if !closed || file.stream_position()? != self.bytes {
            return Err(changed());
        }
        publish(
            file,
            &path,
            || {
                verify_directory()?;
                self.verify(&open(&path)?)
            },
            true,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn historical_archive_revalidates_and_round_trips() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path();
        let mut a = ExecutionArchive::open(Some(path), json!({"requestId":"req:1"})).unwrap();
        a.record("session.event", json!({"text":"你好".repeat(8192)}))
            .unwrap();
        assert!(HistoricalTimeline::inspect(path).unwrap().is_none());
        a.finish("completed", json!({})).unwrap();
        drop(a);
        let raw = path.join(TIMELINE);
        let original = std::fs::read(&raw).unwrap();
        let preview = HistoricalTimeline::inspect(path).unwrap().unwrap();
        assert!(preview.compress(path, || Err(changed())).is_err());
        std::fs::hard_link(&raw, path.join("extra")).unwrap();
        assert!(HistoricalTimeline::inspect(path).unwrap().is_none());
        std::fs::remove_file(path.join("extra")).unwrap();
        std::fs::write(path.join(COMPRESSED), b"other").unwrap();
        assert!(preview.compress(path, || Ok(())).is_err());
        std::fs::remove_file(path.join(COMPRESSED)).unwrap();
        assert_eq!(std::fs::read(&raw).unwrap(), original);
        assert!(preview.compress(path, || Ok(())).unwrap() > 0);
        let mut restored = Vec::new();
        timeline_reader(path)
            .unwrap()
            .read_to_end(&mut restored)
            .unwrap();
        assert_eq!(original, restored);
        assert!(!raw.exists());
        assert!(HistoricalTimeline::inspect(path).unwrap().is_none());
    }
    #[test]
    fn historical_archive_preserves_failed_damaged_and_replaced_sources() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path();
        let raw = path.join(TIMELINE);
        let mut a = ExecutionArchive::open(Some(path), json!({})).unwrap();
        a.finish("failed", json!({})).unwrap();
        drop(a);
        assert!(HistoricalTimeline::inspect(path).unwrap().is_none());
        let text = std::fs::read_to_string(&raw)
            .unwrap()
            .replace("failed", "completed");
        std::fs::write(&raw, &text).unwrap();
        let preview = HistoricalTimeline::inspect(path).unwrap().unwrap();
        let bad = text.replacen('\n', "\n{bad}\n", 1);
        std::fs::write(&raw, &bad).unwrap();
        assert!(preview.compress(path, || Ok(())).is_err());
        assert!(HistoricalTimeline::inspect(path)
            .unwrap()
            .unwrap()
            .compress(path, || Ok(()))
            .is_err());
        assert_eq!(std::fs::read_to_string(&raw).unwrap(), bad);
    }
}
