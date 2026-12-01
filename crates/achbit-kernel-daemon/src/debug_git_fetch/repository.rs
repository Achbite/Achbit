//! The prototype supports only the loose files backend with reflogs explicitly off.
//! Keep directory and config handles alive across the decision. All project writes use
//! those directories and single validated basenames, never a caller-provided pathname.
use super::*;
use rustix::fs::{self as at, AtFlags, Dir, Mode, OFlags};
use rustix::io::Errno;
use std::fs::File;
use std::io::{Read, Write};
use std::os::unix::fs::MetadataExt;

const LAYOUT: &str = "git_fetch_layout_unsupported";
const CONFIG: &str = "git_fetch_config_unsupported";
const CHANGED: &str = "git_fetch_target_changed";
const REMOTE: &str = "git_fetch_remote_unsupported";
type Id = (u64, u64);
fn id(f: &File) -> Res<Id> {
    let m = f.metadata().map_err(|_| LAYOUT)?;
    Ok((m.dev(), m.ino()))
}
fn dir(fd: &File, name: &str) -> Res<File> {
    at::openat(
        fd,
        name,
        OFlags::RDONLY | OFlags::CLOEXEC | OFlags::DIRECTORY | OFlags::NOFOLLOW,
        Mode::empty(),
    )
    .map(File::from)
    .map_err(|_| LAYOUT)
}
fn file(fd: &File, name: &str) -> Res<Option<File>> {
    match at::openat(
        fd,
        name,
        OFlags::RDONLY | OFlags::CLOEXEC | OFlags::NOFOLLOW | OFlags::NONBLOCK,
        Mode::empty(),
    ) {
        Ok(fd) => {
            let f = File::from(fd);
            if !f.metadata().map_err(|_| LAYOUT)?.is_file() {
                return Err(LAYOUT);
            }
            Ok(Some(f))
        }
        Err(Errno::NOENT) => Ok(None),
        Err(_) => Err(LAYOUT),
    }
}
fn content(f: &File, limit: u64) -> Res<Vec<u8>> {
    let mut b = Vec::new();
    f.take(limit + 1).read_to_end(&mut b).map_err(|_| LAYOUT)?;
    if b.len() as u64 > limit {
        return Err(LAYOUT);
    }
    Ok(b)
}
pub(super) fn staged_pack_dir(quarantine: &Path) -> Res<File> {
    use std::os::unix::fs::OpenOptionsExt;
    let root = File::options()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
        .open(quarantine)
        .map_err(|_| LAYOUT)?;
    dir(&dir(&root, "objects")?, "pack")
}
pub(super) fn pack_digest(parent: &File, name: &str) -> Res<String> {
    let pack = file(parent, name)?.ok_or(LAYOUT)?;
    Ok(sha(&content(&pack, MAX_PACK as u64)?))
}
fn text(f: &File, limit: u64) -> Res<String> {
    String::from_utf8(content(f, limit)?).map_err(|_| LAYOUT)
}
fn entries(fd: &File) -> Res<Vec<String>> {
    let mut names = Vec::new();
    for entry in Dir::read_from(fd).map_err(|_| LAYOUT)? {
        let entry = entry.map_err(|_| LAYOUT)?;
        let name = entry.file_name().to_str().map_err(|_| LAYOUT)?;
        if !matches!(name, "." | "..") {
            names.push(name.to_string());
            if names.len() > 8192 {
                return Err(LAYOUT);
            }
        }
    }
    Ok(names)
}
fn absent(fd: &File, names: &[&str]) -> Res<()> {
    for n in names {
        if !matches!(
            at::statat(fd, *n, AtFlags::SYMLINK_NOFOLLOW),
            Err(Errno::NOENT)
        ) {
            return Err(LAYOUT);
        }
    }
    Ok(())
}
fn exact(fd: &File, name: &str, required: bool) -> Res<()> {
    let names = entries(fd)?;
    if names
        .iter()
        .any(|v| v != name && v.eq_ignore_ascii_case(name))
        || !names.iter().any(|v| v == name)
            && (required
                || !matches!(
                    at::statat(fd, name, AtFlags::SYMLINK_NOFOLLOW),
                    Err(Errno::NOENT)
                ))
    {
        return Err(LAYOUT);
    }
    Ok(())
}
fn oid_file(f: &File) -> Res<String> {
    let s = text(f, 41)?;
    let s = s.strip_suffix('\n').unwrap_or(&s);
    if !oid(s) {
        return Err(LAYOUT);
    }
    Ok(s.to_owned())
}

