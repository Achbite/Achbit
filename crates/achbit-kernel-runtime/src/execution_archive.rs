//! Transport evidence retained with a Session's outputs. This is not a semantic
//! journal: Session remains the sole owner of conversation state and replay.
use base64::Engine;
use flate2::{read::MultiGzDecoder, write::GzEncoder, Compression};
use serde_json::{json, Value};
use std::fs::{File, OpenOptions};
use std::io::{self, Read, Seek, Write};
use std::path::{Path, PathBuf};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

pub mod history;

const TIMELINE: &str = "timeline.jsonl";
const COMPRESSED: &str = "timeline.jsonl.gz";

pub fn is_timeline(filename: &str) -> bool {
    matches!(filename, TIMELINE | COMPRESSED)
}

/// A crash can leave both files. Prefer the plain timeline unless it is
/// the empty claim of a second writer interrupted after exclusive creation.
pub fn timeline_reader(directory: &Path) -> io::Result<Box<dyn Read>> {
    let compressed = directory.join(COMPRESSED);
    match File::open(directory.join(TIMELINE)) {
        Ok(raw) if raw.metadata()?.len() > 0 || !compressed.try_exists()? => {
            return Ok(Box::new(raw));
        }
        Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
        _ => {}
    }
    Ok(Box::new(MultiGzDecoder::new(File::open(compressed)?)))
}

enum ArchiveState {
    Writing,
    Completed,
    Unsuccessful,
}

pub struct ExecutionArchive {
    file: Option<File>,
    path: Option<PathBuf>,
    started: Instant,
    sequence: u64,
    state: ArchiveState,
}

impl ExecutionArchive {
    /// The caller supplies the existing Session/attempt-owned output directory.
    /// None is used by callers that do not retain outputs (e.g. direct tool tests).
    pub fn open(directory: Option<&Path>, identity: Value) -> io::Result<Self> {
        let path = directory.map(|directory| directory.join(TIMELINE));
        let file = if let Some(path) = &path {
            std::fs::create_dir_all(path.parent().expect("archive parent"))?;
            let mut options = OpenOptions::new();
            options.read(true).write(true).create_new(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                options.mode(0o600);
            }
            let check_free = || {
                if path.with_file_name(COMPRESSED).try_exists()? {
                    Err(io::Error::new(
                        io::ErrorKind::AlreadyExists,
                        "timeline already compressed",
                    ))
                } else {
                    Ok(())
                }
            };
            check_free()?;
            let file = options.open(path)?;
            // Another writer may have published its gzip and released the
            // plain filename between the check and our exclusive create.
            if let Err(error) = check_free() {
                drop(file);
                std::fs::remove_file(path)?;
                return Err(error);
            }
            Some(file)
        } else {
            None
        };
        let mut archive = Self {
            file,
            path,
            started: Instant::now(),
            sequence: 0,
            state: ArchiveState::Writing,
        };
        archive.record("archive.opened", identity)?;
        Ok(archive)
    }

    pub fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }

    /// One write per event; no per-token fsync or cumulative transcript rewrite.
    pub fn record(&mut self, kind: &str, data: Value) -> io::Result<()> {
        let Some(file) = &mut self.file else {
            return Ok(());
        };
        let mut line = serde_json::to_vec(&json!({
            "sequence": self.sequence,
            "occurredAtMs": SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_millis(),
            "elapsedMicros": self.started.elapsed().as_micros(),
            "type": kind,
            "data": data,
        }))?;
        line.push(b'\n');
        file.write_all(&line)?;
        self.sequence += 1;
        Ok(())
    }

    /// Bytes are preserved across UTF-8 and SSE boundaries, including invalid
    /// payloads that cannot be represented by normalized Provider events.
    pub fn bytes(&mut self, kind: &str, bytes: &[u8]) -> io::Result<()> {
        self.record(
            kind,
            json!({
                "byteLength": bytes.len(),
                "base64": base64::engine::general_purpose::STANDARD.encode(bytes),
            }),
        )
    }

    pub fn finish(&mut self, outcome: &str, data: Value) -> io::Result<()> {
        self.record(
            "archive.closed",
            json!({ "outcome": outcome, "detail": data }),
        )?;
        self.state = if outcome == "completed" {
            ArchiveState::Completed
        } else {
            ArchiveState::Unsuccessful
        };
        Ok(())
    }

    /// The live writer opts in only after a successful Provider close. Keep the
    /// original until a verified, durable copy has been published alongside it.
    pub fn compress_completed(mut self) -> io::Result<()> {
        if !matches!(self.state, ArchiveState::Completed) {
            return Err(io::Error::other("timeline did not complete successfully"));
        }
        let (Some(source), Some(path)) = (self.file.take(), self.path.as_ref()) else {
            return Ok(());
        };
        publish(source, path, || Ok(()), false).map(|_| ())
    }
}

