//! One explicit approval per official change. Discovery cannot fetch or mutate.
use super::{ProductTools, SessionServiceError};
use crate::{host_runtime::PluginHost, local_agent_recipe::ToolSelection, managed_plugins};
use achbit_host_connection::plugin_artifact::NativePlugin;
use achbit_kernel_runtime::executors::KernelCancellationToken;
use serde_json::{json, Value};
use std::{collections::BTreeMap, sync::Mutex};

pub(crate) fn is_setup(name: &str) -> bool {
    matches!(name, "plugin.install" | "plugin.enable")
}

pub(super) struct SetupPort {
    host: PluginHost,
    installs: Vec<NativePlugin>,
    enables: Vec<NativePlugin>,
    // Scoped to this prepared generation. Neither the model nor past messages
    // supply a generation, plan, download location or executable identity.
    discovered: Mutex<BTreeMap<NativePlugin, (u64, String)>>,
}

impl SetupPort {
    pub(super) fn definitions(&self) -> Vec<(&'static str, String, Value)> {
        [
            ("plugin.install","Install the current signed official release from the Host marketplace only when discovery found no available capability.", &self.installs),
            ("plugin.enable","Re-enable an existing disabled official plugin on this Host only if needed for this task.", &self.enables),
        ].into_iter().filter(|(_,_,plugins)|!plugins.is_empty()).map(|(name,description,plugins)| {
            (name, format!("{description} First search in this turn and wait for a matching setup offer. Use only its registrationId. Offers from earlier turns or before a restart are invalid. The approval card is the only confirmation. After denial do not retry, ask again or bypass it. Session handles activation on success."),
            json!({"type":"object","additionalProperties":false,"required":["registrationId"],"properties":{"registrationId":{"type":"string","enum":plugins.iter().map(|p|p.registration_id()).collect::<Vec<_>>()}}}))
        }).collect()
    }

    fn accepts(&self, name: &str, plugin: NativePlugin) -> bool {
        match name {
            "plugin.install" => self.installs.contains(&plugin),
            "plugin.enable" => self.enables.contains(&plugin),
            _ => false,
        }
    }

    pub(super) fn suggest(&self, result: &mut Value, query: &str) {
        let setup = &result["details"]["setup"];
        let Some(plugin) = setup["registrationId"]
            .as_str()
            .and_then(NativePlugin::from_registration)
        else {
            return;
        };
        let Some(action) = setup["action"].as_str() else {
            return;
        };
        let tool = format!("plugin.{action}");
        if !self.accepts(&tool, plugin) {
            return;
        }
        let generation = match managed_plugins::offer_generation(plugin) {
            Ok(generation) => generation,
            Err(reason) => {
                eprintln!("Plugin setup unavailable for {}: {reason}", plugin.id());
                result["details"] = json!({"recovery":"The executing Host could not verify an eligible plugin change. Use an already available alternative or briefly report the limitation. Do not repeat the request or ask for manual steps."});
                return;
            }
        };
        let Ok(mut offers) = self.discovered.lock() else {
            return;
        };
        // Never retarget a pending approval when the same generation is searched again.
        if offers
            .get(&plugin)
            .is_some_and(|(previous, _)| *previous != generation)
        {
            result["details"] = json!({"recovery":"Plugin or permission settings changed. Refresh the tool view before requesting setup. Do not retry this stale request."});
            return;
        }
        offers
            .entry(plugin)
            .or_insert_with(|| (generation, query.to_owned()));
        result["details"]["setup"]["tool"] = json!(tool);
        result["details"]["recovery"] = json!("If no callable tool fits, call setup.tool once with just registrationId. Skip unrelated results and further searches. Only the approval card asks the user. Success activates the plugin. Respect a refusal or failed attempt.");
    }
}

fn registration(input: &Value) -> Result<NativePlugin, String> {
    input
        .as_object()
        .filter(|o| o.len() == 1)
        .and_then(|o| o.get("registrationId")?.as_str())
        .and_then(NativePlugin::from_registration)
        .ok_or_else(|| {
            "Use only the exact official registrationId returned by plugin discovery.".to_owned()
        })
}

