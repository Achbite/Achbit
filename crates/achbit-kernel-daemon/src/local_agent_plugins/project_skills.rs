//! Read project guidance relative to a verified collection directory. Discovery never grants a mount.
use super::*;
use achbit_host_connection::plugin_artifact::skill_frontmatter;
use achbit_kernel_runtime::file_access::{process_visible_path, SkillReadScope};
use sha2::{Digest, Sha256};
use std::{
    ffi::OsString,
    io::{BufRead, BufReader, Read},
};

/// Only paths under a captured project boundary may introduce nested declarations.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct SkillScope {
    pub roots: Vec<PathBuf>,
    pub focus: Vec<PathBuf>,
    pub user: Option<PathBuf>,
}

impl SkillScope {
    pub(crate) fn roots(roots: &[PathBuf]) -> Self {
        Self {
            roots: roots.to_vec(),
            ..Self::default()
        }
    }
}

fn scoped_uri(slug: &str, path: &Path) -> String {
    let digest = Sha256::digest(path.to_string_lossy().as_bytes());
    format!("plugin://{slug}-S{:x}@project", digest)
}

#[derive(Clone)]
struct Site {
    path: PathBuf,
    only: Option<PathBuf>,
}

/// Project manuals may point to a local SKILL.md, a bundle, or a skills collection.
/// open_entry and directory::open verify every component again when used.
fn sites(dir: &Path, root: &Path) -> Vec<Site> {
    let mut result = PROJECT_SKILL_DIRECTORIES
        .iter()
        .map(|name| Site {
            path: dir.join(name),
            only: None,
        })
        .collect::<Vec<_>>();
    let Some(file) = ["AGENTS.md", "Agents.md"]
        .iter()
        .find_map(|name| open_entry(&dir.join(name)).ok())
    else {
        return result;
    };
    if !file
        .metadata()
        .is_ok_and(|m| m.is_file() && m.len() <= 64 * 1024)
    {
        return result;
    }
    let mut text = String::new();
    if file.take(64 * 1024 + 1).read_to_string(&mut text).is_err() || text.len() > 64 * 1024 {
        return result;
    }
    static LINKS: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    for cap in LINKS
        .get_or_init(|| regex::Regex::new(r"\]\(([^()\r\n]+)\)").unwrap())
        .captures_iter(&text)
    {
        let target = cap[1].trim().trim_matches(['<', '>']);
        if target.contains("://") || target.contains('#') {
            continue;
        }
        let mut path = dir.to_owned();
        let mut valid = true;
        for part in Path::new(target).components() {
            match part {
                std::path::Component::Normal(p) => path.push(p),
                std::path::Component::CurDir => (),
                std::path::Component::ParentDir if path != root => {
                    path.pop();
                }
                _ => {
                    valid = false;
                    break;
                }
            }
        }
        if !valid || !path.starts_with(root) {
            continue;
        }
        if path.file_name().is_some_and(|p| p == "skills") {
            result.push(Site { path, only: None });
        } else {
            let entry = if path.file_name().is_some_and(|s| s == "SKILL.md") {
                path
            } else if path.is_dir() {
                path.join("SKILL.md")
            } else {
                continue;
            };
            if let Some(collection) = entry
                .parent()
                .and_then(Path::parent)
                .filter(|p| p.starts_with(root))
            {
                result.push(Site {
                    path: collection.to_owned(),
                    only: Some(entry),
                });
            }
        }
    }
    result
}

pub(super) fn discover(scope: &SkillScope, mounts: &MountClaims) -> Vec<PluginCatalogEntry> {
    let mut all = BTreeMap::new();
    let mut project_names = HashSet::new();
    // Retain both siblings, but resolve overrides within one directory chain.
    for root in &scope.roots {
        let Some(root) = verified_dir(root) else {
            continue;
        };
        let mut focused: Vec<_> = scope
            .focus
            .iter()
            .filter(|p| p.starts_with(&root))
            .filter_map(|p| verified_dir(p))
            .collect();
        if focused.is_empty() {
            focused.push(root.clone());
        }
        for focus in focused {
            let mut branch = BTreeMap::new();
            let chain: Vec<_> = focus
                .ancestors()
                .take_while(|p| p.starts_with(&root))
                .collect();
            for dir in chain.into_iter().rev() {
                for site in sites(dir, &root) {
                    scan(
                        site,
                        mounts,
                        &mut branch,
                        &mut project_names,
                        dir != root,
                        false,
                    );
                }
            }
            for (slug, source) in branch {
                let uri = source.public.uri.clone();
                if all
                    .get(&uri)
                    .is_some_and(|p: &PluginSource| p.file_entry() != source.file_entry())
                {
                    let mut source = source;
                    source.public.uri = scoped_uri(&slug, source.file_entry().unwrap());
                    all.insert(source.public.uri.clone(), source);
                } else {
                    all.insert(uri, source);
                }
            }
        }
    }
    if let Some(path) = &scope.user {
        let mut items = BTreeMap::new();
        scan(
            Site {
                path: path.clone(),
                only: None,
            },
            mounts,
            &mut items,
            &mut HashSet::new(),
            false,
            true,
        );
        for (slug, source) in items {
            if !project_names.contains(&slug) {
                all.insert(source.public.uri.clone(), source);
            }
        }
    }
    all.into_values().map(PluginCatalogEntry::Loaded).collect()
}

