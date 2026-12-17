use super::*;
use achbit_kernel_client::PluginCatalogItem;

impl TuiApp {
    pub fn push_input(&mut self, value: char) {
        self.input.insert(&value.to_string(), true);
        self.sync_input_pickers();
    }

    pub fn push_input_text(&mut self, value: &str) {
        self.input.paste(value);
        self.sync_input_pickers();
    }

    #[cfg(test)]
    pub fn backspace_input(&mut self) {
        self.input.backspace();
        self.sync_input_pickers();
    }

    pub fn clear_input(&mut self) {
        self.input.reset_draft();
        self.command_picker = None;
        self.clear_plugin_selections();
    }

    #[cfg(test)]
    pub fn take_input(&mut self) -> String {
        self.command_picker = None;
        self.mentions.close();
        let text = self.input.text().to_owned();
        self.input.reset_text();
        text
    }

    pub fn command_picker_open(&self) -> bool {
        self.command_picker.is_some()
            && !self.agent_picker_open()
            && !self.session_picker_open()
            && !self.model_picker_open()
            && !self.plugin_picker_open()
    }

    pub fn command_completion_key(&mut self, key: KeyCode) -> bool {
        if !self.command_picker_open() {
            return false;
        }
        let commands = self.matching_commands();
        let selected = self.command_picker.unwrap();
        match key {
            KeyCode::Esc => self.command_picker = None,
            KeyCode::Up | KeyCode::BackTab => {
                self.command_picker = Some((selected + commands.len() - 1) % commands.len());
            }
            KeyCode::Down => {
                self.command_picker = Some((selected + 1) % commands.len());
            }
            KeyCode::Tab | KeyCode::Enter => {
                let (command, _, takes_argument) = commands[selected];
                let value = if takes_argument {
                    format!("{command} ")
                } else {
                    command.into()
                };
                self.input.replace(0..self.input.text().len(), &value, None);
                self.command_picker = None;
            }
            _ => return false,
        }
        true
    }

    pub fn command_picker_entries(&self, visible_count: usize) -> Vec<CommandPickerEntry> {
        if !self.command_picker_open() {
            return Vec::new();
        }
        let selected = self.command_picker.unwrap();
        let start = selected.saturating_sub(visible_count.saturating_sub(1));
        self.matching_commands()
            .into_iter()
            .enumerate()
            .skip(start)
            .take(visible_count)
            .map(|(index, (command, description, _))| CommandPickerEntry {
                command,
                description: self.host.language.text(description),
                highlighted: index == selected,
            })
            .collect()
    }

    fn matching_commands(&self) -> Vec<(&'static str, &'static str, bool)> {
        let query = self.input.text();
        if self.input.draft.cursor != query.len()
            || query.contains(['\n', '\r'])
            || !query.starts_with('/')
            || query.chars().any(char::is_whitespace)
        {
            return Vec::new();
        }
        let mut matches: Vec<_> = COMMANDS
            .iter()
            .copied()
            .filter(|(command, _, _)| command.starts_with(&query.to_ascii_lowercase()))
            .collect();
        // A bounded local history combines frequency with recency; stable ties retain
        // the discoverable default order. Arguments and message contents are never stored.
        matches.sort_by_cached_key(|(command, _, _)| {
            std::cmp::Reverse(
                self.recent_commands
                    .iter()
                    .rev()
                    .enumerate()
                    .filter(|(_, used)| *used == command)
                    .map(|(age, _)| 32 - age)
                    .sum::<usize>(),
            )
        });
        matches
    }

    pub(super) fn record_command(&mut self, name: &str) {
        if let Some((command, _, _)) = COMMANDS
            .iter()
            .find(|(command, _, _)| command.strip_prefix('/') == Some(name))
        {
            if self.recent_commands.len() == 32 {
                self.recent_commands.pop_front();
            }
            self.recent_commands.push_back(command);
        }
    }

    pub(super) fn sync_input_pickers(&mut self) {
        let commands = self.matching_commands();
        // A fully typed command keeps its existing Enter-to-execute behavior.
        self.command_picker = (!commands.is_empty()
            && !commands
                .iter()
                .any(|(command, _, _)| *command == self.input.text()))
        .then_some(0);
        self.mentions.refresh(
            &self.input.draft,
            &self.client,
            self.projection.as_ref(),
            self.host
                .workspace_path
                .as_deref()
                .filter(|_| self.local_startup_root),
        );
    }

    pub fn plugin_picker_open(&self) -> bool {
        self.mentions.open()
    }

    pub fn plugin_picker_move(&mut self, delta: isize) {
        let count = self.candidates().len();
        self.mentions.move_by(delta, count);
    }

    pub fn plugin_picker_select(&mut self) -> bool {
        let Some(row) = self.candidates().get(self.mentions.selected()).cloned() else {
            return self.mentions.open();
        };
        match self
            .mentions
            .accept(&mut self.input, row, new_id("plugin-selection"), &[])
        {
            Ok(()) => self.sync_input_pickers(),
            Err(e) => self.status = e,
        };
        true
    }

