#[cfg(test)]
mod project_skill_tests;
mod project_skills;
pub(crate) use project_skills::SkillScope;

use crate::local_agent_cli::NativeExecutable;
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
const MAX_SELECTION_LABEL_CHARS: usize = 160;

pub(crate) fn valid_selection_label(label: &str) -> bool {
    !label.trim().is_empty()
        && label.chars().count() <= MAX_SELECTION_LABEL_CHARS
        && !label.chars().any(char::is_control)
}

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

    // First filter on registration. A lazy Skill may still fail to load when
    // preparing the selected sources, where we know if it was explicitly chosen.
    fn may_inherit(&self) -> bool {
        self.public().enabled && !matches!(self, Self::Unavailable(_))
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
    Document(NativeExecutable),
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
            PluginContribution::Document(_) => {
                crate::local_agent_tool_catalog::DOCUMENT_RENDER_TOOL
            }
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

    pub(crate) fn document_instance(&self) -> Option<(String, NativeExecutable)> {
        self.plugins
            .iter()
            .find_map(|plugin| match &plugin.contribution {
                PluginContribution::Document(binding) => {
                    Some((plugin.plugin_instance_ref.clone(), binding.clone()))
                }
                _ => None,
            })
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
                            | PluginContribution::Document(_)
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
mod discovery;
use achbit_host_connection::plugin_artifact::NativePlugin;
use discovery::{Capability, Setup};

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
    Ok(search_catalog(
        revision,
        sources,
        query,
        limit,
        offset,
        is_child_agent,
    ))
}

fn search_catalog(
    revision: String,
    sources: BTreeMap<String, PluginCatalogEntry>,
    query: &str,
    limit: usize,
    offset: usize,
    is_child_agent: bool,
) -> Value {
    let query = query.trim().to_lowercase();
    let intent = Capability::search_query(&query);
    let capability = Capability::for_query(intent);
    let native = capability.and_then(Capability::native);
    let exact = native.filter(|p| [p.uri(), p.id(), p.registration_id()].contains(&query.as_str()));
    let mut setup = native
        .filter(|_| offset == 0 && !is_child_agent)
        .and_then(|plugin| {
            Setup::for_plugin(
                plugin,
                sources.get(plugin.uri()).map(PluginCatalogEntry::public),
            )
        });
    // Alternate search terms stay out of the model's plugin descriptions.
    static SEARCH_TERMS: std::sync::OnceLock<serde_json::Value> = std::sync::OnceLock::new();
    let search_terms = SEARCH_TERMS.get_or_init(|| {
        serde_json::from_str(include_str!("../../../config/ui/plugin-search-terms.json"))
            .expect("valid built-in plugin search terms")
    });
    let uri_query = query.starts_with("plugin://") && !query.contains(char::is_whitespace);
    let terms = query
        .split_whitespace()
        .map(|term| (term, term.contains('_').then(|| term.replace('_', "."))))
        .collect::<Vec<_>>();
    // A single near match may help a free-text search. Keep it outside exact
    // results, paging, provider selection and setup eligibility.
    let allow_related = offset == 0
        && limit > 0
        && capability.is_none()
        && (3..=8).contains(&terms.len())
        && terms.iter().enumerate().all(|(i, (term, _))| {
            term.chars().count() >= 2
                && term.chars().all(char::is_alphanumeric)
                && !terms[..i].iter().any(|(other, _)| other == term)
        });
    let mut related = Vec::new();
    let mut matches = Vec::new();
    for entry in sources.into_values() {
        let item = entry.public();
        let matches_uri = if let Some(plugin) = exact {
            item.uri == plugin.uri()
        } else {
            !uri_query || item.uri.to_lowercase().contains(&query)
        };
        let alternative = capability
            .and_then(Capability::media)
            .is_some_and(|media| item.activation_media_types.iter().any(|m| m == media));
        if !item.enabled
            || item.uri == SESSION_DIAGNOSTICS_URI
            || !plugin_allowed_for_session(&item.uri, is_child_agent)
            || (!matches_uri && !alternative && !matches!(entry, PluginCatalogEntry::Loaded(_)))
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
        // An alternative reader can be a lazily loaded Skill. Check it only
        // after ordinary discovery has validated its availability and scope.
        let provides = capability.is_some_and(|c| c.provider(&source, intent));
        if provides {
            setup = None;
        }
        // Exact identity lookups never substitute another plugin. A capability
        // query can still offer it before requesting an installation.
        if !matches_uri {
            continue;
        }
        if !terms.is_empty() && !uri_query && !provides {
            let searchable = format!(
                "{} {} {} {} {} {}",
                search_terms[&item.uri].as_str().unwrap_or_default(),
                item.uri,
                item.display_name,
                item.short_description,
                source.capability_summary,
                source.operation_names()
            )
            .to_lowercase();
            let mut missing = terms.iter().filter(|(term, alias)| {
                !searchable.contains(*term)
                    && !alias.as_ref().is_some_and(|name| searchable.contains(name))
            });
            if missing.next().is_some() {
                if allow_related
                    && matches.is_empty()
                    && related.len() < 2
                    && missing.next().is_none()
                {
                    related.push(source.public);
                }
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
    let summary = |item: &PublicPluginCatalogItem| json!({"uri":item.uri,"displayName":item.display_name,"shortDescription":item.short_description});
    let plugins: Vec<_> = matches
        .into_iter()
        .skip(offset)
        .take(limit)
        .map(|(_, item)| summary(&item))
        .collect();
    let end = offset.saturating_add(plugins.len());
    let next_offset = (end < total).then_some(end);
    let mut page =
        json!({"revision":revision,"plugins":plugins,"total":total,"nextOffset":next_offset});
    if let Some(setup) = setup {
        page["details"] = setup.details();
    } else if total == 0 && related.len() == 1 {
        page["related"] = summary(&related[0]);
    }
    page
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

// A setup hint allows ordinary file references to reach discovery. It does
// not attach the file bytes to the model or select an unavailable reader.
fn can_request_setup(plugin: NativePlugin, disabled: bool) -> bool {
    if disabled {
        crate::managed_plugins::can_offer_enable(plugin)
    } else {
        !plugin.bundled() && crate::managed_plugins::can_offer_install(plugin)
    }
}

pub(crate) fn setup_media_types(catalog: &Value) -> Vec<&'static str> {
    let Some(items) = catalog["plugins"].as_array() else {
        return vec![];
    };
    NativePlugin::ALL
        .into_iter()
        .filter_map(|p| {
            let media = Capability::for_query(p.uri())?.media()?;
            if items.iter().any(|i| {
                i["enabled"] == true
                    && i["activationMediaTypes"]
                        .as_array()
                        .is_some_and(|a| a.iter().any(|m| m == media))
            }) {
                return None;
            }
            let existing = items.iter().find(|i| i["uri"] == p.uri());
            if existing.is_some_and(|i| i["enabled"] != false || !i["error"].is_null()) {
                return None;
            }
            can_request_setup(p, existing.is_some()).then_some(media)
        })
        .collect()
}

pub(crate) fn plugin_uri_for_activation_media_type(
    settings: &Value,
    media_type: &str,
    selected: &HashSet<&str>,
) -> Result<Option<String>, (&'static str, String)> {
    let (_, sources, _) = plugin_catalog(settings, &SkillScope::default())
        .map_err(|message| ("plugin_catalog_unavailable", message))?;
    let capability = Capability::for_query(media_type).filter(|c| c.media() == Some(media_type));
    let recovery = capability.and_then(Capability::native).and_then(|plugin| {
        Setup::for_plugin(
            plugin,
            sources.get(plugin.uri()).map(PluginCatalogEntry::public),
        )
    });
    let mut owners = sources
        .into_values()
        .filter(|entry| {
            entry.public().enabled
                && entry
                    .public()
                    .activation_media_types
                    .iter()
                    .any(|candidate| candidate == media_type)
        })
        .collect::<Vec<_>>();
    // A sole registration still owns the declaration. Execution readiness
    // remains the responsibility of request preparation.
    if owners.len() == 1 {
        return Ok(owners.pop().map(|entry| entry.public().uri.clone()));
    }
    let available = owners
        .into_iter()
        .map(PluginCatalogEntry::into_public)
        .filter(|item| item.available)
        .map(|item| item.uri)
        .collect::<Vec<_>>();
    if let Some(format) = capability
        .and_then(Capability::format)
        .filter(|_| available.is_empty())
    {
        if capability.and_then(Capability::native).is_some_and(|p| {
            !selected.contains(p.uri()) && recovery.as_ref().is_some_and(|s| s.eligible(p))
        }) {
            return Ok(None);
        }
        let mut message = format!(
            "{format} references require an available plugin declaring {media_type} activation."
        );
        if let Some(setup) = recovery {
            message.push(' ');
            message.push_str(&setup.message);
        }
        return Err(("plugin_selection_unavailable", message));
    }
    if available.len() < 2 {
        return Ok(available.into_iter().next());
    }
    let mut explicit = available
        .into_iter()
        .filter(|uri| selected.contains(uri.as_str()));
    match (explicit.next(), explicit.next()) {
        (Some(owner), None) => Ok(Some(owner)),
        _ => Err((
            "plugin_selection_ambiguous",
            format!("Choose one plugin for {media_type}."),
        )),
    }
}

/// Older terminals reject the entire catalog when two entries mention the
/// same MIME type, even if one is disabled. Omit ambiguous automatic claims
/// in that view only; explicit selection and unrelated tools still work.
pub(crate) fn project_legacy_media_types(catalog: &mut Value) {
    let Some(plugins) = catalog["plugins"].as_array_mut() else {
        return;
    };
    let mut counts = BTreeMap::<String, (usize, usize)>::new();
    for item in plugins.iter() {
        for mime in item["activationMediaTypes"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
        {
            let counts = counts.entry(mime.to_owned()).or_default();
            counts.0 += 1;
            if item["enabled"] == true && item["available"] == true {
                counts.1 += 1;
            }
        }
    }
    for item in plugins {
        let ready = item["enabled"] == true && item["available"] == true;
        if let Some(types) = item["activationMediaTypes"].as_array_mut() {
            types.retain(
                |value| match value.as_str().and_then(|mime| counts.get(mime)) {
                    Some((1, _)) => true,
                    Some((_, 1)) => ready,
                    _ => false,
                },
            );
        }
    }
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
                .is_some_and(PluginCatalogEntry::may_inherit)
        });
    }
    let mut active_uris = BTreeSet::new();
    for selection in selections.iter() {
        if let Some(entry) = lookup(&selection.uri)? {
            if !active_uris.insert(entry.public().uri.as_str()) {
                return Err("plugin_selection_invalid: Duplicate plugin selection.".into());
            }
        }
    }
    // Refresh replays a saved selection. Only new choices must report load errors.
    let explicit_count = if refresh { 0 } else { selections.len() };
    for selection in inherited {
        if let Ok(Some(entry)) = lookup(&selection.uri) {
            if entry.may_inherit() && active_uris.insert(entry.public().uri.as_str()) {
                selections.push(selection);
            }
        }
    }
    let mut selection_ids = BTreeSet::new();
    let mut uris = BTreeSet::new();
    let mut plugins = Vec::new();
    let mut mcp_plugin_instances = BTreeMap::new();
    let mut stale_skills = HashSet::new();
    for (index, selection) in selections.iter().enumerate() {
        if !valid_identifier(&selection.selection_id)
            || !valid_selection_label(&selection.label)
            || !selection_ids.insert(selection.selection_id.clone())
            || !uris.insert(selection.uri.clone())
        {
            return Err(
                "plugin_selection_invalid: Invalid or duplicate plugin selection fields."
                    .to_string(),
            );
        }
        let entry = lookup(&selection.uri)?.cloned().ok_or_else(|| {
            let mut message = format!(
                "plugin_selection_unavailable: Explicitly selected plugin unavailable: {}",
                selection.uri
            );
            if let Some(setup) =
                NativePlugin::from_uri(&selection.uri).and_then(|p| Setup::for_plugin(p, None))
            {
                message.push(' ');
                message.push_str(&setup.message);
            }
            message
        })?;
        if matches!(&entry, PluginCatalogEntry::Skill(locator) if !locator.public.enabled) {
            return Err(format!(
                "plugin_selection_disabled: Plugin disabled: {}",
                selection.uri
            ));
        }
        let mut source = match entry {
            PluginCatalogEntry::Skill(locator) => match skill_plugin(&locator) {
                Ok(source) => source,
                Err(_) if index >= explicit_count => {
                    stale_skills.insert(selection.selection_id.clone());
                    continue;
                }
                Err(message) => return Err(format!("skill_load_failed: {message}")),
            },
            PluginCatalogEntry::Loaded(source) => source,
            PluginCatalogEntry::Unavailable(public) => {
                let mut message = match &public.error {
                    Some(error) => format!("{}: {}", error.code, error.message),
                    None => format!("plugin_selection_disabled: Plugin disabled: {}", public.uri),
                };
                if let Some(setup) = NativePlugin::from_uri(&public.uri)
                    .and_then(|p| Setup::for_plugin(p, Some(&public)))
                {
                    message.push(' ');
                    message.push_str(&setup.message);
                }
                return Err(message);
            }
        };
        if !source.public.enabled || !source.public.available {
            return Err(format!(
                "plugin_selection_disabled: Plugin disabled: {}",
                source.public.uri
            ));
        }
        // Keep the admitted spelling in this receipt. Existing Session events and explicit
        // selection checks continue to address the same current artifact.
        source.public.uri.clone_from(&selection.uri);
        source.plugin_instance_ref = crate::new_runtime_ref("plugin-instance")?;
        if let PluginContribution::Mcp { plugin_uri } = &source.contribution {
            mcp_plugin_instances.insert(plugin_uri.clone(), source.plugin_instance_ref.clone());
        }
        plugins.push(source);
    }
    if !stale_skills.is_empty() {
        selections.retain(|selection| !stale_skills.contains(&selection.selection_id));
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

fn documents_source(disabled: &[String]) -> Result<Option<PluginCatalogEntry>, String> {
    let plugin = NativePlugin::Documents;
    let uri = plugin.uri();
    let selected = NativeExecutable::documents().and_then(|binding| {
        let enabled = if cfg!(test) {
            !disabled.iter().any(|id| id == uri)
        } else {
            crate::managed_plugins::enabled(plugin)?
        };
        Ok((binding, enabled))
    });
    let enabled = matches!(selected, Ok((Some(_), true)));
    let mut public = PublicPluginCatalogItem {
        uri: uri.into(),
        display_name: plugin.name().into(),
        short_description: "Create and render HTML, PDF or Markdown documents with optional layout templates and font guidance.".into(),
        icon_ref: None,
        management: Some(json!({"key":"plugins.disabled","id":uri})),
        activation_media_types: vec![],
        enabled, available: enabled, error: None,
    };
    let executable = match selected {
        Ok((None, _)) => return Ok(None),
        Ok((Some(executable), _)) => executable,
        Err(message) => {
            public.error = Some(PluginCatalogError {
                code: crate::local_agent_cli::unavailable_code(plugin),
                message,
            });
            return Ok(Some(PluginCatalogEntry::Unavailable(public)));
        }
    };
    Ok(Some(PluginCatalogEntry::Loaded(PluginSource {
        public,
        plugin_artifact_ref: crate::new_runtime_ref("plugin-artifact")?,
        plugin_instance_ref: String::new(),
        capability_refs: vec!["host:documents".into()],
        capability_summary:
            "Create and deliver new HTML, PDF or Markdown documents with local generation.".into(),
        tool_prompt_provider: None,
        implementation: json!({"host":"native","plugin":plugin.slug(),"renderer":executable}),
        contribution: PluginContribution::Document(executable),
        content: Arc::from([]),
    })))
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
    let disabled_plugins = disabled_plugin_ids(settings)?;
    #[cfg(not(achbit_minimal))]
    {
        let uri = "plugin://computer-use@builtin";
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
                short_description: "Inspect built-in browser pages or use authorized desktop tools for UI interaction and visual checks."
                    .into(),
                icon_ref: None,
                management: Some(json!({"key":"plugins.disabled","id":uri})),
                activation_media_types: vec![],
                enabled: !disabled,
                available: !disabled,
                error: None,
            },
            plugin_artifact_ref: crate::new_runtime_ref("plugin-artifact")?,
            plugin_instance_ref: String::new(),
            capability_refs: vec!["host:computer-use".into()],
            capability_summary: "Inspect built-in browser pages or use authorized desktop accessibility controls and window screenshots for UI interaction or visual verification.".into(),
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
                short_description: "Run commands in authorized containers and create isolated test containers.".into(),
                icon_ref: None,
                management: Some(json!({"key":"plugins.disabled","id":uri})),
                activation_media_types: vec![],
                enabled: !disabled_plugins.iter().any(|id| id == uri),
                available: !disabled_plugins.iter().any(|id| id == uri),
                error: None,
            },
            plugin_artifact_ref: crate::new_runtime_ref("plugin-artifact")?,
            plugin_instance_ref: String::new(),
            capability_refs: vec!["host:containers".into()],
            capability_summary: "Run commands in an approved Docker container or create an independent temporary test container; Kernel owns approval and cleanup.".into(),
            tool_prompt_provider: None,
            contribution: PluginContribution::Container,
            implementation: json!({"host":"native","plugin":"containers"}),
            content: Arc::from(guide.as_bytes()),
        }),
    )?;
        let uri = SESSION_DIAGNOSTICS_URI;
        let description = "Read run summaries, context and reasoning diagnostics for this session.";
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
                plugin_artifact_ref: crate::new_runtime_ref("plugin-artifact")?,
                plugin_instance_ref: String::new(),
                capability_refs: vec!["host:session-diagnostics".into()],
                capability_summary: description.into(),
                tool_prompt_provider: None,
                contribution: PluginContribution::SessionDiagnostics,
                implementation: json!({"host":"native","plugin":"session-diagnostics"}),
                content: Arc::from(description.as_bytes()),
            }),
        )?;
    }
    if let Some(documents) = documents_source(&disabled_plugins)? {
        insert_plugin_source(&mut sources, documents)?;
    }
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
                plugin_artifact_ref: crate::new_runtime_ref("plugin-artifact")?,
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
    Ok((
        crate::new_runtime_ref("plugin-catalog")?,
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
        return Err(format!("Duplicate plugin URI: {uri}"));
    }
    Ok(())
}