// Read a deliberately smaller language than Git config. Unknown syntax, sections,
// includes, overrides and duplicate keys are unsupported, not silently ignored.
fn check_config(raw: &str, url: &str) -> Res<()> {
    use std::collections::BTreeMap;
    let mut vals = BTreeMap::new();
    let mut section = "";
    for line in raw.lines().map(str::trim) {
        if line.is_empty() || line.starts_with('#') || line.starts_with(';') {
            continue;
        }
        if line.starts_with('[') {
            section = match line {
                "[core]" => "core",
                "[remote \"origin\"]" => "origin",
                x if x
                    .strip_prefix("[branch \"")
                    .and_then(|x| x.strip_suffix("\"]"))
                    .is_some_and(simple) =>
                {
                    x
                }
                _ => return Err(CONFIG),
            };
            continue;
        }
        let (key, value) = line.split_once('=').ok_or(CONFIG)?;
        let k = key.trim().to_ascii_lowercase();
        let v = value.trim();
        if vals.insert((section, k.clone()), v).is_some() {
            return Err(CONFIG);
        }
        let ok = match (section, k.as_str()) {
            ("core", "repositoryformatversion") => v == "0",
            ("core", "bare" | "logallrefupdates") => v == "false",
            ("core", "filemode" | "ignorecase" | "precomposeunicode") => {
                matches!(v, "true" | "false")
            }
            ("origin", "url") => {
                if v != url {
                    return Err(REMOTE);
                }
                true
            }
            ("origin", "fetch") => v == "+refs/heads/*:refs/remotes/origin/*",
            (b, "remote") if b.starts_with("[branch ") => v == "origin",
            (b, "merge") if b.starts_with("[branch ") => {
                v.strip_prefix("refs/heads/").is_some_and(simple)
            }
            _ => false,
        };
        if !ok {
            return Err(CONFIG);
        }
    }
    for (s, k) in [
        ("core", "bare"),
        ("core", "logallrefupdates"),
        ("core", "repositoryformatversion"),
        ("origin", "url"),
        ("origin", "fetch"),
    ] {
        if !vals.contains_key(&(s, k.into())) {
            return Err(CONFIG);
        }
    }
    Ok(())
}
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Snapshot {
    pub root: PathBuf,
    pub branch: String,
    pub url: String,
    pub target: String,
    pub old_oid: Option<String>,
    ids: Vec<Id>,
    config_digest: String,
    head: String,
}
pub(crate) struct Plan {
    pub(super) snapshot: Snapshot,
    // Pins prevent inode reuse. Reopen the chain on each side of the effect boundary as well.
    _pins: Vec<File>,
    pub(super) refs: File,
    pub(super) packs: File,
}
impl Plan {
    pub(crate) fn open(root: &Path, branch: &str, url: &str) -> Res<Self> {
        use std::os::unix::fs::OpenOptionsExt;
        if !simple(branch) {
            return Err("git_fetch_input_invalid");
        }
        let base = std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
            .open(root)
            .map_err(|_| LAYOUT)?;
        exact(&base, ".git", true)?;
        let gd = dir(&base, ".git")?;
        absent(
            &gd,
            &[
                "commondir",
                "worktrees",
                "shallow",
                "config.worktree",
                "packed-refs",
                "reftable",
                "modules",
            ],
        )?;
        let config = file(&gd, "config")?.ok_or(CONFIG)?;
        let raw = text(&config, 32768)?;
        check_config(&raw, url)?;
        let refroot = dir(&gd, "refs")?;
        absent(&refroot, &["replace"])?;
        exact(&refroot, "remotes", true)?;
        let remotes = dir(&refroot, "remotes")?;
        exact(&remotes, "origin", true)?;
        let refs = dir(&remotes, "origin")?;
        exact(&refs, branch, false)?;
        let objects = dir(&gd, "objects")?;
        let packs = dir(&objects, "pack")?;
        if entries(&packs)?.iter().any(|n| n.ends_with(".promisor")) {
            return Err(LAYOUT);
        }
        let oi = dir(&objects, "info")?;
        absent(&oi, &["alternates", "http-alternates"])?;
        let gd_entries = entries(&gd)?;
        if gd_entries.iter().any(|s| s == "info") {
            absent(&dir(&gd, "info")?, &["grafts"])?;
        }
        if gd_entries.iter().any(|s| s == "hooks")
            && entries(&dir(&gd, "hooks")?)?
                .iter()
                .any(|n| !n.ends_with(".sample"))
        {
            return Err("git_fetch_hooks_unsupported");
        }
        // Even with logAllRefUpdates=false Git appends to an existing reflog.
        let mut logs = gd.try_clone().map_err(|_| LAYOUT)?;
        for n in ["logs", "refs", "remotes", "origin"] {
            if at::statat(&logs, n, AtFlags::SYMLINK_NOFOLLOW).is_err_and(|e| e == Errno::NOENT) {
                break;
            }
            logs = dir(&logs, n)?;
            if n == "origin" {
                absent(&logs, &[branch])?;
            }
        }
        let head = text(&file(&gd, "HEAD")?.ok_or(LAYOUT)?, 128)?;
        let h = head.trim_end_matches('\n');
        if let Some(local) = h.strip_prefix("ref: refs/heads/") {
            if !simple(local) {
                return Err(LAYOUT);
            }
            if let Some(f) = file(&dir(&refroot, "heads")?, local)? {
                oid_file(&f)?;
            }
        } else if !oid(h) {
            return Err(LAYOUT);
        }
        let old_oid = file(&refs, branch)?.as_ref().map(oid_file).transpose()?;
        let pins = vec![base, gd, config, refroot, remotes, objects];
        let mut ids = pins.iter().map(id).collect::<Res<Vec<_>>>()?;
        ids.extend([id(&refs)?, id(&packs)?]);
        let snapshot = Snapshot {
            root: root.into(),
            branch: branch.into(),
            url: url.into(),
            target: format!("refs/remotes/origin/{branch}"),
            old_oid,
            ids,
            config_digest: sha(raw.as_bytes()),
            head,
        };
        Ok(Self {
            snapshot,
            _pins: pins,
            refs,
            packs,
        })
    }
    pub(crate) fn effect(&self) -> Value {
        serde_json::to_value(&self.snapshot).expect("fetch snapshot")
    }
    // Independent observation after a lost writer receipt. An observed OID is
    // not attribution: another Git client may have updated the same ref.
    pub(super) fn observe_ref(&self) -> Res<Option<String>> {
        let p = Self::open(
            &self.snapshot.root,
            &self.snapshot.branch,
            &self.snapshot.url,
        )?;
        let mut prior = self.snapshot.clone();
        prior.old_oid.clone_from(&p.snapshot.old_oid);
        if prior != p.snapshot {
            return Err(CHANGED);
        }
        Ok(p.snapshot.old_oid)
    }
    pub(crate) fn check(&self) -> Res<()> {
        self.snapshot.reopen().map(drop)
    }
}
impl Snapshot {
    pub(super) fn reopen(&self) -> Res<Plan> {
        let p = Plan::open(&self.root, &self.branch, &self.url).map_err(|_| CHANGED)?;
        if p.snapshot != *self {
            return Err(CHANGED);
        }
        Ok(p)
    }
}