fn publish(
    mut source: File,
    path: &Path,
    check: impl Fn() -> io::Result<()>,
    require_savings: bool,
) -> io::Result<u64> {
    let directory = path.parent().expect("archive parent");
    let mut temp = tempfile::NamedTempFile::new_in(directory)?;
    let written = source.stream_position()?;
    source.rewind()?;
    let mut encoder = GzEncoder::new(&mut temp, Compression::fast());
    if io::copy(&mut source, &mut encoder)? != written {
        return Err(io::Error::other(
            "timeline length changed before compression",
        ));
    }
    encoder.finish()?;
    let compressed = temp.as_file().metadata()?.len();
    if require_savings && compressed >= written {
        return Ok(0);
    }
    temp.as_file().sync_all()?;
    temp.rewind()?;
    check()?;
    verify_compression(File::open(path)?, temp.as_file())?;
    check()?;
    temp.persist_noclobber(directory.join(COMPRESSED))?;
    #[cfg(unix)]
    File::open(directory)?.sync_all()?;
    check()?;
    drop(source);
    std::fs::remove_file(path)?;
    Ok(written.saturating_sub(compressed))
}

fn verify_compression(mut source: File, compressed: &File) -> io::Result<()> {
    let mut restored = MultiGzDecoder::new(compressed);
    let mut actual = [0; 16384];
    let mut expected = [0; 16384];
    loop {
        let size = restored.read(&mut actual)?;
        source.read_exact(&mut expected[..size])?;
        if actual[..size] != expected[..size] || size == 0 && source.read(&mut expected)? != 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "compressed timeline differs from original",
            ));
        }
        if size == 0 {
            return Ok(());
        }
    }
}

