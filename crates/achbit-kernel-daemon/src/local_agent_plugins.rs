#[cfg(test)]
mod project_skill_tests;
mod project_skills;
pub(crate) use project_skills::SkillScope;

use crate::local_agent_mcp::McpServerSource;
use achbit_host_connection::plugin_artifact::skill_metadata;
use achbit_kernel_runtime::file_access::{process_visible_path, SkillReadScope};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

const MAX_SKILL_BYTES: u64 = 512 * 1024;

/// Project Skill directories inside one workspace directory, lowest precedence first.
/// Prefer the project's Agent Skill convention over the product fallback.
const PROJECT_SKILL_DIRECTORIES: [&str; 2] = [".achbit/skills", ".agents/skills"];
/// URI authority for Skills discovered in a bound workspace rather than installed.
const PROJECT_SKILL_SCOPE: &str = "project";

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SkillMountSetting {
    id: String,
    path: String,
    #[serde(default = "enabled_by_default")]
    enabled: bool,
    #[serde(default)]
    activation_media_types: Vec<String>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct PluginSelectionInput {
    pub(crate) selection_id: String,
    pub(crate) uri: String,
    pub(crate) label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) previous_mcp_registration: Option<String>,
}

impl PluginSelectionInput {
    /// A previous Session snapshot records the raw MCP ID in its capability refs.
    /// Re-resolve only an address that belonged to that same registration.
    fn restore_mcp_uri(&mut self) -> bool {
        let Some(id) = &self.previous_mcp_registration else {
            return true;
        };
        let current = crate::local_agent_mcp::mcp_plugin_uri(id);
        if self.uri != current && self.uri != crate::local_agent_mcp::legacy_mcp_plugin_uri(id) {
            return false;
        }
        self.uri = current;
        true
    }
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
struct PublicPluginCatalogItem {
    uri: String,
    display_name: String,
    short_description: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    icon_ref: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    management: Option<Value>,
    activation_media_types: Vec<String>,
    enabled: bool,
    available: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<PluginCatalogError>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
struct PluginCatalogError {
    code: &'static str,
    message: String,
}

#[derive(Debug, Clone)]
enum PluginCatalogEntry {
    Skill(SkillLocator),
    Loaded(PluginSource),
    Unavailable(PublicPluginCatalogItem),
}

#[derive(Debug, Clone)]
struct SkillLocator {
    public: PublicPluginCatalogItem,
    id: String,
    path: PathBuf,
    // Catalogs through 0.7.93 appended a global ordinal to this prefix.
    legacy_mount: Option<LegacySkillMount>,
}

#[derive(Debug, Clone)]
struct LegacySkillMount {
    stem: String,
    root: PathBuf,
}

impl PluginCatalogEntry {
    fn public(&self) -> &PublicPluginCatalogItem {
        match self {
            Self::Skill(locator) => &locator.public,
            Self::Loaded(source) => &source.public,
            Self::Unavailable(public) => public,
        }
    }

    fn into_public(self) -> PublicPluginCatalogItem {
        match self {
            Self::Skill(locator) if !locator.public.enabled => locator.public,
            Self::Skill(locator) => match skill_plugin(&locator) {
                Ok(source) => source.public,
                Err(message) => PublicPluginCatalogItem {
                    error: Some(PluginCatalogError {
                        code: "skill_load_failed",
                        message,
                    }),
                    ..locator.public
                },
            },
            Self::Loaded(source) => source.public,
            Self::Unavailable(public) => public,
        }
    }
}

#[derive(Debug, Clone)]
enum PluginContribution {
    Skill {
        project_read: Option<SkillReadScope>,
        manual_only: bool,
    },
    Host,
    Container,
    Document,
    SessionDiagnostics,
    Mcp {
        plugin_uri: String,
    },
}

#[derive(Debug, Clone)]
struct PluginSource {
    public: PublicPluginCatalogItem,
    plugin_artifact_ref: String,
    plugin_instance_ref: String,
    capability_refs: Vec<String>,
    capability_summary: String,
    tool_prompt_provider: Option<Value>,
    contribution: PluginContribution,
    implementation: Value,
    content: Arc<[u8]>,
}

impl PluginSource {
    // Only index static names here. Discovery must neither start a provider nor
    // disclose its schemas, instructions or internal handles in the result.
    fn operation_names(&self) -> &'static str {
        match self.contribution {
            PluginContribution::Document => crate::local_agent_tool_catalog::DOCUMENT_RENDER_TOOL,
            PluginContribution::Host => {
                static NAMES: std::sync::LazyLock<String> = std::sync::LazyLock::new(|| {
                    crate::browser_tools::definitions()
                        .into_iter()
                        .map(|(name, _, _)| name)
                        .collect::<Vec<_>>()
                        .join(" ")
                });
                &NAMES
            }
            _ => "",
        }
    }

    fn file_entry(&self) -> Option<&Path> {
        self.implementation.get("path")?.as_str().map(Path::new)
    }

    fn manual_only(&self) -> bool {
        matches!(
            self.contribution,
            PluginContribution::Skill {
                manual_only: true,
                ..
            }
        )
    }

    fn same_input(&self, other: &Self) -> bool {
        self.public == other.public
            && self.implementation == other.implementation
            && self.content == other.content
            && match (&self.contribution, &other.contribution) {
                (
                    PluginContribution::Skill {
                        project_read: a,
                        manual_only: x,
                    },
                    PluginContribution::Skill {
                        project_read: b,
                        manual_only: y,
                    },
                ) => a == b && x == y,
                (PluginContribution::Skill { .. }, _) | (_, PluginContribution::Skill { .. }) => {
                    false
                }
                _ => true,
            }
    }
}

#[derive(Debug, Clone)]
pub(crate) struct ResolvedPluginSelection {
    catalog_revision: String,
    plugins: Vec<PluginSource>,
    mcp_plugin_instances: BTreeMap<String, String>,
    pub(crate) mcp_sources: Vec<McpServerSource>,
}

impl ResolvedPluginSelection {
    pub(crate) fn file_read_roots(&self) -> Vec<PathBuf> {
        self.plugins
            .iter()
            .filter(|plugin| {
                matches!(
                    plugin.contribution,
                    PluginContribution::Skill {
                        project_read: None,
                        ..
                    }
                )
            })
            .filter_map(|plugin| plugin.file_entry()?.parent().map(Path::to_path_buf))
            .collect()
    }
    pub(crate) fn project_reads(&self) -> Vec<SkillReadScope> {
        self.plugins
            .iter()
            .filter_map(|plugin| match &plugin.contribution {
                PluginContribution::Skill { project_read, .. } => project_read.clone(),
                _ => None,
            })
            .collect()
    }

    pub(crate) fn check_model_activation(
        &self,
        requested: &[PluginSelectionInput],
    ) -> Result<(), String> {
        if let Some(source) = self
            .plugins
            .iter()
            .find(|p| p.manual_only() && requested.iter().any(|s| s.uri == p.public.uri))
        {
            return Err(format!(
                "plugin_user_selection_required: {} requires explicit user selection",
                source.public.uri
            ));
        }
        Ok(())
    }

    pub(crate) fn same_inputs(&self, other: &Self) -> bool {
        self.plugins.len() == other.plugins.len()
            && self
                .plugins
                .iter()
                .zip(&other.plugins)
                .all(|(left, right)| left.same_input(right))
    }
    pub(crate) fn retain_prepared(&mut self, previous: &Self) {
        for plugin in &mut self.plugins {
            if let Some(existing) = previous
                .plugins
                .iter()
                .find(|entry| entry.same_input(plugin))
            {
                *plugin = existing.clone();
                if let PluginContribution::Mcp { plugin_uri } = &plugin.contribution {
                    self.mcp_plugin_instances
                        .insert(plugin_uri.clone(), plugin.plugin_instance_ref.clone());
                }
            }
        }
    }

    pub(crate) fn computer_use_instance(&self) -> Option<String> {
        self.plugins
            .iter()
            .find(|plugin| matches!(plugin.contribution, PluginContribution::Host))
            .map(|plugin| plugin.plugin_instance_ref.clone())
    }

    pub(crate) fn document_instance(&self) -> Option<String> {
        self.plugins
            .iter()
            .find(|plugin| matches!(plugin.contribution, PluginContribution::Document))
            .map(|plugin| plugin.plugin_instance_ref.clone())
    }

    pub(crate) fn diagnostics_instance(&self) -> Option<String> {
        self.plugins
            .iter()
            .find(|plugin| matches!(plugin.contribution, PluginContribution::SessionDiagnostics))
            .map(|plugin| plugin.plugin_instance_ref.clone())
    }

    pub(crate) fn container_instance(&self) -> Option<String> {
        self.plugins
            .iter()
            .find(|plugin| matches!(plugin.contribution, PluginContribution::Container))
            .map(|plugin| plugin.plugin_instance_ref.clone())
    }

    pub(crate) fn mcp_plugin_instances(&self) -> &BTreeMap<String, String> {
        &self.mcp_plugin_instances
    }