pub(super) fn publish(s: &Snapshot, verified: &Verified) -> Res<&'static str> {
    let new_oid = verified.tip.as_str();
    if !oid(new_oid) || !oid(&verified.pack) {
        return Err("git_fetch_verify_failed");
    }
    let repo = s.reopen()?;
    let name = &s.branch;
    let lock = format!("{name}.lock");
    let mut f = File::from(
        at::openat(
            &repo.refs,
            lock.as_str(),
            OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::from_bits_truncate(0o644),
        )
        .map_err(|e| {
            if e == Errno::EXIST {
                "git_fetch_ref_locked"
            } else {
                "git_fetch_ref_write_failed"
            }
        })?,
    );
    // Same exclusive <ref>.lock + compare-under-lock + rename protocol used by
    // Git's files backend for a direct loose ref. Do not retry another client's lock.
    let update = (|| {
        s.reopen()?;
        // A competing maintenance process or an incomplete import must not turn a
        // verified staging receipt into publication of a missing project object.
        for (ext, expected) in [
            ("pack", &verified.pack_digest),
            ("idx", &verified.idx_digest),
        ] {
            let f = file(&repo.packs, &format!("pack-{}.{ext}", verified.pack))?
                .ok_or("git_fetch_import_changed")?;
            if sha(&content(&f, MAX_PACK as u64)?) != *expected {
                return Err("git_fetch_import_changed");
            }
        }
        if s.old_oid.as_deref() == Some(new_oid) {
            return Ok("unchanged");
        }
        writeln!(f, "{new_oid}")
            .and_then(|()| f.sync_all())
            .map_err(|_| "git_fetch_ref_write_failed")?;
        let check = file(&repo.refs, &lock)?.ok_or(CHANGED)?;
        if id(&check)? != id(&f)? {
            return Err(CHANGED);
        }
        at::renameat(&repo.refs, lock.as_str(), &repo.refs, name.as_str())
            .map_err(|_| "git_fetch_ref_write_failed")?;
        Ok(if s.old_oid.is_some() {
            "fastForwarded"
        } else {
            "created"
        })
    })();
    if !matches!(update, Ok("created" | "fastForwarded"))
        && file(&repo.refs, &lock)?.as_ref().map(id).transpose()? == Some(id(&f)?)
    {
        at::unlinkat(&repo.refs, lock.as_str(), AtFlags::empty())
            .map_err(|_| "git_fetch_ref_lock_cleanup_failed")?;
    }
    update
}

