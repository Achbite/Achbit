use super::*;

impl TuiApp {
    pub(super) async fn open_model_picker(&mut self) {
        match tokio::try_join!(
            self.client.model_connections(),
            self.client.model_profiles()
        ) {
            Ok((connections, profiles)) => {
                self.model_connections = Some(connections);
                self.model_profiles = profiles.profiles;
                self.mentions.close();
                self.model_picker = Some(ModelPicker {
                    connection_id: None,
                    selected: 0,
                });
            }
            Err(error) => {
                self.input_failed = true;
                self.model_picker = None;
                self.status = self
                    .host
                    .language
                    .format("tui.modelCatalogFailed", &[format!("{}", error)]);
            }
        }
    }

    pub(super) fn select_model(&mut self, profile_id: &str) {
        let Some(profile) = self
            .model_profiles
            .iter()
            .find(|p| p.id == profile_id && p.parameters.enabled)
        else {
            self.input_failed = true;
            self.status = self.host.language.text("tui.modelUnavailable").into();
            return;
        };
        let connection_name = self
            .model_connections
            .as_ref()
            .and_then(|c| {
                c.connections
                    .iter()
                    .find(|c| c.connection.id == profile.connection_id)
            })
            .map(|c| c.connection.name.as_str())
            .unwrap_or(&profile.connection_id);
        self.next_message_profile_id = Some(profile_id.into());
        self.status = self.host.language.format(
            "tui.nextModel",
            &[
                format!("{}", connection_name),
                format!("{}", profile.parameters.name),
            ],
        );
        self.model_picker = None;
    }

    pub fn model_picker_open(&self) -> bool {
        self.model_picker.is_some()
    }

    pub fn model_picker_title(&self) -> &str {
        if self
            .model_picker
            .as_ref()
            .is_some_and(|p| p.connection_id.is_some())
        {
            self.host.language.text("tui.chooseModel")
        } else {
            self.host.language.text("tui.chooseConnection")
        }
    }

    pub fn model_picker_entries(&self) -> Vec<(String, String, bool)> {
        let Some(picker) = &self.model_picker else {
            return vec![];
        };
        let entries: Vec<(String, String)> = if let Some(id) = &picker.connection_id {
            self.model_profiles
                .iter()
                .filter(|p| &p.connection_id == id && p.parameters.enabled)
                .map(|p| {
                    (
                        p.id.clone(),
                        format!("{} · {}", p.parameters.name, p.parameters.model),
                    )
                })
                .collect()
        } else {
            self.model_connections
                .as_ref()
                .map(|catalog| {
                    catalog
                        .connections
                        .iter()
                        .map(|c| {
                            (
                                c.connection.id.clone(),
                                format!(
                                    "{} · {} · {}",
                                    c.connection.name,
                                    if c.connection.billing_mode == "subscription" {
                                        "Coding Plan"
                                    } else {
                                        "API"
                                    },
                                    match c.auth_status.as_str() {
                                        "ready" => self.host.language.text("tui.available"),
                                        "needsLogin" => self.host.language.text("tui.needsLogin"),
                                        _ => self.host.language.text("tui.notConfigured"),
                                    }
                                ),
                            )
                        })
                        .collect()
                })
                .unwrap_or_default()
        };
        entries
            .into_iter()
            .enumerate()
            .map(|(i, (id, label))| (id, label, i == picker.selected))
            .collect()
    }

    pub fn model_picker_move(&mut self, delta: isize) {
        let count = self.model_picker_entries().len();
        if let Some(picker) = &mut self.model_picker {
            if count > 0 {
                picker.selected =
                    (picker.selected as isize + delta).rem_euclid(count as isize) as usize;
            }
        }
    }

    pub fn model_picker_select(&mut self) {
        let Some(picker) = self.model_picker.clone() else {
            return;
        };
        let Some((id, _, _)) = self.model_picker_entries().get(picker.selected).cloned() else {
            return;
        };
        if picker.connection_id.is_none() {
            self.model_picker = Some(ModelPicker {
                connection_id: Some(id),
                selected: 0,
            });
        } else {
            self.select_model(&id);
        }
    }

    pub fn model_picker_back(&mut self) {
        if self
            .model_picker
            .as_ref()
            .is_some_and(|p| p.connection_id.is_some())
        {
            self.model_picker = Some(ModelPicker {
                connection_id: None,
                selected: 0,
            });
        } else {
            self.model_picker = None;
        }
    }
}