    pub(crate) fn extension_tool_prompt_providers(&self) -> Vec<Value> {
        self.plugins
            .iter()
            .filter_map(|plugin| plugin.tool_prompt_provider.clone())
            .collect()
    }
}

pub(crate) fn plugin_catalog_projection(settings: &Value) -> Result<Value, String> {
    let (revision, sources, _) = plugin_catalog(settings, &SkillScope::default())?;
    let mut plugins: Vec<Value> = sources
        .into_values()
        .map(|source| {
            let kind = match &source {
                PluginCatalogEntry::Skill(_) => "skill",
                PluginCatalogEntry::Loaded(source)
                    if matches!(source.contribution, PluginContribution::Skill { .. }) =>
                {
                    "skill"
                }
                PluginCatalogEntry::Loaded(source)
                    if matches!(
                        source.contribution,
                        PluginContribution::Host
                            | PluginContribution::Container
                            | PluginContribution::Document
                            | PluginContribution::SessionDiagnostics
                    ) =>
                {
                    "host"
                }
                _ if source.public().uri.ends_with("@cli")
                    || source.public().uri.ends_with("@first-party") =>
                {
                    "cli"
                }
                _ => "mcp",
            };
            let builtin = source.public().uri.ends_with("@builtin")
                || source.public().uri.ends_with("@first-party");
            let mut item =
                serde_json::to_value(source.into_public()).expect("catalog item serializes");
            item["source"] = json!(if builtin { "builtin" } else { "mounted" });
            item["category"] = json!("functional");
            item["discovery"] = json!("default");
            item["contributionKind"] = json!(kind);
            item
        })
        .collect();
    for skill in crate::local_agent_product_tools::bundled_skill_settings() {
        let id = skill["id"].as_str().expect("bundled Skill id");
        let functional = id == "achbit-documents";
        plugins.push(json!({"uri":format!("plugin://{id}@builtin"),"displayName":skill["displayName"],"shortDescription":skill["description"],
            "source":"builtin","category":if functional {"functional"} else {"reference"},"contributionKind":"skill","discovery":if functional {"default"} else {"searchOnly"},
            "activationMediaTypes":[],"enabled":true,"available":true,"reference":{"toolName":"skill.read","name":id}}));
    }
    Ok(json!({"revision":revision,"plugins":plugins}))
}

pub(crate) const SESSION_DIAGNOSTICS_URI: &str = "plugin://session-diagnostics@builtin";

pub(crate) fn plugin_allowed_for_session(uri: &str, is_child_agent: bool) -> bool {
    !is_child_agent || uri != "plugin://computer-use@builtin"
}

#[cfg(test)]
/// Catalog fixture with explicit project boundaries and no nested observation.
pub(crate) fn search_plugins(
    settings: &Value,
    project_skill_roots: &[PathBuf],
    query: &str,
    limit: usize,
    offset: usize,
    is_child_agent: bool,
) -> Result<Value, String> {
    search_scoped(
        settings,
        &SkillScope::roots(project_skill_roots),
        query,
        limit,
        offset,
        is_child_agent,
    )
}
pub(crate) fn search_scoped(
    settings: &Value,
    scope: &SkillScope,
    query: &str,
    limit: usize,
    offset: usize,
    is_child_agent: bool,
) -> Result<Value, String> {
    let (revision, sources, _) = plugin_catalog(settings, scope)?;
    let query = query.trim().to_lowercase();
    let uri_query = query.starts_with("plugin://") && !query.contains(char::is_whitespace);
    let terms = query
        .split_whitespace()
        .map(|term| (term, term.contains('_').then(|| term.replace('_', "."))))
        .collect::<Vec<_>>();
    let mut matches = Vec::new();
    for entry in sources.into_values() {
        let item = entry.public();
        if !item.enabled
            || item.uri == SESSION_DIAGNOSTICS_URI
            || !plugin_allowed_for_session(&item.uri, is_child_agent)
            || (uri_query && !item.uri.to_lowercase().contains(&query))
        {
            continue;
        }
        let source = match entry {
            PluginCatalogEntry::Skill(locator) => match skill_plugin(&locator) {
                Ok(source) => source,
                Err(_) => continue,
            },
            PluginCatalogEntry::Loaded(source) => source,
            PluginCatalogEntry::Unavailable(_) => continue,
        };
        let item = &source.public;
        if !item.available || source.manual_only() {
            continue;
        }
        if !terms.is_empty() && !uri_query {
            let searchable = format!(
                "{} {} {} {} {}",
                item.uri,
                item.display_name,
                item.short_description,
                source.capability_summary,
                source.operation_names()
            )
            .to_lowercase();
            if !terms.iter().all(|(term, alias)| {
                searchable.contains(*term)
                    || alias.as_ref().is_some_and(|name| searchable.contains(name))
            }) {
                continue;
            }
        }
        let id = item
            .uri
            .strip_prefix("plugin://")
            .and_then(|uri| uri.split_once('@'))
            .map(|(id, _)| id);
        let rank = if item.uri.eq_ignore_ascii_case(&query) {
            0
        } else if id.is_some_and(|id| id.eq_ignore_ascii_case(&query)) {
            1
        } else if !query.is_empty() && item.display_name.to_lowercase() == query {
            2
        } else {
            3
        };
        matches.push((rank, source.public));
    }
    // Keep catalog order for browsing and ties. Page only after exact matches.
    matches.sort_by_key(|(rank, _)| *rank);
    let total = matches.len();
    let plugins: Vec<_> = matches
        .into_iter()
        .skip(offset)
        .take(limit)
        .map(|(_, item)| json!({"uri":item.uri,"displayName":item.display_name,"shortDescription":item.short_description}))
        .collect();
    let end = offset.saturating_add(plugins.len());
    let next_offset = (end < total).then_some(end);
    Ok(json!({"revision":revision,"plugins":plugins,"total":total,"nextOffset":next_offset}))
}

/// Settings inspects text Skills through the same loader used for run preparation.
/// It does not activate an MCP server or a binary plugin while opening the page.
pub(crate) fn skill_settings_projection(settings: &Value) -> Result<Value, String> {
    let mut skills = crate::local_agent_product_tools::bundled_skill_settings();
    for entry in skill_catalog_entries(settings, &disabled_plugin_ids(settings)?)?.0 {
        let source = entry.into_public();
        let builtin = source.uri.ends_with("@builtin");
        skills.push(json!({
            "id": source.uri,
            "displayName": source.display_name,
            "description": source.short_description,
            "source": if builtin { "builtin" } else { "mounted" },
        }));
    }
    Ok(json!({ "skills": skills }))
}

pub(crate) fn plugin_uri_for_activation_media_type(
    settings: &Value,
    media_type: &str,
) -> Result<Option<String>, String> {
    let (_, sources, _) = plugin_catalog(settings, &SkillScope::default())?;
    for entry in sources.into_values() {
        let source = entry.public();
        if source.enabled
            && source
                .activation_media_types
                .iter()
                .any(|candidate| candidate == media_type)
        {
            // Attachment selection depends on the declared activation owner.
            // Readiness is checked by resolve_plugin_selection before preparation;
            // looking up the owner must not launch or require its executable.
            return Ok(Some(source.uri.clone()));
        }
    }
    Ok(None)
}

/// Registration inputs that may change between model requests. Do not refresh
/// Provider, permission defaults or workspace configuration as a side effect.
pub(crate) const REGISTRATION_KEYS: &[&str] = &[
    "plugins.sources",
    "plugins.disabled",
    "skills.mounts",
    "skills.autoLoad",
    "mcp.servers",
];

pub(crate) fn refresh_registration_settings(target: &mut Value, current: &Value) {
    for key in REGISTRATION_KEYS {
        match current.get(*key) {
            Some(value) => target[*key] = value.clone(),
            None => {
                target
                    .as_object_mut()
                    .expect("runtime settings object")
                    .remove(*key);
            }
        }
    }
}

pub(crate) fn same_registration_settings(left: &Value, right: &Value) -> bool {
    REGISTRATION_KEYS
        .iter()
        .all(|key| left.get(*key) == right.get(*key))
}

#[cfg(any(test, feature = "debug-control"))]
/// Admission of explicit, refreshed and inherited selections against this run's catalog.
/// Project selections resolve against the directories captured for this request.
pub(crate) fn resolve_plugin_selection(
    settings: &Value,
    project_skill_roots: &[PathBuf],
    selections: &mut Vec<PluginSelectionInput>,
    refresh: bool,
    inherited: &[PluginSelectionInput],
) -> Result<ResolvedPluginSelection, String> {
    resolve_scoped(
        settings,
        &SkillScope::roots(project_skill_roots),
        selections,
        refresh,
        inherited,
    )
}
#[cfg(any(test, feature = "debug-control"))]
pub(crate) fn resolve_scoped(
    settings: &Value,
    scope: &SkillScope,
    selections: &mut Vec<PluginSelectionInput>,
    refresh: bool,
    inherited: &[PluginSelectionInput],
) -> Result<ResolvedPluginSelection, String> {
    resolve_with_history(
        settings,
        scope,
        selections,
        refresh,
        inherited,
        &BTreeMap::new(),
    )
}

/// Only use a saved entry path to distinguish current registrations that match a legacy URI.
/// The current catalog still owns file access, availability and the resulting bindings.
pub(crate) fn resolve_with_history(
    settings: &Value,
    scope: &SkillScope,
    selections: &mut Vec<PluginSelectionInput>,
    refresh: bool,
    inherited: &[PluginSelectionInput],
    historical_paths: &BTreeMap<String, String>,
) -> Result<ResolvedPluginSelection, String> {
    if selections.is_empty() && inherited.is_empty() {
        return Ok(ResolvedPluginSelection {
            catalog_revision: "plugin-catalog:empty".into(),
            plugins: Vec::new(),
            mcp_plugin_instances: BTreeMap::new(),
            mcp_sources: Vec::new(),
        });
    }
    if refresh {
        selections.retain_mut(PluginSelectionInput::restore_mcp_uri);
    } else if selections
        .iter_mut()
        .any(|selection| !selection.restore_mcp_uri())
    {
        return Err("plugin_selection_unavailable: Previous MCP registration does not match its recorded URI.".into());
    }
    let inherited: Vec<_> = inherited
        .iter()
        .cloned()
        .filter_map(|mut selection| selection.restore_mcp_uri().then_some(selection))
        .collect();
    let needs_projects = selections
        .iter()
        .chain(&inherited)
        .any(|s| s.uri.ends_with("@project") || s.uri.ends_with("@user"));
    let empty = SkillScope::default();
    let (revision, sources, mcp_sources) =
        plugin_catalog(settings, if needs_projects { scope } else { &empty })?;
    let lookup = |uri: &str| resolve_catalog_entry(&sources, historical_paths, uri);
    if refresh {
        selections.retain(|selection| {
            lookup(&selection.uri)
                .ok()
                .flatten()
                .is_some_and(|entry| entry.public().enabled)
        });
    }
    let mut active_uris = BTreeSet::new();
    for selection in selections.iter() {
        if let Some(entry) = lookup(&selection.uri)? {
            if !active_uris.insert(entry.public().uri.as_str()) {
                return Err("plugin_selection_invalid: 插件重复选择。".into());
            }
        }
    }
    for selection in inherited {
        if let Ok(Some(entry)) = lookup(&selection.uri) {
            if entry.public().enabled && active_uris.insert(entry.public().uri.as_str()) {
                selections.push(selection);
            }
        }
    }
    let mut selection_ids = BTreeSet::new();
    let mut uris = BTreeSet::new();
    let mut plugins = Vec::new();
    let mut mcp_plugin_instances = BTreeMap::new();
    for selection in selections {
        if !valid_identifier(&selection.selection_id)
            || selection.label.trim().is_empty()
            || selection.label.len() > 160
            || !selection_ids.insert(selection.selection_id.clone())
            || !uris.insert(selection.uri.clone())
        {
            return Err("plugin_selection_invalid: 插件选择字段无效或重复。".to_string());
        }
        let entry = lookup(&selection.uri)?.cloned().ok_or_else(|| {
            format!(
                "plugin_selection_unavailable: 显式选择的插件不可用：{}",
                selection.uri
            )
        })?;
        if matches!(&entry, PluginCatalogEntry::Skill(locator) if !locator.public.enabled) {
            return Err(format!(
                "plugin_selection_disabled: 插件未启用：{}",
                selection.uri
            ));
        }
        let mut source = match entry {
            PluginCatalogEntry::Skill(locator) => {
                skill_plugin(&locator).map_err(|message| format!("skill_load_failed: {message}"))?
            }
            PluginCatalogEntry::Loaded(source) => source,
            PluginCatalogEntry::Unavailable(public) => {
                return Err(match public.error {
                    Some(error) => format!("{}: {}", error.code, error.message),
                    None => format!("plugin_selection_disabled: 插件未启用：{}", public.uri),
                });
            }
        };
        if !source.public.enabled || !source.public.available {
            return Err(format!(
                "plugin_selection_disabled: 插件未启用：{}",
                source.public.uri
            ));
        }
        // Keep the admitted spelling in this receipt. Existing Session events and explicit
        // selection checks continue to address the same current artifact.
        source.public.uri.clone_from(&selection.uri);
        source.plugin_instance_ref = crate::utils::new_runtime_ref("plugin-instance")?;
        if let PluginContribution::Mcp { plugin_uri } = &source.contribution {
            mcp_plugin_instances.insert(plugin_uri.clone(), source.plugin_instance_ref.clone());
        }
        plugins.push(source);
    }
    plugins.sort_by(|left, right| left.public.uri.cmp(&right.public.uri));
    Ok(ResolvedPluginSelection {
        catalog_revision: revision,
        plugins,
        mcp_plugin_instances,
        mcp_sources,
    })
}

fn resolve_catalog_entry<'a>(
    sources: &'a BTreeMap<String, PluginCatalogEntry>,
    historical_paths: &BTreeMap<String, String>,
    uri: &str,
) -> Result<Option<&'a PluginCatalogEntry>, String> {
    if let Some(entry) = sources.get(uri) {
        return Ok(Some(entry));
    }
    let Some((stem, ordinal)) = uri
        .strip_prefix("plugin://")
        .and_then(|uri| uri.strip_suffix("@skill"))
        .and_then(|id| id.rsplit_once('-'))
    else {
        return Ok(None);
    };
    if !ordinal.parse::<usize>().is_ok_and(|i| i > 0) {
        return Ok(None);
    }
    let mut candidates = sources
        .values()
        .filter_map(|entry| match entry {
            PluginCatalogEntry::Skill(locator) => locator
                .legacy_mount
                .as_ref()
                .filter(|mount| mount.stem == stem)
                .map(|mount| (entry, locator, mount)),
            _ => None,
        })
        .peekable();
    let Some((first, locator, mount)) = candidates.next() else {
        return Ok(None);
    };
    // Compare both sides in the same path spelling, even after the saved file is gone.
    let saved = historical_paths
        .get(uri)
        .map(|p| process_visible_path(Path::new(p)));
    if candidates.peek().is_none() {
        // A surviving sibling cannot inherit a removed entry's old ordinal.
        if let Some(saved) = saved.as_deref() {
            if saved.starts_with(process_visible_path(&mount.root))
                && saved != process_visible_path(&locator.path)
            {
                return Ok(None);
            }
        }
        return Ok(Some(first));
    }
    if let Some(saved) = saved {
        let mut exact = std::iter::once((first, locator, mount))
            .chain(candidates)
            .filter(|(_, locator, _)| process_visible_path(&locator.path) == saved);
        if let Some((entry, _, _)) = exact.next() {
            if exact.next().is_none() {
                return Ok(Some(entry));
            }
        }
    }
    Err(format!(
        "plugin_selection_ambiguous: Select the intended Skill from the current catalog: {uri}"
    ))
}

