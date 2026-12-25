//! Combined file/plugin completion. Browsing lists names; only sending resolves attachments.
use crate::i18n::Language;
use crate::terminal_editor::{Binding, Draft, Editor, FileTarget};
use achbit_kernel_abi::MAX_MESSAGE_FILESYSTEM_REFERENCES;
use achbit_kernel_client::{
    FilesystemReference, FilesystemReferencePathInput, HttpKernelClient, PluginCatalogProjection,
    PluginSelectionInput, SessionProjection,
};
use std::ops::Range;
use std::path::{Path, PathBuf};
#[derive(Debug, Clone, PartialEq)]
struct Trigger {
    range: Range<usize>,
    query: String,
}
fn trigger(d: &Draft) -> Option<Trigger> {
    let before = &d.text[..d.cursor];
    let start = before.rfind('@')?;
    if before[..start]
        .chars()
        .next_back()
        .is_some_and(|c| !c.is_whitespace())
    {
        return None;
    }
    if d.marks.iter().any(|m| m.range.start == start) {
        return None;
    }
    let raw = &before[start + 1..];
    let quoted = raw.starts_with('"');
    let q = raw.strip_prefix('"').unwrap_or(raw);
    if q.contains(['\n', '\r', '@', '"']) || (!quoted && q.chars().any(char::is_whitespace)) {
        return None;
    }
    let after = &d.text[d.cursor..];
    let end = if quoted {
        after.find('"').map(|i| i + 1).unwrap_or(0)
    } else {
        after.find(char::is_whitespace).unwrap_or(after.len())
    };
    Some(Trigger {
        range: start..d.cursor + end,
        query: q.into(),
    })
}
#[derive(Clone)]
pub struct Candidate {
    pub name: String,
    pub detail: String,
    pub id: String,
    kind: Kind,
}
#[derive(Clone)]
enum Kind {
    Plugin { uri: String, error: Option<String> },
    File(FileTarget),
    Directory(String),
}
#[derive(Clone, PartialEq)]
struct Scope {
    sid: Option<String>,
    roots: Vec<String>,
    startup: Option<PathBuf>,
    dir: String,
}
#[derive(Default)]
pub struct Mentions {
    active: Option<Trigger>,
    index: usize,
    scope: Option<Scope>,
    job: Option<tokio::task::JoinHandle<Result<Vec<Candidate>, String>>>,
    files: Vec<Candidate>,
    pub error: Option<String>,
}
impl Drop for Mentions {
    fn drop(&mut self) {
        if let Some(j) = self.job.take() {
            j.abort()
        }
    }
}
impl Mentions {
    pub fn open(&self) -> bool {
        self.active.is_some()
    }
    pub fn close(&mut self) {
        *self = Self::default()
    }
    pub fn query(&self) -> Option<&str> {
        self.active.as_ref().map(|t| t.query.as_str())
    }
    pub fn selected(&self) -> usize {
        self.index
    }
    pub fn refresh(
        &mut self,
        d: &Draft,
        client: &HttpKernelClient,
        p: Option<&SessionProjection>,
        startup: Option<&Path>,
    ) {
        let Some(t) = trigger(d) else {
            self.close();
            return;
        };
        if self.active.as_ref() != Some(&t) {
            self.index = 0
        }
        let dir = t.query.rsplit_once('/').map_or("", |(s, _)| s);
        let scope = Scope {
            sid: p.map(|p| p.session_id.clone()),
            roots: p
                .into_iter()
                .flat_map(|p| {
                    p.workspace_bindings
                        .iter()
                        .chain(p.session_directory_indexes.iter())
                })
                .map(|b| b.workspace_id.clone())
                .collect(),
            startup: startup.map(Path::to_owned),
            dir: dir.into(),
        };
        self.active = Some(t);
        if self.scope.as_ref() == Some(&scope) {
            return;
        }
        if let Some(j) = self.job.take() {
            j.abort()
        }
        self.files.clear();
        self.error = None;
        self.scope = Some(scope.clone());
        if (scope.sid.is_none() && scope.startup.is_none())
            || (scope.sid.is_some() && scope.roots.is_empty())
            || scope
                .dir
                .split('/')
                .any(|c| c == ".." || c == "." || c.contains(['\\', ':']))
            || scope.dir.starts_with('/')
        {
            return;
        }
        let c = client.clone();
        self.job = Some(tokio::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_millis(75)).await;
            fetch(&c, &scope).await
        }));
    }
    pub async fn collect(&mut self) -> bool {
        if self.job.as_ref().is_some_and(|j| j.is_finished()) {
            match self.job.take().unwrap().await {
                Ok(Ok(f)) => self.files = f,
                Ok(Err(e)) => self.error = Some(e),
                Err(e) => self.error = Some(e.to_string()),
            }
            true
        } else {
            false
        }
    }
    pub fn candidates(
        &self,
        catalog: Option<&PluginCatalogProjection>,
        lang: Language,
    ) -> Vec<Candidate> {
        let Some(t) = &self.active else { return vec![] };
        let q = t.query.to_lowercase();
        let mut rows = Vec::new();
        for p in catalog.into_iter().flat_map(|c| &c.plugins) {
            if [&p.display_name, &p.short_description, &p.uri]
                .iter()
                .any(|s| s.to_lowercase().contains(&q))
            {
                let error = if !p.enabled || !p.available || p.error.is_some() {
                    Some(
                        p.error
                            .as_ref()
                            .map(|e| format!("{}: {}", e.code, e.message))
                            .unwrap_or_else(|| {
                                lang.format(
                                    "tui.pluginUnavailable",
                                    std::slice::from_ref(&p.display_name),
                                )
                            }),
                    )
                } else {
                    None
                };
                rows.push(Candidate {
                    name: p.display_name.clone(),
                    detail: error.clone().unwrap_or_else(|| {
                        format!("{} · {}", lang.text("terminal.plugin"), p.short_description)
                    }),
                    id: p.uri.clone(),
                    kind: Kind::Plugin {
                        uri: p.uri.clone(),
                        error,
                    },
                })
            }
        }
        let leaf = q.rsplit('/').next().unwrap_or("");
        rows.extend(
            self.files
                .iter()
                .filter(|c| {
                    !c.name.chars().any(char::is_control) && fuzzy(&c.name.to_lowercase(), leaf)
                })
                .take(96)
                .cloned()
                .map(|mut c| {
                    c.detail = format!("{} · {}", lang.text("terminal.file"), c.detail);
                    c
                }),
        );
        rows
    }
    pub fn move_by(&mut self, delta: isize, n: usize) {
        if n > 0 {
            self.index = (self.index as isize + delta).rem_euclid(n as isize) as usize
        }
    }
    pub fn accept(
        &mut self,
        e: &mut Editor,
        row: Candidate,
        selection_id: String,
        extras: &[PluginSelectionInput],
    ) -> Result<(), String> {
        let Some(t) = self.active.clone() else {
            return Ok(());
        };
        if trigger(&e.draft).as_ref() != Some(&t) {
            self.close();
            return Ok(());
        }
        if row.name.chars().any(char::is_control) {
            return Err("invalid_mention_label".into());
        }
        let binding = match row.kind {
            Kind::Directory(path) => {
                let token = if path.contains(char::is_whitespace) {
                    format!("@\"{path}/")
                } else {
                    format!("@{path}/")
                };
                e.replace(t.range, &token, None);
                self.close();
                return Ok(());
            }
            Kind::Plugin { error: Some(e), .. } => return Err(e),
            Kind::Plugin { uri, .. } => {
                if extras.iter().chain(e.draft.plugins()).any(|p| p.uri == uri) {
                    e.replace(t.range, "", None);
                    self.close();
                    return Ok(());
                }
                Binding::Plugin(PluginSelectionInput {
                    selection_id,
                    uri,
                    label: row.name.clone(),
                })
            }
            Kind::File(f) => {
                if e.draft.files().any(|v| v == &f) {
                    e.replace(t.range, "", None);
                    self.close();
                    return Ok(());
                }
                if e.draft.files().count() >= MAX_MESSAGE_FILESYSTEM_REFERENCES {
                    return Err(format!(
                        "conversation_filesystem_references_limit: {MAX_MESSAGE_FILESYSTEM_REFERENCES}"
                    ));
                }
                Binding::File(f)
            }
        };
        e.replace(t.range, &format!("@{}", row.name), Some(binding));
        self.close();
        Ok(())
    }
}
/// Apply Host-issued references and the same MIME registration rules used by one-shot ask.
pub async fn attach(
    c: &HttpKernelClient,
    p: &SessionProjection,
    d: &Draft,
    cmd: &mut serde_json::Value,
) -> Result<(), String> {
    let refs = resolve_files(c, p, d).await?;
    if refs.is_empty() {
        return Ok(());
    }
    let catalog = c
        .conversation_plugin_catalog()
        .await
        .map_err(|e| e.to_string())?;
    let mut selections = cmd["pluginSelections"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    for r in &refs {
        let mime = r.media_type.as_deref().unwrap_or("");
        let matches: Vec<_> = catalog
            .plugins
            .iter()
            .filter(|item| item.activation_media_types.iter().any(|s| s == mime))
            .collect();
        if mime == "application/pdf" && matches.len() != 1 {
            return Err("plugin_selection_unavailable:application/pdf".into());
        }
        if let [item] = matches.as_slice() {
            if !item.available || !item.enabled {
                return Err(item
                    .error
                    .as_ref()
                    .map(|e| format!("{}: {}", e.code, e.message))
                    .unwrap_or_else(|| format!("plugin_selection_unavailable:{}", item.uri)));
            }
            if !selections.iter().any(|v| v["uri"] == item.uri) {
                selections.push(serde_json::json!({"selectionId":format!("plugin-selection:{}",r.reference_id),"uri":item.uri,"label":item.display_name}))
            }
        }
    }
    if !selections.is_empty() {
        cmd["pluginSelections"] = serde_json::Value::Array(selections)
    }
    cmd["filesystemReferences"] = serde_json::json!(refs);
    Ok(())
}
fn fuzzy(s: &str, q: &str) -> bool {
    let mut chars = s.chars();
    q.chars().all(|c| chars.by_ref().any(|v| v == c))
}
async fn fetch(c: &HttpKernelClient, s: &Scope) -> Result<Vec<Candidate>, String> {
    let mut rows = vec![];
    if let Some(sid) = &s.sid {
        let roots = c
            .shell_resource_roots(sid)
            .await
            .map_err(|e| e.to_string())?;
        let mut errors = vec![];
        let mut hits = 0;
        for root in roots {
            let Some(id) = root.resource.workspace_id else {
                continue;
            };
            // The Host also binds a private workdir to each Session. Being browsable
            // does not make that managed directory one of the user's chosen roots.
            if !s.roots.contains(&id)
                || !matches!(root.category.as_deref(), Some("project" | "reference"))
            {
                continue;
            }
            let es = match c.shell_resource_list(sid, &id, &s.dir).await {
                Ok(v) => v,
                Err(e) => {
                    errors.push(e.to_string());
                    continue;
                }
            };
            hits += 1;
            for v in es {
                if v.resource.workspace_id.as_ref() != Some(&id)
                    || !matches!(v.kind.as_str(), "file" | "directory")
                {
                    continue;
                }
                let path = v.resource.logical_path;
                let kind = if v.kind == "directory" {
                    Kind::Directory(path.clone())
                } else {
                    Kind::File(FileTarget::Bound {
                        workspace: id.clone(),
                        path: path.clone(),
                    })
                };
                rows.push(Candidate {
                    name: if v.kind == "directory" {
                        format!("{}/", v.name)
                    } else {
                        v.name
                    },
                    detail: format!("{} · {path}", root.name),
                    id: id.clone(),
                    kind,
                })
            }
        }
        if hits == 0 && !errors.is_empty() {
            return Err(errors.join("; "));
        }
    } else if let Some(root) = &s.startup {
        let base = root.to_str().ok_or("invalid_utf8_path")?;
        let mut here = root.to_owned();
        let mut list = c.shell_browse(base).await.map_err(|e| e.to_string())?;
        for part in s.dir.split('/').filter(|v| !v.is_empty()) {
            let entry = list
                .entries
                .iter()
                .find(|v| {
                    v.name == part
                        && matches!(v.kind, achbit_kernel_abi::HostBrowseEntryKind::Directory)
                })
                .ok_or("directory_unavailable")?;
            here = PathBuf::from(&entry.absolute_path);
            if !here.starts_with(root) {
                return Err("directory_outside_workspace".into());
            }
            list = c
                .shell_browse(&entry.absolute_path)
                .await
                .map_err(|e| e.to_string())?;
        }
        if Path::new(&list.absolute_path) != here {
            return Err("directory_changed".into());
        }
        for v in list.entries {
            let path = if s.dir.is_empty() {
                v.name.clone()
            } else {
                format!("{}/{}", s.dir, v.name)
            };
            let is_dir = matches!(v.kind, achbit_kernel_abi::HostBrowseEntryKind::Directory);
            rows.push(Candidate {
                name: if is_dir {
                    format!("{}/", v.name)
                } else {
                    v.name
                },
                detail: path.clone(),
                id: base.into(),
                kind: if is_dir {
                    Kind::Directory(path)
                } else {
                    Kind::File(FileTarget::Startup {
                        root: base.into(),
                        path,
                    })
                },
            })
        }
    }
    Ok(rows)
}

pub async fn resolve_files(
    c: &HttpKernelClient,
    p: &SessionProjection,
    d: &Draft,
) -> Result<Vec<FilesystemReference>, String> {
    let mut paths = vec![];
    let bound = |w: &str| {
        p.workspace_bindings
            .iter()
            .chain(&p.session_directory_indexes)
            .any(|b| b.workspace_id == w)
    };
    for f in d.files() {
        let (w, path) = match f {
            FileTarget::Bound { workspace, path } if bound(workspace) => (workspace.clone(), path),
            FileTarget::Bound { .. } => {
                return Err("conversation_resource_workspace_not_bound".into())
            }
            FileTarget::Startup { root, path } => {
                let mut found = None;
                for b in &p.workspace_bindings {
                    if c.shell_workspace_root_path(&p.session_id, &b.workspace_id)
                        .await
                        .map_err(|e| e.to_string())?
                        == *root
                    {
                        found = Some(b.workspace_id.clone());
                        break;
                    }
                }
                (
                    found.ok_or("conversation_resource_workspace_not_bound")?,
                    path,
                )
            }
        };
        let path = c
            .shell_resource_path(&p.session_id, &w, path)
            .await
            .map_err(|e| e.to_string())?;
        paths.push(FilesystemReferencePathInput {
            kind: "file".into(),
            path,
        })
    }
    if paths.is_empty() {
        return Ok(vec![]);
    }
    c.resolve_conversation_filesystem_references(&p.session_id, paths)
        .await
        .map_err(|e| e.to_string())
}