impl Drop for ExecutionArchive {
    fn drop(&mut self) {
        if matches!(self.state, ArchiveState::Writing) {
            // Includes a dropped HTTP response stream. A hard process crash is
            // instead identifiable by the absence of archive.closed.
            if let Err(error) = self.finish(
                "interrupted",
                json!({
                    "reason": "archive owner dropped before a terminal result"
                }),
            ) {
                eprintln!("execution archive close failed: {error}");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(directory: &Path) -> io::Result<Vec<u8>> {
        let mut bytes = Vec::new();
        timeline_reader(directory)?.read_to_end(&mut bytes)?;
        Ok(bytes)
    }

    #[test]
    fn gzip_preserves_the_entire_timeline_and_attempt_exclusivity() {
        let dir = tempfile::tempdir().unwrap();
        let directory = dir.path();
        let mut archive = ExecutionArchive::open(Some(directory), json!({"attempt":"1"})).unwrap();
        archive.bytes("request.body", &[0xfd; 100_000]).unwrap();
        archive.bytes("response.chunk", &[0, 0xee, 0xff]).unwrap();
        archive.finish("completed", json!({})).unwrap();
        let original = std::fs::read(directory.join(TIMELINE)).unwrap();
        assert_eq!(read(directory).unwrap(), original);
        std::thread::scope(|scope| {
            let seal = scope.spawn(move || archive.compress_completed());
            for _ in 0..8 {
                assert!(ExecutionArchive::open(Some(directory), json!({})).is_err());
                assert_eq!(read(directory).unwrap(), original);
            }
            seal.join().unwrap().unwrap();
        });
        let gzip = directory.join(COMPRESSED);
        assert!(gzip.metadata().unwrap().len() < original.len() as u64);
        assert_eq!(read(directory).unwrap(), original);
        assert!(ExecutionArchive::open(Some(directory), json!({})).is_err());
        assert!(!directory.join(TIMELINE).exists());
        File::options()
            .write(true)
            .open(gzip)
            .unwrap()
            .set_len(32)
            .unwrap();
        assert!(read(directory).is_err());
    }

    #[test]
    fn abandoned_empty_claim_does_not_shadow_a_published_timeline() {
        let dir = tempfile::tempdir().unwrap();
        let directory = dir.path();
        let mut archive = ExecutionArchive::open(Some(directory), json!({})).unwrap();
        archive.finish("completed", json!({})).unwrap();
        let original = read(directory).unwrap();
        archive.compress_completed().unwrap();
        File::create_new(directory.join(TIMELINE)).unwrap();
        assert_eq!(read(directory).unwrap(), original);
        std::fs::write(directory.join(COMPRESSED), b"invalid").unwrap();
        assert!(read(directory).is_err());
        std::fs::remove_file(directory.join(COMPRESSED)).unwrap();
        assert!(read(directory).unwrap().is_empty());
    }

    #[test]
    fn failed_publication_preserves_both_the_source_and_the_conflicting_path() {
        let dir = tempfile::tempdir().unwrap();
        let directory = dir.path();
        let mut archive = ExecutionArchive::open(Some(directory), json!({})).unwrap();
        archive.finish("completed", json!({})).unwrap();
        let original = read(directory).unwrap();
        let gzip = directory.join(COMPRESSED);
        std::fs::write(&gzip, b"other").unwrap();
        assert_eq!(
            archive.compress_completed().unwrap_err().kind(),
            io::ErrorKind::AlreadyExists
        );
        assert_eq!(read(directory).unwrap(), original);
        assert_eq!(std::fs::read(gzip).unwrap(), b"other");
        assert_eq!(directory.read_dir().unwrap().count(), 2);
    }

    #[test]
    fn failed_interrupted_and_truncated_timelines_stay_uncompressed() {
        for outcome in ["failed", "interrupted", "completed"] {
            let dir = tempfile::tempdir().unwrap();
            let directory = dir.path();
            let mut archive = ExecutionArchive::open(Some(directory), json!({})).unwrap();
            archive.finish(outcome, json!({})).unwrap();
            if outcome == "completed" {
                archive.file.as_mut().unwrap().set_len(12).unwrap();
            }
            let original = read(directory).unwrap();
            assert!(archive.compress_completed().is_err());
            assert_eq!(std::fs::read(directory.join(TIMELINE)).unwrap(), original);
            assert_eq!(directory.read_dir().unwrap().count(), 1);
        }
    }

    #[test]
    fn timeline_retains_bytes_order_identity_and_drop_without_overwriting() {
        let directory = std::env::temp_dir().join(format!(
            "achbit-archive-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        {
            let mut archive =
                ExecutionArchive::open(Some(&directory), json!({"requestId":"request:1"})).unwrap();
            archive.bytes("response.chunk", &[0xe4, 0xb8]).unwrap();
            archive.bytes("response.chunk", &[0xad, 0xff]).unwrap();
            assert!(ExecutionArchive::open(Some(&directory), json!({})).is_err());
        }
        let lines: Vec<Value> = std::fs::read_to_string(directory.join("timeline.jsonl"))
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        assert_eq!(lines[0]["data"]["requestId"], "request:1");
        let mut bytes = Vec::new();
        for line in &lines[1..3] {
            bytes.extend(
                base64::engine::general_purpose::STANDARD
                    .decode(line["data"]["base64"].as_str().unwrap())
                    .unwrap(),
            );
        }
        assert_eq!(bytes, [0xe4, 0xb8, 0xad, 0xff]);
        for (index, line) in lines.iter().enumerate() {
            assert_eq!(line["sequence"], index);
            if index > 0 {
                assert!(
                    line["elapsedMicros"].as_u64().unwrap()
                        >= lines[index - 1]["elapsedMicros"].as_u64().unwrap()
                );
            }
        }
        assert_eq!(lines.last().unwrap()["data"]["outcome"], "interrupted");
        std::fs::remove_dir_all(directory).unwrap();
    }
}