pub(crate) fn local_agent_plugin_config(
    settings: &Value,
    selection: &ResolvedPluginSelection,
) -> Result<Value, String> {
    Ok(json!({
        "permissions": crate::settings_api::permission_settings(settings),
        "selectedPlugins": selection.plugins.iter().map(|plugin| json!({
            "uri": plugin.public.uri,
            "displayName": plugin.public.display_name,
            "capabilitySummary": plugin.capability_summary,
        })).collect::<Vec<_>>(),
    }))
}

pub(crate) fn selected_plugin_snapshot(
    selection: &ResolvedPluginSelection,
    extension_generation_ref: &str,
) -> Value {
    json!({
        "catalogRevision": selection.catalog_revision,
        "plugins": selection.plugins.iter().map(|plugin| {
            let mut item = json!({
                "uri": plugin.public.uri,
                "pluginArtifactRef": plugin.plugin_artifact_ref,
                "pluginInstanceRef": plugin.plugin_instance_ref,
                "extensionGenerationRef": extension_generation_ref,
                "capabilityRefs": plugin.capability_refs,
            });
            if let (PluginContribution::Skill { .. }, Some(entry)) = (&plugin.contribution, plugin.file_entry()) {
                item["skillEntryPath"] = json!(process_visible_path(entry));
            }
            item
        }).collect::<Vec<_>>(),
    })
}

fn plugin_catalog(
    settings: &Value,
    scope: &SkillScope,
) -> Result<
    (
        String,
        BTreeMap<String, PluginCatalogEntry>,
        Vec<McpServerSource>,
    ),
    String,
> {
    let mut sources = BTreeMap::new();
    let uri = "plugin://computer-use@builtin";
    let disabled_plugins = disabled_plugin_ids(settings)?;
    let disabled = disabled_plugins.iter().any(|value| value == uri);
    // Capture the source guides as part of the plugin identity; callable declarations carry model guidance.
    #[cfg(windows)]
    let desktop = include_str!("../../../plugins/computer-use/AGENT_GUIDE.windows.md");
    #[cfg(not(windows))]
    let desktop = include_str!("../../../plugins/computer-use/AGENT_GUIDE.macos.md");
    let guide = format!(
        "{}\n{desktop}",
        include_str!("../../../plugins/computer-use/AGENT_GUIDE.md")
    );
    insert_plugin_source(
        &mut sources,
        PluginCatalogEntry::Loaded(PluginSource {
            public: PublicPluginCatalogItem {
                uri: uri.into(),
                display_name: "Computer Use".into(),
                short_description: "在任务需要界面交互或视觉确认时，查看内置浏览器页面，或通过已获准的桌面工具操作目标窗口。"
                    .into(),
                icon_ref: None,
                management: Some(json!({"key":"plugins.disabled","id":uri})),
                activation_media_types: vec![],
                enabled: !disabled,
                available: !disabled,
                error: None,
            },
            plugin_artifact_ref: crate::utils::new_runtime_ref("plugin-artifact")?,
            plugin_instance_ref: String::new(),
            capability_refs: vec!["host:computer-use".into()],
            capability_summary: "Inspect built-in browser pages or use authorized desktop accessibility controls and window screenshots for UI interaction or visual verification. 页面元素、无障碍控件、截图。".into(),
            tool_prompt_provider: None,
            contribution: PluginContribution::Host,
            implementation: json!({"host":"native","plugin":"computer-use"}),
            content: Arc::from(guide.as_bytes()),
        }),
    )?;
    let uri = "plugin://containers@builtin";
    let guide = include_str!("../../../plugins/containers/README.md");
    insert_plugin_source(
        &mut sources,
        PluginCatalogEntry::Loaded(PluginSource {
            public: PublicPluginCatalogItem {
                uri: uri.into(),
                display_name: "Containers".into(),
                short_description: "在已授权容器中运行命令，创建独立测试容器。".into(),
                icon_ref: None,
                management: Some(json!({"key":"plugins.disabled","id":uri})),
                activation_media_types: vec![],
                enabled: !disabled_plugins.iter().any(|id| id == uri),
                available: !disabled_plugins.iter().any(|id| id == uri),
                error: None,
            },
            plugin_artifact_ref: crate::utils::new_runtime_ref("plugin-artifact")?,
            plugin_instance_ref: String::new(),
            capability_refs: vec!["host:containers".into()],
            capability_summary: "Run commands in an approved Docker container or create an independent temporary test container; Kernel owns approval and cleanup.".into(),
            tool_prompt_provider: None,
            contribution: PluginContribution::Container,
            implementation: json!({"host":"native","plugin":"containers"}),
            content: Arc::from(guide.as_bytes()),
        }),
    )?;
    let uri = "plugin://documents@builtin";
    let guide = include_str!("../../../skills/achbit-documents/SKILL.md");
    insert_plugin_source(
        &mut sources,
        PluginCatalogEntry::Loaded(PluginSource {
            public: PublicPluginCatalogItem {
                uri: uri.into(),
                display_name: "Documents".into(),
                short_description:
                    "生成和渲染 HTML、PDF 或 Markdown 文档，按需使用排版模板与字体指导。".into(),
                icon_ref: None,
                management: Some(json!({"key":"plugins.disabled","id":uri})),
                activation_media_types: vec![],
                enabled: !disabled_plugins.iter().any(|id| id == uri),
                available: !disabled_plugins.iter().any(|id| id == uri),
                error: None,
            },
            plugin_artifact_ref: crate::utils::new_runtime_ref("plugin-artifact")?,
            plugin_instance_ref: String::new(),
            capability_refs: vec!["host:documents".into()],
            capability_summary: "Create and deliver new HTML, PDF or Markdown documents.".into(),
            tool_prompt_provider: None,
            contribution: PluginContribution::Document,
            implementation: json!({"host":"native","plugin":"documents"}),
            content: Arc::from(guide.as_bytes()),
        }),
    )?;
    let uri = SESSION_DIAGNOSTICS_URI;
    let description = "读取本次会话的运行摘要、上下文和推理诊断。";
    let enabled = !disabled_plugins.iter().any(|id| id == uri);
    insert_plugin_source(
        &mut sources,
        PluginCatalogEntry::Loaded(PluginSource {
            public: PublicPluginCatalogItem {
                uri: uri.into(),
                display_name: "Session Diagnostics".into(),
                short_description: description.into(),
                icon_ref: None,
                management: Some(json!({"key":"plugins.disabled","id":uri})),
                activation_media_types: vec![],
                enabled,
                available: enabled,
                error: None,
            },
            plugin_artifact_ref: crate::utils::new_runtime_ref("plugin-artifact")?,
            plugin_instance_ref: String::new(),
            capability_refs: vec!["host:session-diagnostics".into()],
            capability_summary: description.into(),
            tool_prompt_provider: None,
            contribution: PluginContribution::SessionDiagnostics,
            implementation: json!({"host":"native","plugin":"session-diagnostics"}),
            content: Arc::from(description.as_bytes()),
        }),
    )?;
    let (registered, claims) = skill_catalog_entries(settings, &disabled_plugins)?;
    for source in registered {
        insert_plugin_source(&mut sources, source)?;
    }
    for source in project_skills::discover(scope, &claims) {
        if !sources.contains_key(&source.public().uri) {
            insert_plugin_source(&mut sources, source)?;
        }
    }
    let mcp_sources = crate::local_agent_mcp::available_server_sources(settings)
        .map_err(|error| format!("{}: {}", error.code, error.message))?;
    for descriptor in mcp_sources.iter().map(|source| source.descriptor.clone()) {
        let public = PublicPluginCatalogItem {
            uri: descriptor.uri.clone(),
            display_name: descriptor.name.clone(),
            short_description: descriptor.short_description,
            icon_ref: None,
            management: Some(descriptor.management),
            activation_media_types: descriptor.activation_media_types,
            enabled: descriptor.enabled,
            available: descriptor.enabled && descriptor.error.is_none(),
            error: descriptor.error.map(|error| PluginCatalogError {
                code: error.code,
                message: error.message,
            }),
        };
        let entry = if public.available {
            PluginCatalogEntry::Loaded(PluginSource {
                public,
                plugin_artifact_ref: crate::utils::new_runtime_ref("plugin-artifact")?,
                plugin_instance_ref: String::new(),
                capability_refs: descriptor.capability_refs,
                capability_summary: descriptor.capability_summary,
                tool_prompt_provider: descriptor.tool_prompt_provider,
                contribution: PluginContribution::Mcp {
                    plugin_uri: descriptor.uri,
                },
                implementation: descriptor.implementation,
                content: descriptor.content,
            })
        } else {
            PluginCatalogEntry::Unavailable(public)
        };
        insert_plugin_source(&mut sources, entry)?;
    }
    let mut activation_owners = BTreeMap::new();
    for source in sources
        .values()
        .map(PluginCatalogEntry::public)
        .filter(|source| source.enabled)
    {
        for media_type in &source.activation_media_types {
            if let Some(previous) = activation_owners.insert(media_type, &source.uri) {
                return Err(format!(
                    "Plugin activationMediaTypes 重复：{media_type} 同时属于 {previous} 和 {}",
                    source.uri
                ));
            }
        }
    }
    Ok((
        crate::utils::new_runtime_ref("plugin-catalog")?,
        sources,
        mcp_sources,
    ))
}

