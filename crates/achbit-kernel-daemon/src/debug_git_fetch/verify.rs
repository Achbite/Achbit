//! Native Git parses the downloaded object graph only in an empty, offline quarantine.
//! No haves or local alternates: the verified pack is self-contained even for a fast-forward.
use super::*;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
const BAD: &str = "git_fetch_verify_failed";
impl Runner<'_> {
    pub(super) fn verify(&self) -> Res<Verified> {
        let mut wire = File::open(self.stage.join("wire")).map_err(|_| BAD)?;
        let wire_len = wire.metadata().map_err(|_| BAD)?.len();
        if !(72..=(MAX_PACK + 40) as u64).contains(&wire_len) {
            return Err(BAD);
        }
        let mut prefix = [0; 52];
        wire.read_exact(&mut prefix).map_err(|_| BAD)?;
        let tip = std::str::from_utf8(&prefix[..40]).map_err(|_| BAD)?;
        if !oid(tip) || &prefix[40..44] != b"PACK" || &prefix[44..48] != b"\0\0\0\x02" {
            return Err(BAD);
        }
        let count = u32::from_be_bytes(prefix[48..52].try_into().unwrap()) as usize;
        if !(1..=8192).contains(&count) {
            return Err("git_fetch_object_limit");
        }
        wire.seek(SeekFrom::Start(40)).map_err(|_| BAD)?;
        self.git(
            &[
                "init",
                "-q",
                "--template=",
                "--bare",
                "--initial-branch=main",
                ".",
            ],
            None,
        )?;
        self.git(
            &[
                "index-pack",
                "--stdin",
                "--no-rev-index",
                "--strict",
                "--threads=1",
                "--max-input-size=8388608",
            ],
            Some(wire),
        )?;
        let indexed = self.text("git-out", 100)?;
        let pack = indexed
            .trim_end()
            .strip_prefix("pack\t")
            .filter(|s| oid(s))
            .ok_or(BAD)?
            .to_string();
        self.git(&["cat-file", "-t", tip], None)?;
        if self.text("git-out", 32)? != "commit\n" {
            return Err(BAD);
        }
        self.git(
            &[
                "-c",
                "core.commitGraph=false",
                "-c",
                "core.multiPackIndex=false",
                "fsck",
                "--strict",
                // Quarantine has no refs by design. Check the explicit tip and its full
                // object graph; do not spawn a second Git to examine an empty ref backend.
                "--no-references",
                "--no-reflogs",
                "--no-dangling",
                tip,
            ],
            None,
        )?;
        self.git(&["rev-list", "--objects", "--no-object-names", tip], None)?;
        let reachable = self.text("git-out", 8192 * 41)?;
        let objects: std::collections::BTreeSet<_> = reachable.lines().collect();
        if objects.len() != count || objects.iter().any(|s| !oid(s)) {
            return Err("git_fetch_pack_not_exact");
        }
        let list = File::open(self.stage.join("git-out")).map_err(|_| BAD)?;
        // Different output inode: batch input must not be truncated by the runner.
        self.run(
            Role::Verify,
            Path::new(process::GIT),
            &["cat-file", "--batch-check=%(objectsize)"],
            Some(list),
            "sizes",
        )?;
        let sizes = self.text("sizes", 8192 * 22)?;
        let mut total = 0u64;
        for size in sizes.lines() {
            total = total
                .checked_add(size.parse().map_err(|_| BAD)?)
                .ok_or(BAD)?;
        }
        if sizes.lines().count() != count || total > 64 * 1024 * 1024 {
            return Err("git_fetch_object_limit");
        }
        let pack_dir = repository::staged_pack_dir(self.quarantine).map_err(|_| BAD)?;
        let pack_digest =
            repository::pack_digest(&pack_dir, &format!("pack-{pack}.pack")).map_err(|_| BAD)?;
        let idx_digest =
            repository::pack_digest(&pack_dir, &format!("pack-{pack}.idx")).map_err(|_| BAD)?;
        Ok(Verified {
            tip: tip.to_string(),
            pack,
            pack_digest,
            idx_digest,
        })
    }
    pub(super) fn ancestry(&self, old: &str, new: &str) -> Res<()> {
        // An absent old commit is not evidence of fast-forward. Both OIDs are
        // validated, and Git is not pointed at any local repository objects.
        self.git(&["rev-list", "--max-count=8193", new], None)?;
        if !self.text("git-out", 8193 * 41)?.lines().any(|s| s == old) {
            return Err("git_fetch_non_fast_forward");
        }
        self.git(&["merge-base", "--is-ancestor", old, new], None)
    }
}