pub(crate) fn disabled_plugin_ids(settings: &Value) -> Result<Vec<String>, String> {
    serde_json::from_str(settings["plugins.disabled"].as_str().unwrap_or("[]"))
        .map_err(|error| format!("plugin_config_invalid: {error}"))
}

#[derive(Deserialize)]
struct BundledSkill {
    name: String,
    summary: String,
    terms: String,
}

#[cfg(not(achbit_minimal))]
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

#[cfg(achbit_minimal)]
fn bundled_skills() -> &'static BTreeMap<&'static str, BundledSkill> {
    static EMPTY: BTreeMap<&str, BundledSkill> = BTreeMap::new();
    &EMPTY
}

fn bundled_skill_entries(disabled: &[String]) -> Result<Vec<PluginCatalogEntry>, String> {
    if bundled_skills().is_empty() {
        return Ok(Vec::new());
    }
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
        .map_err(|error| format!("Cannot parse skills.mounts: {error}"))?;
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
            short_description: "Task methods and reference material.".into(),
            icon_ref: None,
            management: Some(json!({"key":"skills.mounts","id":mount.id,"path":mount.path})),
            activation_media_types: Vec::new(),
            enabled: mount.enabled,
            available: false,
            error: None,
        };
        if !mount.enabled {
            if !mount.path.trim().is_empty() {
                if let Ok(path) = fs::canonicalize(&mount.path) {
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
                return Err(format!(
                    "Skill mount {} requires a nonempty path.",
                    mount.id
                ));
            }
            let root = fs::canonicalize(&mount.path)
                .map_err(|error| format!("Skill mount {} unavailable: {error}", mount.path))?;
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

fn skill_name(raw: &str) -> Option<&str> {
    let name = raw.trim();
    (!name.is_empty() && !name.chars().any(char::is_control)).then_some(name)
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
            display_name: name.chars().take(MAX_SELECTION_LABEL_CHARS).collect(),
            short_description: truncate_utf8(description, 240),
            icon_ref: None,
            management: None,
            activation_media_types: Vec::new(),
            enabled: true,
            available: true,
            error: None,
        },
        plugin_artifact_ref: crate::new_runtime_ref("plugin-artifact")?,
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
        .map_err(|error| format!("Cannot read skill {}: {error}", path.display()))?;
    let declared = achbit_host_connection::plugin_artifact::skill_frontmatter(&instructions)?
        .unwrap_or_default();
    let manual_only = declared.manual_only;
    let (name, description) =
        achbit_host_connection::plugin_artifact::skill_labels(path, &instructions, declared);
    let display_name = skill_name(&name)
        .ok_or_else(|| format!("Invalid Skill name in {}", path.display()))?
        .chars()
        .take(MAX_SELECTION_LABEL_CHARS)
        .collect::<String>();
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
        .ok_or_else(|| format!("Skill path is not UTF-8: {}", path.display()))?;
    let plugin_artifact_ref = crate::new_runtime_ref("plugin-artifact")?;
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
            return Err(format!("Invalid skill activationMediaTypes: {value}"));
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
        .map_err(|error| format!("Cannot scan skill directory {}: {error}", path.display()))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| format!("Cannot scan skill directory {}: {error}", path.display()))?;
    entries.sort_by_key(|entry| entry.file_name());
    for entry in entries {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        let file_type = entry.file_type().map_err(|error| {
            format!(
                "Cannot read skill entry {}: {error}",
                entry.path().display()
            )
        })?;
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
mod tests;