fn insert_plugin_source(
    sources: &mut BTreeMap<String, PluginCatalogEntry>,
    source: PluginCatalogEntry,
) -> Result<(), String> {
    let uri = source.public().uri.clone();
    if sources.insert(uri.clone(), source).is_some() {
        return Err(format!("Plugin URI 重复：{uri}"));
    }
    Ok(())
}

fn disabled_plugin_ids(settings: &Value) -> Result<Vec<String>, String> {
    serde_json::from_str(settings["plugins.disabled"].as_str().unwrap_or("[]"))
        .map_err(|error| format!("plugin_config_invalid: {error}"))
}

#[derive(Deserialize)]
struct BundledSkill {
    name: String,
    summary: String,
    terms: String,
}

fn bundled_skills() -> &'static BTreeMap<&'static str, BundledSkill> {
    static CATALOG: std::sync::LazyLock<BTreeMap<&str, BundledSkill>> =
        std::sync::LazyLock::new(|| {
            serde_json::from_str(include_str!(
                "../../../userspace/protocol/src/bundledSkills.json"
            ))
            .expect("bundled Skill catalog")
        });
    &CATALOG
}

fn bundled_skill_entries(disabled: &[String]) -> Result<Vec<PluginCatalogEntry>, String> {
    let executable = std::env::current_exe().map_err(|error| error.to_string())?;
    let runtime = achbit_host_connection::runtime_root(
        executable
            .parent()
            .ok_or("Kernel executable has no directory")?,
    )
    .map_err(|error| error.to_string())?;
    let root = runtime.join("docs/plugins");
    Ok(bundled_skills()
        .iter()
        .map(|(&id, spec)| {
            let uri = format!("plugin://{id}@builtin");
            PluginCatalogEntry::Skill(SkillLocator {
                public: PublicPluginCatalogItem {
                    enabled: !disabled.contains(&uri),
                    management: Some(json!({"key":"plugins.disabled","id":uri})),
                    uri,
                    display_name: spec.name.clone(),
                    short_description: spec.summary.clone(),
                    icon_ref: None,
                    activation_media_types: vec![],
                    available: false,
                    error: None,
                },
                id: id.into(),
                path: root.join(id).join("SKILL.md"),
                legacy_mount: None,
            })
        })
        .collect())
}