fn verified_dir(path: &Path) -> Option<PathBuf> {
    let canonical = path.canonicalize().ok()?;
    (canonical.is_dir() && process_visible_path(path) == process_visible_path(&canonical))
        .then_some(path.to_owned())
}

fn scan(
    site: Site,
    mounts: &MountClaims,
    skills: &mut BTreeMap<String, PluginSource>,
    names_seen: &mut HashSet<String>,
    nested: bool,
    user: bool,
) {
    let collection = site.path;
    {
        let Ok(dir) = directory::open(&collection) else {
            return;
        };
        let Ok(mut names) = directory::names(&dir, &collection) else {
            return;
        };
        names.sort();
        for name in names {
            let Some(name) = name.to_str() else { continue };
            if name.starts_with('.') || matches!(name, "node_modules" | "target") {
                continue;
            }
            let child = collection.join(name);
            // A directory may itself have a .md suffix. Only a child directory with its own
            // entry owns a bundle; SKILL.md directly in the shared collection is a single file.
            let bundle = directory::child(&dir, &child).ok();
            let (parent, path, scope) = match &bundle {
                Some(bundle) => (
                    bundle,
                    child.join("SKILL.md"),
                    SkillReadScope::Bundle(child),
                ),
                None if name.ends_with(".md") => {
                    (&dir, child.clone(), SkillReadScope::Entry(child))
                }
                _ => continue,
            };
            if site.only.as_ref().is_some_and(|p| p != &path)
                || path.to_str().is_none()
                || mounts.disabled(&path)
            {
                continue;
            }
            let Ok(file) = directory::file(parent, &path) else {
                continue;
            };
            let Ok(text) = read_entry(file) else {
                continue;
            };
            let Ok(Some(meta)) = skill_frontmatter(&text) else {
                continue;
            };
            let (Some(name), Some(description)) = (meta.name, meta.description) else {
                continue;
            };
            let Some(name) = skill_name(&name) else {
                continue;
            };
            let description = description.split_whitespace().collect::<Vec<_>>().join(" ");
            if description.is_empty() {
                continue;
            }
            let slug = project_skill_slug(name);
            if !slug.starts_with(|c: char| c.is_ascii_alphanumeric()) {
                continue;
            }
            names_seen.insert(slug.clone());
            if meta.manual_only {
                skills.remove(&slug); // A nearer manual declaration must not expose a shadowed definition.
                continue;
            }
            let Ok(mut source) = project_skill_source(&path, &slug, name, &description, scope)
            else {
                continue;
            };
            if let Some(uri) = mounts.entries.get(&path) {
                source.public.uri = uri.clone();
            } else if user {
                source.public.uri = format!("plugin://{slug}@user");
            } else if nested {
                source.public.uri = scoped_uri(&slug, &path);
            }
            skills.insert(slug, source);
        }
    }
}

/// A project entry retains its read boundary when an explicit mount supplies the URI.
pub(super) fn mounted_scope(path: &Path) -> Option<SkillReadScope> {
    let collection = |dir: &Path| {
        PROJECT_SKILL_DIRECTORIES
            .iter()
            .any(|suffix| dir.ends_with(suffix))
    };
    let dir = path.parent()?;
    if collection(dir) {
        Some(SkillReadScope::Entry(path.to_owned()))
    } else if dir.parent().is_some_and(collection) {
        Some(SkillReadScope::Bundle(dir.to_owned()))
    } else {
        None
    }
}

pub(super) fn open_entry(path: &Path) -> std::io::Result<fs::File> {
    let dir = directory::open(path.parent().ok_or(std::io::ErrorKind::InvalidInput)?)?;
    directory::file(&dir, path)
}