    pub fn plugin_picker_entries(&self, visible_count: usize) -> Vec<PluginPickerEntry> {
        let selected = self.mentions.selected();
        let start = selected.saturating_sub(visible_count.saturating_sub(1));
        self.candidates()
            .into_iter()
            .enumerate()
            .skip(start)
            .take(visible_count)
            .map(|(i, c)| PluginPickerEntry {
                already_selected: self.input.draft.plugins().any(|p| p.uri == c.id),
                display_name: c.name,
                short_description: c.detail,
                uri: c.id,
                highlighted: i == selected,
            })
            .collect()
    }

    pub fn plugin_picker_query(&self) -> Option<&str> {
        self.mentions.query()
    }

    pub fn selected_plugin_labels(&self) -> Vec<&str> {
        self.input
            .draft
            .plugins()
            .map(|selection| selection.label.as_str())
            .collect()
    }

    fn candidates(&self) -> Vec<crate::terminal_mentions::Candidate> {
        self.mentions
            .candidates(self.plugin_catalog.as_ref(), self.host.language)
    }
    pub(super) fn is_plugin_directive(&self, text: &str) -> bool {
        let q = text[1..].trim();
        q.is_empty()
            || self
                .plugin_catalog
                .iter()
                .flat_map(|c| &c.plugins)
                .any(|p| p.uri == q || p.display_name.eq_ignore_ascii_case(q))
    }

    pub(super) async fn select_plugin_from_plain_input(&mut self, value: &str) {
        let query = value.trim_start_matches('@').trim();
        if query.is_empty() {
            match self.refresh_plugin_catalog().await {
                Ok(()) => {
                    let labels = self
                        .plugin_catalog
                        .as_ref()
                        .map(|catalog| {
                            catalog
                                .plugins
                                .iter()
                                .map(|plugin| {
                                    plugin_unavailable_reason(self.host.language, plugin)
                                        .unwrap_or_else(|| {
                                            format!("{} ({})", plugin.display_name, plugin.uri)
                                        })
                                })
                                .collect::<Vec<_>>()
                                .join(self.host.language.text("tui.pluginSeparator"))
                        })
                        .unwrap_or_default();
                    self.status = if labels.is_empty() {
                        self.host.language.text("tui.noPlugins").to_string()
                    } else {
                        self.host
                            .language
                            .format("tui.pluginCatalog", &[format!("{}", labels)])
                    };
                }
                Err(error) => {
                    self.status = self
                        .host
                        .language
                        .format("tui.pluginRefreshFailed", &[format!("{}", error)])
                }
            }
            return;
        }
        let plugin = self.plugin_catalog.as_ref().and_then(|catalog| {
            catalog
                .plugins
                .iter()
                .find(|plugin| {
                    plugin.uri == query || plugin.display_name.eq_ignore_ascii_case(query)
                })
                .cloned()
        });
        let Some(plugin) = plugin else {
            self.status = self
                .host
                .language
                .format("tui.pluginNoMatch", &[format!("{}", query)]);
            return;
        };
        if let Some(error) = plugin_unavailable_reason(self.host.language, &plugin) {
            self.status = error;
            return;
        }
        if self
            .input
            .draft
            .plugins()
            .any(|selection| selection.uri == plugin.uri)
        {
            self.status = self.host.language.format(
                "tui.pluginAlreadySelected",
                &[format!("{}", plugin.display_name)],
            );
            return;
        }
        self.input.draft.extra_plugins.push(PluginSelectionInput {
            selection_id: new_id("plugin-selection"),
            uri: plugin.uri,
            label: plugin.display_name.clone(),
        });
        self.status = self
            .host
            .language
            .format("tui.pluginSelected", &[format!("{}", plugin.display_name)]);
    }

    pub(super) async fn refresh_plugin_catalog(&mut self) -> Result<(), String> {
        let catalog = self
            .client
            .conversation_plugin_catalog()
            .await
            .map_err(|error| error.to_string())?;
        self.plugin_catalog = Some(catalog);
        Ok(())
    }

    pub(super) fn clear_plugin_selections(&mut self) {
        self.input.draft.extra_plugins.clear();
        self.mentions.close();
    }
}

pub(super) fn plugin_selections_from_uris(
    language: Language,
    catalog: &PluginCatalogProjection,
    plugin_uris: &[String],
) -> Result<Vec<PluginSelectionInput>, String> {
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
            .ok_or_else(|| language.format("tui.pluginNotInCatalog", &[format!("{}", uri)]))?;
        if let Some(error) = plugin_unavailable_reason(language, plugin) {
            return Err(error);
        }
        selections.push(PluginSelectionInput {
            selection_id: new_id("plugin-selection"),
            uri: plugin.uri.clone(),
            label: plugin.display_name.clone(),
        });
    }
    Ok(selections)
}

fn plugin_unavailable_reason(language: Language, plugin: &PluginCatalogItem) -> Option<String> {
    if plugin.available && plugin.enabled {
        return None;
    }
    Some(match &plugin.error {
        Some(error) => language.format(
            "shell.pluginProblem",
            &[
                plugin.display_name.to_string(),
                error.message.to_string(),
                error.code.to_string(),
            ],
        ),
        None => language.format(
            "tui.pluginUnavailable",
            &[format!("{}", plugin.display_name)],
        ),
    })
}