/// A task-scoped discovery observation; addresses are data, never read grants.
/// Keep explicit registrations on their original URI even when the project names the same file.
pub(crate) fn skill_references(
    settings: &Value,
    scope: &SkillScope,
    bindings: &[(String, PathBuf)],
    encountered: &[String],
) -> Result<Vec<Value>, String> {
    let (mounted, claims) = skill_catalog_entries(settings, &disabled_plugin_ids(settings)?)?;
    let mut active = scope.clone();
    if active.focus.is_empty() {
        active.roots.truncate(1);
    } else {
        active
            .roots
            .retain(|r| active.focus.iter().any(|p| p.starts_with(r)));
    }
    let mut seen = BTreeSet::new();
    let mut refs = Vec::new();
    let wanted: HashSet<_> = encountered.iter().map(String::as_str).collect();
    let encountered = mounted.into_iter().filter_map(|item| match item {
        PluginCatalogEntry::Skill(locator)
            if locator.public.enabled
                && wanted.contains(locator.public.uri.as_str())
                && project_skills::mounted_scope(&locator.path).is_none() =>
        {
            skill_plugin(&locator)
                .ok()
                .filter(|p| !p.manual_only())
                .map(PluginCatalogEntry::Loaded)
        }
        _ => None,
    });
    for item in project_skills::discover(&active, &claims)
        .into_iter()
        .chain(encountered)
    {
        let PluginCatalogEntry::Loaded(source) = item else {
            continue;
        };
        let Some(entry) = source.file_entry() else {
            continue;
        };
        if !seen.insert(entry.to_owned()) {
            continue;
        }
        let mut item = json!({"uri":source.public.uri,"displayName":source.public.display_name,"shortDescription":source.public.short_description});
        if let Some((id, root)) = bindings
            .iter()
            .filter(|(_, p)| entry.starts_with(p))
            .max_by_key(|(_, p)| p.components().count())
        {
            item["workspaceId"] = json!(id);
            item["path"] = json!(entry
                .strip_prefix(root)
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/"));
        }
        refs.push(item);
    }
    Ok(refs)
}

#[derive(Default)]
struct MountClaims {
    entries: BTreeMap<PathBuf, String>,
    disabled: Vec<PathBuf>,
}

impl MountClaims {
    fn disabled(&self, entry: &Path) -> bool {
        self.disabled.iter().any(|root| entry.starts_with(root))
    }
}

fn skill_catalog_entries(
    settings: &Value,
    disabled: &[String],
) -> Result<(Vec<PluginCatalogEntry>, MountClaims), String> {
    let encoded = settings
        .get("skills.mounts")
        .and_then(Value::as_str)
        .unwrap_or("[]");
    let mounts: Vec<SkillMountSetting> = serde_json::from_str(encoded)
        .map_err(|error| format!("解析 skills.mounts 失败：{error}"))?;
    let mut claims = MountClaims::default();
    let mut files = Vec::new();
    let mut entries = bundled_skill_entries(disabled)?;
    for mount in mounts {
        let mut public = PublicPluginCatalogItem {
            uri: format!("plugin://{}@skill-mount", plugin_slug(&mount.id)),
            display_name: Path::new(&mount.path)
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_else(|| mount.id.clone()),
            short_description: "任务方法与指导资料。".into(),
            icon_ref: None,
            management: Some(json!({"key":"skills.mounts","id":mount.id,"path":mount.path})),
            activation_media_types: Vec::new(),
            enabled: mount.enabled,
            available: false,
            error: None,
        };
        if !mount.enabled {
            if !mount.path.trim().is_empty() {
                if let Ok(path) = fs::canonicalize(mount.path.trim()) {
                    claims.disabled.push(path);
                }
            }
            entries.push(PluginCatalogEntry::Unavailable(public));
            continue;
        }
        let loaded = (|| {
            public.activation_media_types =
                normalize_activation_media_types(&mount.activation_media_types)?;
            if mount.path.trim().is_empty() {
                return Err(format!("Skill 挂载 {} 的路径不能为空。", mount.id));
            }
            let root = fs::canonicalize(mount.path.trim())
                .map_err(|error| format!("Skill 挂载 {} 不可用：{error}", mount.path))?;
            let mut mounted_files = Vec::new();
            collect_skill_files(&root, &mut mounted_files)?;
            Ok((root, mounted_files))
        })();
        match loaded {
            Ok((root, mounted_files)) => {
                for path in mounted_files {
                    files.push((
                        path,
                        mount.id.clone(),
                        root.clone(),
                        mount.path.clone(),
                        public.activation_media_types.clone(),
                    ));
                }
            }
            Err(message) => {
                public.error = Some(PluginCatalogError {
                    code: "skill_mount_unavailable",
                    message,
                });
                entries.push(PluginCatalogEntry::Unavailable(public));
            }
        }
    }
    for (path, mount_id, root, registration_path, activation_media_types) in files {
        let relative = path
            .strip_prefix(&root)
            .expect("Skill belongs to its mount");
        let relative = if relative.as_os_str().is_empty() {
            Path::new("SKILL.md")
        } else {
            relative
        };
        use sha2::{Digest, Sha256};
        let identity = serde_json::to_vec(&(
            &mount_id,
            relative
                .components()
                .map(|part| part.as_os_str().to_string_lossy())
                .collect::<Vec<_>>(),
        ))
        .expect("Skill identity serializes");
        let id = format!("mount.{:x}", Sha256::digest(identity));
        let leaf = path
            .parent()
            .and_then(Path::file_name)
            .and_then(|name| name.to_str())
            .unwrap_or("skill");
        // Trim exactly as the full former URI did, including punctuation in the leaf.
        let old_id = plugin_slug(&format!("{mount_id}-{leaf}-1"));
        let legacy_mount = old_id.strip_suffix("-1").map(|stem| LegacySkillMount {
            stem: stem.to_owned(),
            root,
        });
        claims
            .entries
            .entry(path.clone())
            .or_insert_with(|| format!("plugin://{id}@skill"));
        entries.push(PluginCatalogEntry::Skill(SkillLocator {
            public: PublicPluginCatalogItem {
                uri: format!("plugin://{id}@skill"),
                display_name: skill_metadata(&path, "").0,
                short_description: format!("Skill file {}", path.display()),
                icon_ref: None,
                management: Some(
                    json!({"key":"skills.mounts","id":mount_id,"path":registration_path}),
                ),
                activation_media_types,
                enabled: true,
                available: false,
                error: None,
            },
            id,
            path,
            legacy_mount,
        }));
    }
    Ok((entries, claims))
}

fn project_skill_source(
    path: &Path,
    slug: &str,
    name: &str,
    description: &str,
    scope: SkillReadScope,
) -> Result<PluginSource, String> {
    let id = format!("{PROJECT_SKILL_SCOPE}-{slug}");
    Ok(PluginSource {
        public: PublicPluginCatalogItem {
            uri: format!("plugin://{slug}@{PROJECT_SKILL_SCOPE}"),
            display_name: truncate_utf8(name, 160),
            short_description: truncate_utf8(description, 240),
            icon_ref: None,
            management: None,
            activation_media_types: Vec::new(),
            enabled: true,
            available: true,
            error: None,
        },
        plugin_artifact_ref: crate::utils::new_runtime_ref("plugin-artifact")?,
        plugin_instance_ref: String::new(),
        capability_refs: vec![format!("skill:{id}")],
        capability_summary: truncate_utf8(description, 240),
        tool_prompt_provider: None,
        contribution: PluginContribution::Skill {
            project_read: Some(scope),
            manual_only: false,
        },
        implementation: json!({"id": id, "path": path}),
        content: Arc::from([]),
    })
}

fn skill_plugin(locator: &SkillLocator) -> Result<PluginSource, String> {
    let path = &locator.path;
    let project_read = project_skills::mounted_scope(path);
    let file = if project_read.is_some() {
        project_skills::open_entry(path)
    } else {
        fs::File::open(path)
    };
    let instructions = file
        .and_then(project_skills::read_entry)
        .map_err(|error| format!("读取 Skill {} 失败：{error}", path.display()))?;
    let declared = achbit_host_connection::plugin_artifact::skill_frontmatter(&instructions)?
        .unwrap_or_default();
    let manual_only = declared.manual_only;
    let (name, description) =
        achbit_host_connection::plugin_artifact::skill_labels(path, &instructions, declared);
    let display_name = truncate_utf8(&name, 160);
    let short_description = truncate_utf8(&description, 240);
    let capability_summary = if locator.public.uri.ends_with("@builtin") {
        bundled_skills()
            .get(locator.id.as_str())
            .map(|s| format!("{short_description} {}", s.terms))
            .unwrap_or_else(|| short_description.clone())
    } else {
        short_description.clone()
    };
    path.to_str()
        .ok_or_else(|| format!("Skill 路径不是 UTF-8：{}", path.display()))?;
    let plugin_artifact_ref = crate::utils::new_runtime_ref("plugin-artifact")?;
    Ok(PluginSource {
        public: PublicPluginCatalogItem {
            display_name,
            short_description,
            available: true,
            ..locator.public.clone()
        },
        plugin_artifact_ref,
        plugin_instance_ref: String::new(),
        capability_refs: vec![format!("skill:{}", locator.id)],
        capability_summary,
        tool_prompt_provider: None,
        contribution: PluginContribution::Skill {
            project_read,
            manual_only,
        },
        implementation: json!({"id": locator.id, "path": path}),
        content: Arc::from([]),
    })
}

fn normalize_activation_media_types(values: &[String]) -> Result<Vec<String>, String> {
    let mut normalized = BTreeSet::new();
    for value in values {
        let candidate = value.trim().to_ascii_lowercase();
        let valid = candidate.len() <= 128
            && candidate.split_once('/').is_some_and(|(kind, subtype)| {
                !kind.is_empty()
                    && !subtype.is_empty()
                    && kind.chars().chain(subtype.chars()).all(|character| {
                        character.is_ascii_alphanumeric()
                            || matches!(
                                character,
                                '!' | '#' | '$' | '&' | '^' | '_' | '.' | '+' | '-'
                            )
                    })
            });
        if !valid {
            return Err(format!("Skill activationMediaTypes 无效：{value}"));
        }
        normalized.insert(candidate);
    }
    Ok(normalized.into_iter().collect())
}

/// The registration owns its folder; individual entries use the same discovery rules as selection.
pub(crate) fn inspect_skill_mount(source: &Value) -> Result<Value, String> {
    let path = Path::new(source["path"].as_str().ok_or("Skill mount path missing")?);
    let mut files = Vec::new();
    collect_skill_files(path, &mut files)?;
    if files.len() == 1 && files[0].parent() == Some(path) {
        return achbit_host_connection::plugin_artifact::inspect_plugin(
            files[0].to_str().ok_or("Skill path is not UTF-8")?,
        );
    }
    let entries: Vec<_> = files
        .iter()
        .map(|file| {
            let inspected = file
                .to_str()
                .ok_or_else(|| "Skill path is not UTF-8".to_string())
                .and_then(achbit_host_connection::plugin_artifact::inspect_plugin);
            inspected.unwrap_or_else(|error| json!({"path":file,"error":error}))
        })
        .collect();
    let mut result = json!({"kind":"guidance","id":source["id"],"path":path,"name":path.file_name().and_then(|n| n.to_str()).unwrap_or("Skill collection"),
        "description":"Skill collection","entries":entries});
    if !entries.is_empty() && entries.iter().all(|entry| entry.get("error").is_some()) {
        result["error"] = json!(entries
            .iter()
            .filter_map(|entry| entry["error"].as_str())
            .collect::<Vec<_>>()
            .join("; "));
    }
    Ok(result)
}

fn collect_skill_files(path: &Path, output: &mut Vec<PathBuf>) -> Result<(), String> {
    if path.is_file() {
        if path.file_name().and_then(|name| name.to_str()) == Some("SKILL.md") {
            output.push(path.to_path_buf());
        }
        return Ok(());
    }
    let direct = path.join("SKILL.md");
    if fs::symlink_metadata(&direct).is_ok_and(|meta| meta.is_file()) {
        output.push(direct);
    }
    let mut entries = fs::read_dir(path)
        .map_err(|error| format!("扫描 Skill 目录 {} 失败：{error}", path.display()))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| format!("扫描 Skill 目录 {} 失败：{error}", path.display()))?;
    entries.sort_by_key(|entry| entry.file_name());
    for entry in entries {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        let file_type = entry
            .file_type()
            .map_err(|error| format!("读取 Skill 条目 {} 失败：{error}", entry.path().display()))?;
        if file_type.is_dir()
            && !file_type.is_symlink()
            && !name.starts_with('.')
            && !matches!(name.as_ref(), "node_modules" | "target")
        {
            collect_skill_files(&entry.path(), output)?;
        }
    }
    Ok(())
}

fn project_skill_slug(name: &str) -> String {
    // Any ASCII name that earlier scans already turned into a URI keeps that URI, including
    // punctuation that collapsed to a separator.
    if name.is_ascii()
        && name
            .chars()
            .any(|character| character.is_ascii_alphanumeric())
    {
        return plugin_slug(name);
    }
    // Legacy ASCII slugs are lowercase, so the literal U reserves a disjoint namespace
    // without taking any existing name. Encode the declared UTF-8, not its path or body.
    use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
    format!("localized-U{}", URL_SAFE_NO_PAD.encode(name))
}