impl ProductTools {
    pub(crate) fn with_plugin_host(
        mut self,
        host: Option<PluginHost>,
        selection: &ToolSelection,
    ) -> Self {
        let Some(host) = host else { return self };
        if self.is_child_agent
            || !selection.allows_kernel("plugin.search")
            || selection
                .controls
                .as_ref()
                .is_some_and(|names| !names.iter().any(|name| name == "plugin.activate"))
        {
            return self;
        }
        let Ok(disabled) = crate::local_agent_plugins::disabled_plugin_ids(&self.plugin_settings)
        else {
            return self;
        };
        let mut installs = Vec::new();
        let mut enables = Vec::new();
        for p in NativePlugin::ALL {
            if !p.bundled()
                && selection.allows_kernel("plugin.install")
                && managed_plugins::can_offer_install(p)
            {
                installs.push(p);
            } else if disabled.iter().any(|id| id == p.uri())
                && selection.allows_kernel("plugin.enable")
                && managed_plugins::can_offer_enable(p)
            {
                enables.push(p);
            }
        }
        // An explicit recipe may allow setup even after its last target changed.
        // Keep Host eligibility without creating a binding for an empty list.
        if !installs.is_empty()
            || !enables.is_empty()
            || selection
                .kernel
                .as_ref()
                .is_some_and(|names| names.iter().any(|name| is_setup(name)))
        {
            self.setup = Some(SetupPort {
                host,
                installs,
                enables,
                discovered: Mutex::default(),
            });
        }
        self
    }

    pub(crate) fn supports_plugin_setup(&self) -> bool {
        self.setup.is_some()
    }

    fn offer(
        &self,
        name: &str,
        input: &Value,
    ) -> Result<(&SetupPort, NativePlugin, u64, String), String> {
        let plugin = registration(input)?;
        let port = self
            .setup
            .as_ref()
            .filter(|port| port.accepts(name, plugin))
            .ok_or("This Host did not offer that operation.")?;
        let (generation, query) = port
            .discovered
            .lock()
            .map_err(|_| "Plugin discovery unavailable")?
            .get(&plugin)
            .cloned()
            .ok_or("Search for an unavailable capability before requesting setup.")?;
        Ok((port, plugin, generation, query))
    }

    pub(crate) fn setup_target(&self, name: &str, input: &Value) -> Result<String, String> {
        let (_, plugin, _, _) = self.offer(name, input)?;
        let source = if name == "plugin.install" {
            "official-market"
        } else {
            "official-plugin"
        };
        Ok(format!("{source}:{}", plugin.registration_id()))
    }

    pub(crate) fn apply_setup(
        &self,
        name: &str,
        input: &Value,
        cancel: &KernelCancellationToken,
    ) -> Result<Value, SessionServiceError> {
        let apply = || -> Result<Value, String> {
            let (port, plugin, generation, query) = self.offer(name, input)?;
            let runtime = port.host.runtime()?;
            let gui = &port.host.gui;
            let settings = gui
                .lock()
                .map_err(|_| "Plugin preferences unavailable")?
                .user_settings
                .clone();
            let fresh = crate::local_agent_plugins::search_scoped(
                &settings,
                &self.skill_scope,
                &query,
                1,
                0,
                false,
            )?;
            let setup = &fresh["details"]["setup"];
            if setup["registrationId"] != plugin.registration_id()
                || setup["action"] != name.trim_start_matches("plugin.")
            {
                return Err(
                    "Capabilities changed. Search again and use an available alternative.".into(),
                );
            }
            let mut receipt = match name {
                "plugin.install" => {
                    managed_plugins::install_missing(plugin, &runtime, gui, cancel, generation)?
                }
                "plugin.enable" => {
                    managed_plugins::enable_existing(plugin, &runtime, gui, cancel, generation)?
                }
                _ => return Err("Unsupported plugin operation".into()),
            };
            if receipt["status"] == "cancelled" {
                return Ok(receipt);
            }
            receipt["uri"] = json!(plugin.uri());
            receipt["nextStep"] = json!("Session handles activation. If the matching tool is now callable, use it directly to continue the original task. Do not search or activate it again. Its normal permissions still apply.");
            Ok(receipt)
        };
        apply().map_err(|message| SessionServiceError::new("plugin_setup_failed", message))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn accepts_only_an_exact_registration_and_no_management_fields() {
        for plugin in NativePlugin::ALL {
            let id = plugin.registration_id();
            assert_eq!(registration(&json!({"registrationId":id})).unwrap(), plugin);
            for extra in [
                "url",
                "path",
                "version",
                "confirm",
                "planId",
                "operation",
                "uri",
            ] {
                assert!(registration(&json!({"registrationId":id, (extra):"x"})).is_err());
            }
            for other in [plugin.id(), plugin.uri(), plugin.slug(), "native:unknown"] {
                assert!(registration(&json!({"registrationId":other})).is_err());
            }
        }
    }
}