pub(super) fn install(s: &Snapshot, stage: &Path, pack: &Verified, ext: &str) -> Res<&'static str> {
    let repo = s.reopen()?;
    if !oid(&pack.pack) || !matches!(ext, "pack" | "idx") {
        return Err("git_fetch_verify_failed");
    }
    let name = format!("pack-{}.{ext}", pack.pack);
    let src = staged_pack_dir(stage)?;
    let expect = if ext == "pack" {
        &pack.pack_digest
    } else {
        &pack.idx_digest
    };
    if pack_digest(&src, &name)? != *expect {
        return Err("git_fetch_verified_file_changed");
    }
    // RENAME_EXCL on macOS: install the complete checked file or observe a
    // concurrent winner. Never truncate/overwrite a pre-existing Git pack/index.
    match at::renameat_with(
        &src,
        name.as_str(),
        &repo.packs,
        name.as_str(),
        at::RenameFlags::NOREPLACE,
    ) {
        Ok(()) => Ok("installed"),
        Err(Errno::EXIST) => {
            let existing = file(&repo.packs, &name)?.ok_or(CHANGED)?;
            if sha(&content(&existing, MAX_PACK as u64)?) != *expect {
                return Err("git_fetch_object_collision");
            }
            Ok("alreadyPresent")
        }
        Err(Errno::XDEV) => Err("git_fetch_cross_device_unsupported"),
        Err(_) => Err("git_fetch_import_failed"),
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn config_refuses_requirements_instead_of_overriding_them() {
        let raw="[core]\nrepositoryformatversion=0\nbare=false\nlogallrefupdates=false\n[remote \"origin\"]\nurl=https://127.0.0.1:1234/fixture.git\nfetch=+refs/heads/*:refs/remotes/origin/*\n";
        let url = "https://127.0.0.1:1234/fixture.git";
        assert!(check_config(raw, url).is_ok());
        for extra in [
            "[include]\npath=more",
            "[extensions]\npartialClone=origin",
            "[core]\nhooksPath=hooks",
            "[remote \"origin\"]\npushurl=unused",
        ] {
            assert!(check_config(&format!("{raw}{extra}"), url).is_err())
        }
        assert_eq!(
            check_config(raw, "https://127.0.0.1:1235/fixture.git"),
            Err(REMOTE)
        );
    }
}