pub(super) fn read_entry(file: fs::File) -> std::io::Result<String> {
    use std::io::{Error, ErrorKind};
    let meta = file.metadata()?;
    if !meta.is_file() {
        return Err(ErrorKind::InvalidInput.into());
    }
    let oversized = || Error::new(ErrorKind::InvalidData, "Skill exceeds the size limit");
    if meta.len() > MAX_SKILL_BYTES {
        return Err(oversized());
    }
    if meta.len() == 0 {
        return Err(Error::new(ErrorKind::InvalidData, "Empty Skill entry"));
    }
    // Peek only the opening delimiter (including optional BOM). Plain registered Markdown
    // uses its registration label; it has no searchable body-derived description.
    const LIMIT: u64 = 16 * 1024;
    let mut reader = BufReader::with_capacity(512, file.take(LIMIT + 1));
    let prefix = reader.fill_buf()?;
    let prefix = prefix.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(prefix);
    if !prefix.starts_with(b"---") {
        if std::str::from_utf8(prefix).is_err_and(|e| e.error_len().is_some()) {
            return Err(Error::new(
                ErrorKind::InvalidData,
                "stream did not contain valid UTF-8",
            ));
        }
        return Ok(String::new());
    }
    let mut text = String::new();
    if reader.read_line(&mut text)? == 0 || text.trim_start_matches('\u{feff}').trim_end() != "---"
    {
        return Ok(String::new());
    }
    loop {
        let start = text.len();
        if reader.read_line(&mut text)? == 0 || text.len() as u64 > LIMIT {
            return Err(Error::new(
                ErrorKind::InvalidData,
                "Unclosed or oversized Skill YAML frontmatter",
            ));
        }
        if text[start..].trim_end() == "---" {
            return Ok(text);
        }
    }
}

#[cfg(unix)]
mod directory {
    use super::*;
    use rustix::fs::{openat, Dir, Mode, OFlags, CWD};
    use std::{
        io,
        os::{fd::OwnedFd, unix::ffi::OsStringExt},
        path::Component,
    };
    type Directory = OwnedFd;
    const DIRECTORY: OFlags = OFlags::RDONLY
        .union(OFlags::DIRECTORY)
        .union(OFlags::NOFOLLOW)
        .union(OFlags::CLOEXEC);

    pub(super) fn open(path: &Path) -> io::Result<Directory> {
        let mut dir = openat(CWD, "/", DIRECTORY, Mode::empty())?;
        for part in path.components() {
            if let Component::Normal(part) = part {
                dir = openat(&dir, part, DIRECTORY, Mode::empty())?;
            }
        }
        Ok(dir)
    }
    pub(super) fn child(dir: &Directory, path: &Path) -> io::Result<Directory> {
        Ok(openat(
            dir,
            path.file_name().unwrap(),
            DIRECTORY,
            Mode::empty(),
        )?)
    }
    pub(super) fn names(dir: &Directory, _: &Path) -> io::Result<Vec<OsString>> {
        Ok(Dir::read_from(dir)?
            .filter_map(Result::ok)
            .map(|entry| OsString::from_vec(entry.file_name().to_bytes().to_vec()))
            .collect())
    }
    pub(super) fn file(dir: &Directory, path: &Path) -> io::Result<fs::File> {
        Ok(openat(
            dir,
            path.file_name().unwrap(),
            OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC | OFlags::NONBLOCK,
            Mode::empty(),
        )?
        .into())
    }
}

#[cfg(windows)]
mod directory {
    use super::*;
    use std::{
        io,
        os::windows::fs::{MetadataExt, OpenOptionsExt},
    };
    // Keep ancestors open without delete sharing while resolving the next component.
    pub(super) struct Directory(Vec<fs::File>);
    fn checked(path: &Path, directory: bool) -> io::Result<fs::File> {
        const OPEN_REPARSE_POINT: u32 = 0x0020_0000;
        const BACKUP_SEMANTICS: u32 = 0x0200_0000;
        const REPARSE_POINT: u32 = 0x400;
        let file = fs::OpenOptions::new()
            .read(true)
            .share_mode(1 | 2)
            .custom_flags(OPEN_REPARSE_POINT | BACKUP_SEMANTICS)
            .open(path)?;
        let meta = file.metadata()?;
        if meta.file_attributes() & REPARSE_POINT != 0
            || if directory {
                !meta.is_dir()
            } else {
                !meta.is_file()
            }
        {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        Ok(file)
    }
    pub(super) fn open(path: &Path) -> io::Result<Directory> {
        let mut handles = Vec::new();
        for ancestor in path.ancestors().collect::<Vec<_>>().into_iter().rev() {
            handles.push(checked(ancestor, true)?);
        }
        Ok(Directory(handles))
    }
    pub(super) fn child(_: &Directory, path: &Path) -> io::Result<Directory> {
        Ok(Directory(vec![checked(path, true)?]))
    }
    pub(super) fn names(dir: &Directory, path: &Path) -> io::Result<Vec<OsString>> {
        debug_assert!(!dir.0.is_empty());
        Ok(fs::read_dir(path)?
            .filter_map(Result::ok)
            .map(|entry| entry.file_name())
            .collect())
    }
    pub(super) fn file(_: &Directory, path: &Path) -> io::Result<fs::File> {
        checked(path, false)
    }
}