fn plugin_slug(value: &str) -> String {
    let slug = value
        .chars()
        .map(|character| {
            if character.is_ascii_alphanumeric() || matches!(character, '.' | '-' | '_') {
                character.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect::<String>();
    let trimmed = slug.trim_matches('-');
    if trimmed.is_empty() {
        "plugin".to_string()
    } else {
        trimmed.to_string()
    }
}

fn truncate_utf8(value: &str, max_bytes: usize) -> String {
    if value.len() <= max_bytes {
        return value.to_string();
    }
    let mut end = max_bytes;
    while !value.is_char_boundary(end) {
        end -= 1;
    }
    value[..end].to_string()
}

fn valid_identifier(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && value.trim() == value
        && !value.chars().any(char::is_control)
}

const fn enabled_by_default() -> bool {
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn capability_search_reads_cli_tools_and_mcp_descriptions_without_starting_programs() {
        struct Directory(PathBuf);
        impl Drop for Directory {
            fn drop(&mut self) {
                let _ = fs::remove_dir_all(&self.0);
            }
        }
        let directory = Directory(std::env::temp_dir().join(format!(
            "achbit-discovery-{}-{}",
            std::process::id(),
            crate::now_millis()
        )));
        fs::create_dir(&directory.0).unwrap();
        let marker = directory.0.join("started");
        let entry = directory.0.join("main.py");
        fs::write(
            &entry,
            format!("from pathlib import Path\nPath({:?}).touch()\n", marker),
        )
        .unwrap();
        fs::write(
            directory.0.join("achbit-tool.json"),
            serde_json::to_vec(&json!({
                "id":"warehouse", "name":"Warehouse bridge", "description":"Work with stock records.",
                "command":"python3", "entry":"main.py", "tools":[{
                    "name":"list_inventory", "description":"Read warehouse stock counts.",
                    "inputSchema":{"type":"object"}
                }]
            }))
            .unwrap(),
        )
        .unwrap();
        let settings = json!({
            "plugins.sources":serde_json::to_string(&json!([{
                "id":"warehouse", "path":directory.0
            }])).unwrap(),
            "mcp.servers":serde_json::to_string(&json!([{
                "id":"lab", "name":"Lab bridge", "description":"Inspect thermometers and read ambient temperature.",
                "command":"python3", "args":entry
            }])).unwrap()
        });
        for (query, uri) in [
            ("LIST_INVENTORY", "plugin://warehouse@cli"),
            ("warehouse.list_inventory", "plugin://warehouse@cli"),
            ("stock counts", "plugin://warehouse@cli"),
            ("ambient temperature", "plugin://lab@mcp"),
        ] {
            let found = search_plugins(&settings, &[], query, 20, 0, false).unwrap();
            assert_eq!(found["total"], 1, "{query}");
            assert_eq!(found["plugins"][0]["uri"], uri);
            assert_eq!(found["plugins"][0].as_object().unwrap().len(), 3);
            assert!(found["plugins"][0]["displayName"].is_string());
            assert!(found["plugins"][0]["shortDescription"].is_string());
        }
        let missing = search_plugins(&settings, &[], "stock ambient", 20, 0, false).unwrap();
        assert_eq!(
            missing["total"], 0,
            "all keywords must match the same plugin"
        );
        assert_eq!(missing["plugins"], json!([]));
        assert!(missing["nextOffset"].is_null());
        assert!(
            !marker.exists(),
            "discovery must not execute a plugin entrypoint"
        );
    }

    #[test]
    fn catalog_browsing_can_continue_until_all_results_are_read() {
        let settings = json!({});
        let all = search_plugins(&settings, &[], "", usize::MAX, 0, false).unwrap();
        let expected = all["plugins"].as_array().unwrap();
        assert!(expected.len() > 2);
        let mut seen = Vec::new();
        let mut offset = 0;
        loop {
            let page = search_plugins(&settings, &[], "", 2, offset, false).unwrap();
            assert_eq!(page["total"], all["total"]);
            let plugins = page["plugins"].as_array().unwrap();
            assert!(!plugins.is_empty());
            seen.extend(plugins.iter().cloned());
            let Some(next) = page["nextOffset"].as_u64() else {
                break;
            };
            assert_eq!(next as usize, offset + plugins.len());
            offset = next as usize;
        }
        assert_eq!(&seen, expected);
        let exhausted = search_plugins(&settings, &[], "", 2, expected.len(), false).unwrap();
        assert_eq!(exhausted["plugins"], json!([]));
        assert!(exhausted["nextOffset"].is_null());
    }

    #[test]
    fn diagnostics_is_a_user_selected_component_outside_agent_discovery() {
        let settings = json!({});
        let catalog = plugin_catalog_projection(&settings).unwrap();
        assert!(catalog["plugins"]
            .as_array()
            .unwrap()
            .iter()
            .any(|p| p["uri"] == SESSION_DIAGNOSTICS_URI && p["available"] == true));
        let browse = search_plugins(&settings, &[], "", usize::MAX, 0, false).unwrap();
        assert!(!browse["plugins"]
            .as_array()
            .unwrap()
            .iter()
            .any(|p| p["uri"] == SESSION_DIAGNOSTICS_URI));
        let mut selections = vec![PluginSelectionInput {
            selection_id: "user:selection".into(),
            previous_mcp_registration: None,
            uri: SESSION_DIAGNOSTICS_URI.into(),
            label: "Diagnostics".into(),
        }];
        assert!(
            resolve_plugin_selection(&settings, &[], &mut selections, false, &[])
                .unwrap()
                .diagnostics_instance()
                .is_some()
        );
    }

    #[test]
    fn scoped_lookup_matches_operations_and_ranks_exact_ids_before_paging() {
        let documents = "plugin://documents@builtin";
        for query in [
            "documents markdown render",
            "document.render",
            "document_render",
            "渲染 Markdown",
            "Markdown render",
            documents,
        ] {
            let page = search_plugins(&json!({}), &[], query, 1, 0, false).unwrap();
            assert_eq!(page["plugins"][0]["uri"], documents, "{query}");
            assert_eq!(page["plugins"][0].as_object().unwrap().len(), 3);
        }
        // Supply a deterministic exact-id match even without packaged sidecars.
        let settings = json!({"mcp.servers":json!([{
            "id":"render", "name":"Demo renderer", "description":"Show an example.",
            "command":"python3", "args":"example.py"
        }]).to_string()});
        let exact = search_plugins(&settings, &[], "render", 1, 0, false).unwrap();
        assert_eq!(exact["plugins"][0]["uri"], "plugin://render@mcp");
        let more = search_plugins(&settings, &[], "render", 1, 1, false).unwrap();
        assert_eq!(more["plugins"][0]["uri"], documents);
        let disabled = json!({"plugins.disabled":json!([documents]).to_string()});
        for query in ["document.render", "documents markdown render", documents] {
            assert_eq!(
                search_plugins(&disabled, &[], query, 20, 0, false).unwrap()["total"],
                0
            );
        }
    }

    #[test]
    fn computer_discovery_describes_when_to_select_it_and_retains_capability_keywords() {
        let found = search_plugins(
            &json!({}),
            &[],
            "browser desktop accessibility screenshot",
            20,
            0,
            false,
        )
        .unwrap();
        let item = found["plugins"]
            .as_array()
            .unwrap()
            .iter()
            .find(|item| item["uri"] == "plugin://computer-use@builtin")
            .unwrap();
        assert!(item["shortDescription"]
            .as_str()
            .unwrap()
            .contains("需要界面交互或视觉确认"));
    }

    #[test]
    fn computer_plugin_has_selected_identity_and_honors_disabled_setting() {
        let catalog = plugin_catalog_projection(&json!({})).unwrap();
        for uri in [
            "plugin://computer-use@builtin",
            "plugin://containers@builtin",
            "plugin://documents@builtin",
        ] {
            let item = catalog["plugins"]
                .as_array()
                .unwrap()
                .iter()
                .find(|plugin| plugin["uri"] == uri)
                .unwrap();
            assert_eq!(item["contributionKind"], "host", "{uri}");
            assert_eq!(item["source"], "builtin", "{uri}");
        }
        let mut selections = vec![PluginSelectionInput {
            selection_id: "selection:computer".into(),
            previous_mcp_registration: None,
            uri: "plugin://computer-use@builtin".into(),
            label: "Computer Use".into(),
        }];
        let selected =
            resolve_plugin_selection(&json!({}), &[], &mut selections, false, &[]).unwrap();
        assert!(selected.computer_use_instance().is_some());
        assert!(selected
            .mcp_sources
            .iter()
            .all(|source| source.descriptor.uri != "plugin://computer-use@builtin"));
        assert!(resolve_plugin_selection(
            &json!({"plugins.disabled":"[\"plugin://computer-use@builtin\"]"}),
            &[],
            &mut selections,
            false,
            &[]
        )
        .is_err());
        let disabled = json!({"plugins.disabled":"[\"plugin://computer-use@builtin\"]"});
        let found = search_plugins(
            &disabled,
            &[],
            "plugin://computer-use@builtin",
            20,
            0,
            false,
        )
        .unwrap();
        assert_eq!(found["total"], 0);
        assert_eq!(found["plugins"], json!([]));
        assert!(found["nextOffset"].is_null());
        let catalog = plugin_catalog_projection(&disabled).unwrap();
        let item = catalog["plugins"]
            .as_array()
            .unwrap()
            .iter()
            .find(|plugin| plugin["uri"] == "plugin://computer-use@builtin")
            .unwrap();
        assert_eq!(item["enabled"], false);
        assert!(
            resolve_plugin_selection(&json!({}), &[], &mut vec![], false, &[])
                .unwrap()
                .computer_use_instance()
                .is_none()
        );
    }

    #[test]
    fn live_registration_refresh_keeps_provider_environment_and_permission_defaults_frozen() {
        let mut frozen = json!({"plugins.sources":"[]", "agent.systemPrompt":"original", "agent.permissions.shell":"ask", "mcp.servers":"[]"});
        let current = json!({"plugins.sources":"[{\"id\":\"new\"}]", "agent.systemPrompt":"changed", "agent.permissions.shell":"allow", "skills.mounts":"[]"});
        let original = frozen.clone();
        refresh_registration_settings(&mut frozen, &current);
        assert_eq!(frozen["plugins.sources"], current["plugins.sources"]);
        assert_eq!(frozen["agent.systemPrompt"], original["agent.systemPrompt"]);
        assert_eq!(
            frozen["agent.permissions.shell"],
            original["agent.permissions.shell"]
        );
        assert!(frozen.get("mcp.servers").is_none());
        assert!(!same_registration_settings(&original, &frozen));
        assert!(same_registration_settings(&frozen, &current));
    }

    #[test]
    fn inherited_plugins_use_current_registration_and_keep_explicit_selection_errors() {
        let selection = |id: &str, uri: &str| PluginSelectionInput {
            selection_id: id.into(),
            previous_mcp_registration: None,
            uri: uri.into(),
            label: uri.into(),
        };
        let computer = "plugin://computer-use@builtin";
        let documents = "plugin://documents@builtin";
        let containers = "plugin://containers@builtin";
        let inherited = vec![
            selection("old:computer", computer),
            selection("old:documents", documents),
            selection("old:removed", "plugin://removed@local"),
        ];
        let settings = json!({"plugins.disabled": format!("[\"{documents}\"]")});
        let mut explicit = vec![
            selection("new:computer", computer),
            selection("new:containers", containers),
        ];
        let selected =
            resolve_plugin_selection(&settings, &[], &mut explicit, false, &inherited).unwrap();
        assert_eq!(explicit.len(), 2);
        assert_eq!(explicit[0].selection_id, "new:computer");
        assert_eq!(
            selected
                .plugins
                .iter()
                .map(|plugin| plugin.public.uri.as_str())
                .collect::<Vec<_>>(),
            vec![computer, containers]
        );
        let next =
            resolve_plugin_selection(&settings, &[], &mut vec![], false, &inherited).unwrap();
        assert_eq!(next.plugins.len(), 1);
        assert_ne!(
            selected.computer_use_instance(),
            next.computer_use_instance(),
            "inheriting activation must prepare a new plugin instance"
        );
        assert!(resolve_plugin_selection(
            &settings,
            &[],
            &mut vec![selection("new:disabled", documents)],
            false,
            &inherited
        )
        .unwrap_err()
        .starts_with("plugin_selection_disabled:"));
        assert!(resolve_plugin_selection(
            &settings,
            &[],
            &mut vec![selection("new:missing", "plugin://removed@local")],
            false,
            &inherited
        )
        .unwrap_err()
        .starts_with("plugin_selection_unavailable:"));
    }

    #[test]
    fn empty_selection_does_not_load_the_plugin_catalog() {
        let selected = resolve_plugin_selection(
            &json!({"skills.mounts":"not JSON", "mcp.servers":"not JSON"}),
            &[],
            &mut vec![],
            false,
            &[],
        )
        .unwrap();
        assert!(selected.plugins.is_empty());
        assert!(selected.mcp_plugin_instances.is_empty());
        assert!(selected.extension_tool_prompt_providers().is_empty());
    }

    #[test]
    fn bundled_skill_catalog_uses_published_files_and_respects_individual_switches() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../skills");
        let disabled = "plugin://achbit-backend-design@builtin";
        let entries = bundled_skill_entries(&[disabled.to_owned()]).unwrap();
        assert_eq!(entries.len(), 4);
        for entry in entries {
            let PluginCatalogEntry::Skill(mut locator) = entry else {
                panic!("expected Skill")
            };
            let uri = locator.public.uri.clone();
            assert_eq!(locator.public.enabled, uri != disabled);
            assert_eq!(locator.public.management.as_ref().unwrap()["id"], uri);
            locator.path = root.join(&locator.id).join("SKILL.md");
            let loaded = skill_plugin(&locator).unwrap();
            assert_eq!(loaded.public.display_name, locator.public.display_name);
            assert_eq!(loaded.file_entry(), Some(locator.path.as_path()));
            match locator.id.as_str() {
                "achbit-frontend-design" => {
                    assert!(loaded.capability_summary.contains("tooltip toast"))
                }
                "achbit-backend-design" => {
                    assert!(loaded.capability_summary.contains("singleflight"))
                }
                "achbit-code-simplification" => assert!(loaded.capability_summary.contains("冗余")),
                "achbit-skill-creator" => assert!(locator
                    .path
                    .parent()
                    .unwrap()
                    .join("references/templates.md")
                    .is_file()),
                other => panic!("unexpected {other}"),
            }
        }
    }

    #[test]
    fn unavailable_plugins_preserve_their_errors_without_blocking_selected_skills() {
        struct TestDirectory(PathBuf);
        impl Drop for TestDirectory {
            fn drop(&mut self) {
                let _ = fs::remove_dir_all(&self.0);
            }
        }
        let root = std::env::temp_dir().join(format!(
            "achbit-plugin-test-{}-{}",
            std::process::id(),
            crate::now_millis()
        ));
        fs::create_dir(&root).unwrap();
        let directory = TestDirectory(root);
        fs::create_dir(directory.0.join("good")).unwrap();
        fs::create_dir(directory.0.join("metadata")).unwrap();
        fs::create_dir(directory.0.join("bad")).unwrap();
        fs::write(
            directory.0.join("metadata/SKILL.md"),
            "---\nname: metadata-skill\ndescription: Use the declared capability.\n---\n# A different heading\nRead the full guidance unchanged.",
        )
        .unwrap();
        fs::write(
            directory.0.join("good/SKILL.md"),
            "# Good Skill\nRead the selected document.",
        )
        .unwrap();
        let unreadable = directory.0.join("bad/SKILL.md");
        fs::write(&unreadable, [0xff]).unwrap();
        let original_error = fs::read_to_string(&unreadable).unwrap_err().to_string();
        let settings = json!({
            "skills.mounts": serde_json::to_string(&json!([
                {"id":"fixtures", "path":directory.0, "enabled":true},
                {"id":"missing", "path":directory.0.join("missing"), "enabled":true},
                {"id":"disabled", "path":directory.0.join("disabled"), "enabled":false}
            ])).unwrap(),
            "mcp.servers": serde_json::to_string(&json!([
                {"id":"broken", "name":"Broken MCP", "command":"", "enabled":true}
            ])).unwrap(),
        });
        let catalog = plugin_catalog_projection(&settings).unwrap();
        let plugins = catalog["plugins"].as_array().unwrap();
        let good = plugins
            .iter()
            .find(|plugin| plugin["displayName"] == "good")
            .unwrap();
        assert_eq!(good["available"], true);
        let found = search_plugins(&settings, &[], "good", 10, 0, false).unwrap();
        assert_eq!(
            search_plugins(&settings, &[], "selected document", 10, 0, false).unwrap()["total"],
            0
        );
        assert_eq!(found["total"], 1);
        for key in ["uri", "displayName", "shortDescription"] {
            assert_eq!(found["plugins"][0][key], good[key]);
        }
        assert_eq!(found["plugins"][0].as_object().unwrap().len(), 3);
        let selection = |plugin: &Value| PluginSelectionInput {
            selection_id: "selection:test".into(),
            previous_mcp_registration: None,
            uri: plugin["uri"].as_str().unwrap().into(),
            label: plugin["displayName"].as_str().unwrap().into(),
        };
        for (
            directory_name,
            expected_name,
            expected_description,
            catalog_name,
            catalog_description,
        ) in [
            (
                "good",
                "Good Skill",
                "Read the selected document.",
                "good",
                "提供任务方法与指导资料。",
            ),
            (
                "metadata",
                "metadata-skill",
                "Use the declared capability.",
                "metadata-skill",
                "Use the declared capability.",
            ),
        ] {
            let path = directory.0.join(directory_name).join("SKILL.md");
            let inspected =
                achbit_host_connection::plugin_artifact::inspect_plugin(path.to_str().unwrap())
                    .unwrap();
            assert_eq!(inspected["id"], expected_name);
            assert_eq!(inspected["name"], expected_name);
            assert_eq!(inspected["description"], expected_description);
            let listed = plugins
                .iter()
                .find(|plugin| plugin["displayName"] == catalog_name)
                .unwrap();
            assert_eq!(listed["shortDescription"], catalog_description);
            let found = search_plugins(&settings, &[], catalog_name, 10, 0, false).unwrap();
            assert_eq!(found["total"], 1);
            assert_eq!(found["plugins"][0]["uri"], listed["uri"]);
            assert_eq!(found["plugins"][0]["shortDescription"], catalog_description);
            let selected =
                resolve_plugin_selection(&settings, &[], &mut vec![selection(listed)], false, &[])
                    .unwrap();
            let config = local_agent_plugin_config(&settings, &selected).unwrap();
            assert_eq!(config["selectedPlugins"][0]["displayName"], catalog_name);
            assert_eq!(
                config["selectedPlugins"][0]["capabilitySummary"],
                catalog_description
            );
        }
        let selected =
            resolve_plugin_selection(&settings, &[], &mut vec![selection(good)], false, &[])
                .unwrap();
        assert_eq!(selected.plugins.len(), 1);
        assert_eq!(selected.plugins[0].public.uri, good["uri"]);

        let bad = plugins
            .iter()
            .find(|plugin| {
                plugin["displayName"] == "bad" && plugin["error"]["code"] == "skill_load_failed"
            })
            .unwrap();
        assert_eq!(bad["available"], false);
        assert!(bad["error"]["message"]
            .as_str()
            .unwrap()
            .contains(&original_error));
        let found =
            search_plugins(&settings, &[], bad["uri"].as_str().unwrap(), 10, 0, false).unwrap();
        assert_eq!(found["total"], 0);
        assert_eq!(found["plugins"], json!([]));
        assert!(found["nextOffset"].is_null());
        let rejected =
            resolve_plugin_selection(&settings, &[], &mut vec![selection(bad)], false, &[])
                .unwrap_err();
        assert!(rejected.contains(&original_error));

        fs::write(&unreadable, "# Repaired Skill\nAn unrelated skill changed.").unwrap();
        let selected_after_unrelated_change =
            resolve_plugin_selection(&settings, &[], &mut vec![selection(good)], false, &[])
                .unwrap();
        assert_eq!(
            selected_after_unrelated_change.plugins[0].capability_summary,
            selected.plugins[0].capability_summary
        );

        let revised_instructions = format!(
            "# Good Skill\n{}\nRead the newly selected document.",
            "Preserve the selected document and verify the result.\n".repeat(100)
        );
        fs::write(directory.0.join("good/SKILL.md"), &revised_instructions).unwrap();
        let selected_after_content_change =
            resolve_plugin_selection(&settings, &[], &mut vec![selection(good)], false, &[])
                .unwrap();
        assert_eq!(
            selected_after_content_change.plugins[0].capability_summary,
            selected.plugins[0].capability_summary
        );
        assert_eq!(
            fs::read_to_string(directory.0.join("good/SKILL.md")).unwrap(),
            revised_instructions
        );
        assert!(plugins
            .iter()
            .any(|plugin| plugin["error"]["code"] == "skill_mount_unavailable"));
        let disabled = plugins
            .iter()
            .find(|plugin| plugin["enabled"] == false)
            .unwrap();
        assert_eq!(disabled["available"], false);
        assert!(disabled.get("error").is_none());
        assert!(resolve_plugin_selection(
            &settings,
            &[],
            &mut vec![selection(disabled)],
            false,
            &[]
        )
        .unwrap_err()
        .starts_with("plugin_selection_disabled:"));

        let broken_mcp = plugins
            .iter()
            .find(|plugin| plugin["uri"] == "plugin://broken@mcp")
            .unwrap();
        assert_eq!(broken_mcp["available"], false);
        assert_eq!(broken_mcp["error"]["code"], "mcp_server_command_missing");
        let selected_mcp =
            BTreeMap::from([("plugin://broken@mcp".into(), "plugin-instance:test".into())]);
        match crate::local_agent_mcp::McpRuntime::from_selected_sources(
            &crate::local_agent_mcp::available_server_sources(&settings).unwrap(),
            &selected_mcp,
            None,
        ) {
            Err(error) => assert_eq!(error.code, "mcp_server_command_missing"),
            Ok(_) => panic!("selected invalid MCP server must fail before process startup"),
        }
    }

    fn write_skill(path: &Path, name: &str, description: &str) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(
            path,
            format!("---\nname: {name}\ndescription: {description}\n---\n\n# {name}\n\nBody.\n"),
        )
        .unwrap();
    }

    #[test]
    fn project_skills_follow_the_bound_workspace_and_its_directory_precedence() {
        struct Directory(PathBuf);
        impl Drop for Directory {
            fn drop(&mut self) {
                let _ = fs::remove_dir_all(&self.0);
            }
        }
        let directory = Directory(std::env::temp_dir().join(format!(
            "achbit-project-skills-{}-{}",
            std::process::id(),
            crate::now_millis()
        )));
        fs::create_dir_all(&directory.0).unwrap();
        let workspace = directory.0.canonicalize().unwrap().join("workspace");
        let project = workspace.join("project");
        let other = directory.0.canonicalize().unwrap().join("other");
        // A shared cross-tool directory above the bound project still applies.
        write_skill(
            &workspace.join(".agents/skills/from-workspace/SKILL.md"),
            "from-workspace",
            "Shared guidance for every project below this directory.",
        );
        // Within one directory the product directory wins over the shared one.
        write_skill(
            &workspace.join(".agents/skills/override/SKILL.md"),
            "override",
            "Shared variant.",
        );
        write_skill(
            &workspace.join(".achbit/skills/override/SKILL.md"),
            "override",
            "Product variant.",
        );
        // A nearer directory wins over every ancestor.
        write_skill(
            &project.join(".agents/skills/override/SKILL.md"),
            "override",
            "Nearest variant.",
        );
        // A flat Markdown file is a Skill too.
        write_skill(
            &project.join(".achbit/skills/flat.md"),
            "flat",
            "Flat file guidance.",
        );
        // Noise stays out: hidden directories, dependency trees and files without frontmatter.
        write_skill(
            &project.join(".agents/skills/.hidden/SKILL.md"),
            "hidden",
            "Hidden guidance.",
        );
        write_skill(
            &project.join(".agents/skills/node_modules/SKILL.md"),
            "dependencies",
            "Dependency guidance.",
        );
        fs::create_dir_all(project.join(".agents/skills/no-description")).unwrap();
        fs::write(
            project.join(".agents/skills/no-description/SKILL.md"),
            "---\nname: no-description\n---\n\n# Missing description\n",
        )
        .unwrap();
        write_skill(
            &other.join(".agents/skills/override/SKILL.md"),
            "override",
            "Other workspace variant.",
        );

        let settings = json!({});
        let found =
            search_plugins(&settings, &[project.clone()], "", usize::MAX, 0, false).unwrap();
        let mut project_skills: Vec<(String, String)> = found["plugins"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|plugin| plugin["uri"].as_str().unwrap().ends_with("@project"))
            .map(|plugin| {
                (
                    plugin["displayName"].as_str().unwrap().to_string(),
                    plugin["shortDescription"].as_str().unwrap().to_string(),
                )
            })
            .collect();
        project_skills.sort();
        assert_eq!(
            project_skills,
            vec![
                ("flat".into(), "Flat file guidance.".into()),
                ("override".into(), "Nearest variant.".into()),
            ]
        );
        assert!(found["plugins"]
            .as_array()
            .unwrap()
            .iter()
            .any(|plugin| plugin["uri"] == "plugin://override@project"));

        let scoped = SkillScope {
            roots: vec![workspace.clone()],
            focus: vec![project.clone()],
            user: None,
        };
        assert_eq!(
            search_scoped(&settings, &scoped, "from-workspace", 20, 0, false).unwrap()["total"],
            1
        );
        // Separate roots must retain distinct addresses, even when the names match.
        let shared = search_plugins(
            &settings,
            &[project.clone(), other.clone()],
            "other workspace",
            20,
            0,
            false,
        )
        .unwrap();
        assert!(shared["plugins"]
            .as_array()
            .unwrap()
            .iter()
            .any(|plugin| plugin["uri"].as_str().unwrap().ends_with("@project")));
        let other_only =
            search_plugins(&settings, &[other.clone()], "", usize::MAX, 0, false).unwrap();
        let variant = other_only["plugins"]
            .as_array()
            .unwrap()
            .iter()
            .find(|plugin| plugin["uri"] == "plugin://override@project")
            .unwrap();
        assert_eq!(variant["shortDescription"], "Other workspace variant.");

        // Without bound workspaces nothing outside the installed catalog is advertised.
        let unscoped = search_plugins(&settings, &[], "", usize::MAX, 0, false).unwrap();
        assert!(!unscoped["plugins"]
            .as_array()
            .unwrap()
            .iter()
            .any(|plugin| plugin["uri"].as_str().unwrap().ends_with("@project")));

        // Activation resolves the same entry to the file the reader opens.
        let mut selections = vec![PluginSelectionInput {
            selection_id: "user:selection".into(),
            previous_mcp_registration: None,
            uri: "plugin://override@project".into(),
            label: "override".into(),
        }];
        let selected =
            resolve_plugin_selection(&settings, &[project.clone()], &mut selections, false, &[])
                .unwrap();
        assert_eq!(selected.plugins.len(), 1);
        assert_eq!(selected.plugins[0].public.uri, "plugin://override@project");
        assert_eq!(selected.plugins[0].capability_summary, "Nearest variant.");
        let snapshot = selected_plugin_snapshot(&selected, "extension-generation:test");
        let entry = snapshot["plugins"][0]["skillEntryPath"].as_str().unwrap();
        assert!(
            Path::new(entry).ends_with(".agents/skills/override/SKILL.md"),
            "{entry}"
        );
    }

    #[test]
    fn localized_project_skill_names_keep_distinct_stable_identities() {
        struct Directory(PathBuf);
        impl Drop for Directory {
            fn drop(&mut self) {
                let _ = fs::remove_dir_all(&self.0);
            }
        }
        let directory = Directory(std::env::temp_dir().join(format!(
            "achbit-localized-skills-{}-{}",
            std::process::id(),
            crate::now_millis()
        )));
        fs::create_dir_all(&directory.0).unwrap();
        let project = directory
            .0
            .canonicalize()
            .unwrap()
            .join("workspace/project");
        let entries = [
            (
                project.join(".agents/skills/build/SKILL.md"),
                "构建",
                "Build guidance.",
            ),
            (
                project.join(".agents/skills/release/SKILL.md"),
                "发布",
                "Release guidance.",
            ),
            (
                project.join(".agents/skills/plugin/SKILL.md"),
                "plugin",
                "Plugin guidance.",
            ),
            (
                project.join(".agents/skills/build-guide/SKILL.md"),
                "Build Guide",
                "Spaced ASCII guidance.",
            ),
        ];
        for (path, name, description) in &entries {
            write_skill(path, name, description);
        }
        let settings = json!({});
        let discover = || {
            search_plugins(&settings, &[project.clone()], "", usize::MAX, 0, false).unwrap()
                ["plugins"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|plugin| plugin["uri"].as_str().unwrap().ends_with("@project"))
                .map(|plugin| {
                    (
                        plugin["displayName"].as_str().unwrap().to_string(),
                        plugin["uri"].as_str().unwrap().to_string(),
                    )
                })
                .collect::<Vec<_>>()
        };
        let uri = |name: &str, found: &[(String, String)]| {
            found
                .iter()
                .find(|(label, _)| label == name)
                .unwrap()
                .1
                .clone()
        };
        let mut first = discover();
        first.sort();
        assert_eq!(
            first
                .iter()
                .map(|(name, _)| name.as_str())
                .collect::<Vec<_>>(),
            ["Build Guide", "plugin", "发布", "构建"]
        );
        let ids = first
            .iter()
            .map(|(_, uri)| uri.clone())
            .collect::<HashSet<_>>();
        assert_eq!(ids.len(), 4, "localized names collapsed onto one URI");
        assert_eq!(uri("plugin", &first), "plugin://plugin@project");
        assert_eq!(uri("Build Guide", &first), "plugin://build-guide@project");
        assert!(first
            .iter()
            .filter(|(name, _)| !matches!(name.as_str(), "plugin" | "Build Guide"))
            .all(|(_, uri)| uri.starts_with("plugin://localized-")));
        // A rescan keeps every identity; activation by a discovered URI opens that entry alone.
        let second = discover();
        for (name, id) in &first {
            assert_eq!(uri(name, &second), *id);
        }
        for (path, name, description) in &entries {
            let mut selections = vec![PluginSelectionInput {
                selection_id: "user:selection".into(),
                previous_mcp_registration: None,
                uri: uri(name, &first),
                label: (*name).to_string(),
            }];
            let selected = resolve_plugin_selection(
                &settings,
                &[project.clone()],
                &mut selections,
                false,
                &[],
            )
            .unwrap();
            assert_eq!(selected.plugins.len(), 1, "{name}");
            assert_eq!(selected.plugins[0].public.uri, uri(name, &first));
            assert_eq!(selected.plugins[0].file_entry(), Some(path.as_path()));
            assert_eq!(selected.plugins[0].capability_summary, *description);
        }
    }
}
