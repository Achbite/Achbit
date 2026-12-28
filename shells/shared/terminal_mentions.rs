//! Combined file/plugin completion. Browsing lists names; only sending resolves attachments.
use crate::i18n::Language;
use crate::terminal_editor::{Binding, Draft, Editor, FileTarget};
use achbit_kernel_abi::MAX_MESSAGE_FILESYSTEM_REFERENCES;
use achbit_kernel_client::{
    FilesystemReference, FilesystemReferencePathInput, HttpKernelClient, ModelProfiles,
    PluginCatalogItem, PluginCatalogProjection, PluginSelectionInput, RunProjection,
    SessionProjection,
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
    index: Option<usize>,
    scope: Option<Scope>,
    job: Option<tokio::task::JoinHandle<Result<Vec<Candidate>, String>>>,
    catalog_job: Option<tokio::task::JoinHandle<Result<PluginCatalogProjection, String>>>,
    catalog_error: Option<String>,
    pending_plugin: Option<(String, String)>,
    files: Vec<Candidate>,
    pub error: Option<String>,
}
impl Drop for Mentions {
    fn drop(&mut self) {
        if let Some(j) = self.job.take() {
            j.abort()
        }
        if let Some(j) = self.catalog_job.take() {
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
    pub fn selected(&self) -> Option<usize> {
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
        // Catalog changes need not change the session revision. Start one lookup
        // as soon as a picker opens, independently of file navigation and filter keys.
        if !self.open() {
            if let Ok(runtime) = tokio::runtime::Handle::try_current() {
                let client = client.clone();
                self.catalog_job = Some(runtime.spawn(async move {
                    client
                        .conversation_plugin_catalog()
                        .await
                        .map_err(|e| e.to_string())
                }));
            }
        }
        if self.active.as_ref() != Some(&t) {
            self.pending_plugin = None;
            self.index = Some(0)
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
    pub async fn collect(
        &mut self,
        editor: &mut Editor,
        catalog: &mut PluginCatalogProjection,
        lang: Language,
    ) -> Result<bool, String> {
        let mut changed = false;
        if self.job.as_ref().is_some_and(|j| j.is_finished()) {
            match self.job.take().unwrap().await {
                Ok(Ok(f)) => self.files = f,
                Ok(Err(e)) => self.error = Some(e),
                Err(e) => self.error = Some(e.to_string()),
            }
            changed = true;
        }
        if self.catalog_job.as_ref().is_some_and(|j| j.is_finished()) {
            let pending = self.pending_plugin.take();
            let fresh = self
                .catalog_job
                .take()
                .unwrap()
                .await
                .unwrap_or_else(|e| Err(e.to_string()))
                .map_err(|e| {
                    let message = lang.format("tui.pluginRefreshFailed", &[e]);
                    self.catalog_error = Some(message.clone());
                    message
                })?;
            let old = self.candidates(Some(catalog), lang);
            *catalog = fresh;
            if let Some(selected) = self.index.and_then(|i| old.get(i)) {
                let rows = self.candidates(Some(catalog), lang);
                // A disappeared selection must not silently target its new neighbour.
                self.index = rows.iter().position(|row| {
                    row.id == selected.id
                        && std::mem::discriminant(&row.kind)
                            == std::mem::discriminant(&selected.kind)
                });
                if let (Some(index), Some((uri, selection_id))) = (self.index, pending) {
                    if rows[index].id == uri {
                        self.accept(editor, rows[index].clone(), selection_id)?;
                    }
                }
            }
            changed = true;
        }
        Ok(changed)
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
        self.pending_plugin = None;
        if n > 0 {
            self.index = Some(match self.index {
                Some(i) => (i as isize + delta).rem_euclid(n as isize) as usize,
                None if delta < 0 => n - 1,
                None => 0,
            });
        }
    }
    pub fn accept(
        &mut self,
        e: &mut Editor,
        row: Candidate,
        selection_id: String,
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
            Kind::Plugin { uri, error } => {
                // Keep typing responsive if Enter arrives before the catalog. Only
                // complete the same selection, never submit a message on refresh.
                if self.catalog_job.is_some() {
                    self.pending_plugin = Some((uri, selection_id));
                    return Ok(());
                }
                if let Some(error) = &self.catalog_error {
                    return Err(error.clone());
                }
                if let Some(error) = error {
                    return Err(error);
                }
                if e.draft.plugins().any(|p| p.uri == uri) {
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
    language: Language,
    c: &HttpKernelClient,
    p: &SessionProjection,
    d: &Draft,
    cmd: &mut serde_json::Value,
) -> Result<(), String> {
    let refs = resolve_files(c, p, d).await?;
    if !refs.is_empty() {
        attach_readers(language, c, p, &refs, cmd).await?;
        cmd["filesystemReferences"] = serde_json::json!(refs);
    }
    Ok(())
}

const PDF: &str = "application/pdf";
pub(crate) const PDF_URI: &str = "plugin://pdf@first-party";

pub(crate) fn reader_help(
    language: Language,
    plugin: achbit_host_connection::plugin_artifact::NativePlugin,
    reader: Option<&PluginCatalogItem>,
) -> String {
    let key = match reader {
        None => "shell.readerInstall",
        Some(item) if !item.enabled && item.error.is_none() => "shell.readerEnable",
        Some(_) => "shell.readerCheck",
    };
    language.format(key, &[plugin.id().to_string(), plugin.name().to_string()])
}

// Queued messages keep their run's frozen capabilities even after a profile edit.
fn queued_pdf_input(command: &serde_json::Value, run: Option<&RunProjection>) -> Option<bool> {
    run.filter(|run| {
        command["type"] == "message.submit" && matches!(run.status.as_str(), "running" | "waiting")
    })
    .map(|run| run.file_input_media_types.iter().any(|mime| mime == PDF))
}

fn profile_pdf_input(profiles: &ModelProfiles, profile_id: Option<&str>) -> bool {
    let id = profile_id.or(profiles.default_profile_id.as_deref());
    profiles.profiles.iter().any(|profile| {
        Some(profile.id.as_str()) == id
            && profile.parameters.kind == "openaiCompatible"
            && profile
                .parameters
                .file_input_media_types
                .iter()
                .any(|mime| mime == PDF)
    })
}

pub async fn attach_readers(
    language: Language,
    client: &HttpKernelClient,
    target: &SessionProjection,
    refs: &[FilesystemReference],
    command: &mut serde_json::Value,
) -> Result<(), String> {
    let mut files = refs.iter().filter(|r| r.kind == "file").collect::<Vec<_>>();
    if files.iter().any(|r| r.media_type.is_none()) {
        return Err(language.text("cli.fileMediaType").into());
    }
    if files.iter().any(|r| r.media_type.as_deref() == Some(PDF)) {
        let native = match queued_pdf_input(command, target.run.as_ref()) {
            Some(frozen) => frozen,
            None => {
                let profiles = client
                    .model_profiles()
                    .await
                    .map_err(|error| error.to_string())?;
                let profile_id = command["profileId"].as_str().or_else(|| {
                    target
                        .model_settings
                        .as_ref()
                        .map(|settings| settings.profile_id.as_str())
                });
                profile_pdf_input(&profiles, profile_id)
            }
        };
        if native {
            files.retain(|r| r.media_type.as_deref() != Some(PDF));
        }
    }
    if files.is_empty() {
        return Ok(());
    }
    let catalog = client
        .conversation_plugin_catalog()
        .await
        .map_err(|e| e.to_string())?;
    let mut selections = command["pluginSelections"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    for r in files {
        let mime = r.media_type.as_deref().unwrap_or_default();
        if let Some(item) = choose_reader(language, &catalog, mime, &selections)? {
            if !selections.iter().any(|v| v["uri"] == item.uri) {
                selections.push(serde_json::json!({
                    "selectionId":format!("plugin-selection:{}",r.reference_id),
                    "uri":item.uri,
                    "label":item.display_name
                }));
            }
        }
    }
    if !selections.is_empty() {
        command["pluginSelections"] = serde_json::Value::Array(selections);
    }
    Ok(())
}

fn choose_reader<'a>(
    language: Language,
    catalog: &'a PluginCatalogProjection,
    mime: &str,
    selections: &[serde_json::Value],
) -> Result<Option<&'a PluginCatalogItem>, String> {
    let matches = catalog
        .plugins
        .iter()
        .filter(|item| item.activation_media_types.iter().any(|s| s == mime))
        .collect::<Vec<_>>();
    let available = matches
        .iter()
        .copied()
        .filter(|item| item.available && item.enabled)
        .collect::<Vec<_>>();
    match available.as_slice() {
        [] if catalog.setup_media_types.iter().any(|m| m == mime)
            && !matches
                .iter()
                .any(|reader| selections.iter().any(|s| s["uri"] == reader.uri))
            && !(mime == PDF && selections.iter().any(|s| s["uri"] == PDF_URI)) =>
        {
            Ok(None)
        }
        [] if mime != PDF && matches.is_empty() => Ok(None),
        [] => {
            let detail = matches.iter().find_map(|item| item.error.as_ref());
            let hint = if mime == PDF {
                let reader = matches.iter().copied().find(|item| item.uri == PDF_URI);
                format!(
                    "{} {}",
                    language.text("shell.readerMissing"),
                    reader_help(
                        language,
                        achbit_host_connection::plugin_artifact::NativePlugin::Pdf,
                        reader
                    )
                )
            } else {
                language.format("cli.pluginUnavailable", &[mime.to_owned()])
            };
            Err(match detail {
                Some(error) => format!("{hint} ({}: {})", error.code, error.message),
                None => format!("{hint} (plugin_selection_unavailable:{mime})"),
            })
        }
        [only] => Ok(Some(only)),
        _ => {
            let mut explicit = available
                .into_iter()
                .filter(|item| selections.iter().any(|s| s["uri"] == item.uri));
            match (explicit.next(), explicit.next()) {
                (Some(reader), None) => Ok(Some(reader)),
                _ => Err(format!(
                    "{} (plugin_selection_ambiguous:{mime})",
                    language.format("shell.readerAmbiguous", &[mime.to_owned()])
                )),
            }
        }
    }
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

#[cfg(test)]
mod reader_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn native_pdf_uses_the_selected_profile_or_frozen_queue_capabilities() {
        let mut profile = json!({
            "id":"native","name":"native","connectionId":"c","model":"model",
            "kind":"openaiCompatible","providerFlavor":"openai","enabled":true,
            "fileInputMediaTypes":[PDF]
        });
        let mut legacy = profile.clone();
        legacy["id"] = json!("legacy");
        legacy
            .as_object_mut()
            .unwrap()
            .remove("fileInputMediaTypes");
        let profiles: ModelProfiles = serde_json::from_value(json!({
            "profiles":[profile,legacy],"defaultProfileId":"native"
        }))
        .unwrap();
        assert!(profile_pdf_input(&profiles, None));
        assert!(!profile_pdf_input(&profiles, Some("legacy")));
        profile["kind"] = json!("anthropicMessages");
        let profiles = serde_json::from_value(json!({"profiles":[profile]})).unwrap();
        assert!(!profile_pdf_input(&profiles, Some("native")));

        let submit = json!({"type":"message.submit","profileId":"native"});
        let mut run: RunProjection = serde_json::from_value(json!({
            "status":"waiting","runId":"r","profileId":"legacy","workspaceBindings":[]
        }))
        .unwrap();
        assert_eq!(queued_pdf_input(&submit, Some(&run)), Some(false));
        run.file_input_media_types.push(PDF.to_string());
        run.status = "running".into();
        assert_eq!(queued_pdf_input(&submit, Some(&run)), Some(true));
        assert_eq!(
            queued_pdf_input(&json!({"type":"context.focus"}), Some(&run)),
            None
        );
        run.status = "completed".into();
        assert_eq!(queued_pdf_input(&submit, Some(&run)), None);
    }

    #[test]
    fn missing_pdf_points_to_an_explicit_install_preview_on_the_executing_host() {
        let catalog: PluginCatalogProjection =
            serde_json::from_value(json!({"revision":"r","plugins":[]})).unwrap();
        for lang in [Language::EnUs, Language::ZhCn] {
            let message = choose_reader(lang, &catalog, PDF, &[]).unwrap_err();
            assert!(message.contains("install --market achbit-pdf --plan"));
            assert!(choose_reader(lang, &catalog, "text/plain", &[])
                .unwrap()
                .is_none());
        }
    }

    #[test]
    fn readers_with_the_same_media_type_require_one_unambiguous_choice() {
        let item = |uri: &str| {
            json!({
                "uri":uri,"displayName":"Reader","shortDescription":"Read PDF documents.",
                "source":"cli","category":"tool","contributionKind":"cli","discovery":"default",
                "activationMediaTypes":[PDF],"enabled":true,"available":true
            })
        };
        let a = "plugin://pdf@first-party";
        let b = "plugin://alternate@cli";
        let mut catalog: PluginCatalogProjection = serde_json::from_value(json!({
            "revision":"r","plugins":[item(a),item(b)]
        }))
        .unwrap();
        catalog.validate().unwrap();
        let lang = Language::EnUs;
        assert!(choose_reader(lang, &catalog, PDF, &[])
            .unwrap_err()
            .contains("plugin_selection_ambiguous"));
        assert_eq!(
            choose_reader(lang, &catalog, PDF, &[json!({"uri":b})])
                .unwrap()
                .unwrap()
                .uri,
            b
        );
        assert!(choose_reader(lang, &catalog, PDF, &[json!({"uri":a}), json!({"uri":b})]).is_err());
        assert!(choose_reader(lang, &catalog, "text/plain", &[])
            .unwrap()
            .is_none());
        catalog.plugins[1].enabled = false;
        assert_eq!(
            choose_reader(lang, &catalog, PDF, &[])
                .unwrap()
                .unwrap()
                .uri,
            a
        );
        catalog.plugins[0].available = false;
        for lang in [Language::EnUs, Language::ZhCn] {
            let error = choose_reader(lang, &catalog, PDF, &[]).unwrap_err();
            assert!(error.contains("plugin_selection_unavailable"));
            assert!(error.contains(lang.text("shell.readerMissing")));
        }
        catalog.plugins[0]
            .activation_media_types
            .push(PDF.to_owned());
        assert!(catalog.validate().is_err());
    }
}
