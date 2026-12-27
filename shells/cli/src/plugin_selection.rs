use super::*;
use crate::terminal_mentions::reader_help;
use achbit_host_connection::plugin_artifact::NativePlugin;

pub(super) async fn resolve_plugin_selections(
    client: &HttpKernelClient,
    plugin_uris: &[String],
) -> Result<Option<PluginBinding>, String> {
    if plugin_uris.is_empty() {
        return Ok(None);
    }
    let catalog = client
        .conversation_plugin_catalog()
        .await
        .map_err(|error| error.to_string())?;
    plugin_binding_from_catalog(catalog, plugin_uris).map(Some)
}

pub(super) fn plugin_binding_from_catalog(
    catalog: PluginCatalogProjection,
    plugin_uris: &[String],
) -> Result<PluginBinding, String> {
    let mut seen = HashSet::new();
    let mut selections = Vec::with_capacity(plugin_uris.len());
    for uri in plugin_uris {
        if !seen.insert(uri.as_str()) {
            continue;
        }
        let plugin = catalog
            .plugins
            .iter()
            .find(|plugin| plugin.uri == *uri)
            .ok_or_else(|| {
                let language = crate::language();
                let mut error = language.format("cli.pluginMissing", &[uri.to_string()]);
                if let Some(native) = NativePlugin::from_uri(uri) {
                    error.push(' ');
                    error.push_str(&reader_help(language, native, None));
                }
                error
            })?;
        if let Some(error) = plugin_unavailable_reason(plugin) {
            return Err(error);
        }
        selections.push(PluginSelectionInput {
            selection_id: new_id("plugin-selection"),
            uri: plugin.uri.clone(),
            label: plugin.display_name.clone(),
        });
    }
    Ok(PluginBinding { selections })
}

pub(super) fn plugin_unavailable_reason(plugin: &PluginCatalogItem) -> Option<String> {
    if plugin.available && plugin.enabled {
        return None;
    }
    let mut reason = match &plugin.error {
        Some(error) => crate::language().format(
            "shell.pluginProblem",
            &[
                plugin.display_name.to_string(),
                error.message.to_string(),
                error.code.to_string(),
            ],
        ),
        None => {
            crate::language().format("cli.pluginUnavailable", &[plugin.display_name.to_string()])
        }
    };
    if let Some(native) = NativePlugin::from_uri(&plugin.uri) {
        reason.push(' ');
        reason.push_str(&reader_help(crate::language(), native, Some(plugin)));
    }
    Some(reason)
}

pub(super) fn print_plugin_catalog(
    catalog: &PluginCatalogProjection,
    selected: &[PluginSelectionInput],
    query: &str,
) {
    let query = query.to_lowercase();
    let matches = catalog.plugins.iter().filter(|plugin| {
        (query.is_empty() && plugin.discovery == "default")
            || (!query.is_empty()
                && (plugin.display_name.to_lowercase().contains(&query)
                    || plugin.uri.to_lowercase().contains(&query)
                    || plugin.short_description.to_lowercase().contains(&query)))
    });
    let mut found = false;
    for plugin in matches {
        found = true;
        let marker = if selected.iter().any(|selection| selection.uri == plugin.uri) {
            "*"
        } else {
            " "
        };
        println!(
            "{marker} {}\n    {}\n    {}",
            plugin.display_name, plugin.uri, plugin.short_description
        );
        if let Some(error) = plugin_unavailable_reason(plugin) {
            println!("    {error}");
        }
    }
    if !found {
        println!("{}", crate::language().text("cli.noPluginMatch"));
    } else {
        println!("{}", crate::language().text("cli.pluginHint"));
    }
}
