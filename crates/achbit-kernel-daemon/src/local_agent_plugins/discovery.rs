//! Trusted capability hints shared by Session routing and Host discovery.
//! Search never consults a remote index or prepares a management operation.
use super::{PluginSource, PublicPluginCatalogItem};
use achbit_host_connection::plugin_artifact::NativePlugin;
use serde::Deserialize;
use serde_json::{json, Value};
use std::sync::LazyLock;

#[derive(Deserialize)]
pub(super) struct Capability {
    uri: String,
    queries: Vec<String>,
    #[serde(default, rename = "qualifiedQueries")]
    qualified_queries: Vec<QualifiedQuery>,
    #[serde(default)]
    operations: std::collections::BTreeMap<String, Vec<String>>,
    capabilities: Vec<String>,
    reader: Option<Reader>,
}

#[derive(Deserialize)]
struct QualifiedQuery {
    query: String,
    required: Vec<String>,
    optional: Vec<String>,
}

impl QualifiedQuery {
    fn matches(&self, terms: &[&str]) -> bool {
        self.required
            .iter()
            .all(|term| terms.contains(&term.as_str()))
            && terms.iter().all(|term| {
                self.required
                    .iter()
                    .chain(&self.optional)
                    .any(|word| word == term)
            })
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Reader {
    media_type: Option<String>,
    format: String,
}

static CATALOG: LazyLock<Vec<Capability>> = LazyLock::new(|| {
    serde_json::from_str(include_str!(
        "../../../../userspace/session-core/src/local-agent/pluginCapabilities.json"
    ))
    .expect("shipped plugin capability declarations")
});

impl Capability {
    /// Only normalize free text for discovery. Identity lookups and authorization
    /// still use the original query. Unknown words and ambiguous intents stay ordinary search.
    pub(super) fn search_query(query: &str) -> &str {
        let terms: Vec<_> = query.split_whitespace().take(9).collect();
        if !(2..=8).contains(&terms.len())
            || terms
                .iter()
                .enumerate()
                .any(|(i, t)| terms[..i].contains(t))
        {
            return query;
        }
        let mut candidates = CATALOG
            .iter()
            .flat_map(|c| &c.qualified_queries)
            .filter(|q| q.matches(&terms));
        match (candidates.next(), candidates.next()) {
            (Some(q), None) => &q.query,
            _ => query,
        }
    }

    pub(super) fn for_query(query: &str) -> Option<&'static Self> {
        let normalized = query.replace('_', ".");
        let mut matches = CATALOG.iter().filter(|c| {
            c.uri == query
                || c.queries.contains(&normalized)
                || c.operations
                    .values()
                    .any(|aliases| aliases.contains(&normalized))
                || c.capabilities.iter().any(|v| v == query)
                || c.media() == Some(query)
                || c.native()
                    .is_some_and(|p| p.id() == query || p.registration_id() == query)
        });
        let single = matches.next()?;
        matches.next().is_none().then_some(single)
    }

    pub(super) fn media(&self) -> Option<&str> {
        self.reader.as_ref()?.media_type.as_deref()
    }

    pub(super) fn format(&self) -> Option<&str> {
        self.reader.as_ref().map(|r| r.format.as_str())
    }

    pub(super) fn native(&self) -> Option<NativePlugin> {
        NativePlugin::from_uri(&self.uri)
    }

    pub(super) fn provider(&self, source: &PluginSource, query: &str) -> bool {
        let normalized = query.replace('_', ".");
        if let Some(required) = self.capabilities.iter().find(|id| {
            id.as_str() == query
                || self
                    .operations
                    .get(*id)
                    .is_some_and(|aliases| aliases.contains(&normalized))
        }) {
            return source.capability_refs.contains(required);
        }
        source.public.uri == self.uri
            || source
                .public
                .activation_media_types
                .iter()
                .any(|m| self.media() == Some(m))
            || self
                .capabilities
                .iter()
                .any(|reference| source.capability_refs.contains(reference))
    }
}

// No executable or advice is derived from third-party descriptions, errors or queries.
pub(super) struct Setup {
    plugin: NativePlugin,
    action: &'static str,
    pub(super) message: String,
}

impl Setup {
    pub(super) fn for_plugin(
        plugin: NativePlugin,
        item: Option<&PublicPluginCatalogItem>,
    ) -> Option<Self> {
        let name = plugin.name();
        let registration = plugin.registration_id();
        let (action, message) = match item {
            Some(item) if item.error.is_some() || (item.enabled && !item.available) =>
                ("check",format!("{name} is unavailable. Check its status on the executing Host (achbit-cli plugins status {registration}) before repair or restore.")),
            Some(item) if !item.enabled =>
                ("enable",format!("{name} is disabled. To enable it on the executing Host, use Settings > Plugins or preview with achbit-cli plugins enable {registration} --plan.")),
            Some(_) => return None,
            None if !plugin.bundled() && crate::local_agent_cli::NativeExecutable::check_runtime(plugin).is_err() =>
                ("check",format!("{name} cannot run on the executing Host because a required runtime is unavailable. Do not ask to install it.")),
            None if crate::managed_plugins::local_preinstall_only() =>
                ("unavailable",format!("{name} is missing from this local development build. Its temporary signing keys only verify preinstalled plugins. Marketplace installation is unavailable.")),
            None => ("install", format!("{name} is missing on the executing Host. Install it via Settings > Plugins or preview achbit-cli plugins install --market {} --plan if the marketplace is configured. Offline installation requires a trusted signed ZIP.",plugin.id())),
        };
        Some(Self {
            plugin,
            action,
            message,
        })
    }

    pub(super) fn eligible(&self, plugin: NativePlugin) -> bool {
        matches!(self.action, "install" | "enable")
            && super::can_request_setup(plugin, self.action == "enable")
    }

    pub(super) fn details(&self) -> Value {
        if self.action == "unavailable" {
            return json!({"recovery":format!("{} Briefly report the limitation. Do not suggest installation, ask for approval or use shell workarounds.", self.message)});
        }
        let verb = self.action;
        let name = self.plugin.name();
        let request = if verb == "check" {
            format!("The executing Host must check {name} before it can be used.")
        } else {
            format!("Ask the user whether they want to {verb} {name} only when they explicitly request manual setup assistance and have not already decided. Wait for their decision.")
        };
        json!({
            "setup":{"registrationId":self.plugin.registration_id(),"uri":self.plugin.uri(),"name":name,"action":verb,"requiresUserConfirmation":true},
            "recovery":format!("No in-session setup action is available here. Use an available alternative or briefly explain the limitation. Do not repeat a denied request. Do not run management commands. {request} Manual reference if requested: {}", self.message)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn discovery_contracts_agree_with_the_registered_tools() {
        let contracts = crate::local_agent_first_party_plugins::descriptors().unwrap();
        for plugin in NativePlugin::ALL {
            let c = Capability::for_query(plugin.id()).unwrap();
            assert_eq!(c.native(), Some(plugin));
            for term in c.queries.iter().chain(c.operations.values().flatten()) {
                assert_eq!(Capability::for_query(term).unwrap().native(), Some(plugin));
            }
            for variant in &c.qualified_queries {
                assert!(!variant.required.is_empty());
                assert_eq!(Capability::for_query(&variant.query).unwrap().uri, c.uri);
            }
            if plugin == NativePlugin::Documents {
                let documents = super::super::documents_source(&[]).unwrap().unwrap();
                let super::super::PluginCatalogEntry::Loaded(source) = documents else {
                    panic!("missing document renderer")
                };
                assert_eq!(c.capabilities, source.capability_refs);
                assert_eq!(source.public.uri, plugin.uri());
                assert!(c.provider(&source, "document.render"));
                continue;
            }
            let descriptor = contracts.iter().find(|d| d.uri == plugin.uri()).unwrap();
            assert_eq!(c.capabilities, descriptor.capability_refs);
            assert!(c.operations.keys().all(|id| c.capabilities.contains(id)));
            assert_eq!(
                c.media(),
                descriptor
                    .activation_media_types
                    .first()
                    .map(String::as_str)
            );
            for tool in &descriptor.tools {
                assert_eq!(
                    Capability::for_query(&tool.canonical_name)
                        .unwrap()
                        .native(),
                    Some(plugin)
                );
            }
        }
    }
}
