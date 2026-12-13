use super::*;

impl TuiApp {
    pub(super) async fn next_resource(&mut self) {
        let Some(resource) = self.resource_preview.clone() else {
            return;
        };
        let Some(next) = resource.next_byte else {
            self.status = self.host.language.text("tui.resourceEnd").into();
            return;
        };
        let Some(projection) = &self.projection else {
            return;
        };
        match self
            .client
            .conversation_resource_read_range(
                &projection.session_id,
                &resource.workspace_id,
                &resource.logical_path,
                Some(next),
            )
            .await
        {
            Ok(resource) => {
                self.status = self.host.language.text("tui.resourceNext").into();
                self.detail_scroll.set(0);
                self.resource_preview = Some(resource);
            }
            Err(error) => {
                self.input_failed = true;
                self.status = error.to_string();
            }
        }
    }

    pub(super) async fn read_detail(&mut self, argument: &str, reasoning: bool) {
        if reasoning && !self.reasoning_enabled {
            self.input_failed = true;
            self.status = self.host.language.text("tui.reasoningEnableFirst").into();
            return;
        }
        let Some(projection) = &self.projection else {
            return;
        };
        let words: Vec<_> = argument.split_whitespace().collect();
        let result: Result<String, String> = if reasoning {
            let offset = words.get(1).map(|value| value.parse::<u64>()).transpose();
            match offset {
                Err(_) => Err(self.host.language.text("tui.reasoningOffsetInvalid").into()),
                Ok(offset) => {
                    let query = if let Some(request) = words.first() {
                        json!({ "view": "reasoning", "providerRequestId": request, "offset": offset.unwrap_or(0) })
                    } else {
                        json!({ "view": "reasoning" })
                    };
                    self.client
                        .conversation_read(&projection.session_id, &query)
                        .await
                        .map(|value| {
                            serde_json::to_string_pretty(&value)
                                .unwrap_or_else(|error| error.to_string())
                        })
                        .map_err(|error| error.to_string())
                }
            }
        } else if words.len() == 2 {
            match words[1].parse::<usize>() {
                Ok(index) => self
                    .client
                    .conversation_change_read(&projection.session_id, words[0], index)
                    .await
                    .map(|change| change.unified_diff())
                    .map_err(|error| error.to_string()),
                Err(_) => Err(self.host.language.text("tui.diffIndexInvalid").into()),
            }
        } else {
            Err(self.host.language.text("tui.diffUsage").into())
        };
        match result {
            Ok(content) => {
                self.detail_scroll.set(0);
                self.detail_preview = Some(content);
                self.resource_preview = None;
                self.context_open = false;
                self.status = self.host.language.text("tui.detailStatus").into();
            }
            Err(error) => {
                self.input_failed = true;
                self.status = error;
            }
        }
    }

    pub(super) async fn open_resource(&mut self, argument: &str) {
        let Some((workspace_id, logical_path)) = argument.split_once(char::is_whitespace) else {
            self.input_failed = true;
            self.status = self.host.language.text("tui.openUsage").to_string();
            return;
        };
        let logical_path = logical_path.trim_start();
        let Some(session_id) = self
            .projection
            .as_ref()
            .map(|projection| projection.session_id.clone())
        else {
            self.input_failed = true;
            self.status = self
                .host
                .language
                .text("tui.sessionNotInitialized")
                .to_string();
            return;
        };
        match self
            .client
            .conversation_resource_read(&session_id, workspace_id, logical_path)
            .await
        {
            Ok(resource) => {
                self.context_open = false;
                self.status = self.host.language.format(
                    "tui.readOnlyResource",
                    &[
                        format!("{}", resource.logical_path),
                        format!("{}", resource.size_bytes),
                    ],
                );
                self.detail_preview = None;
                self.detail_scroll.set(0);
                self.resource_preview = Some(resource);
            }
            Err(error) => {
                self.input_failed = true;
                self.status = self
                    .host
                    .language
                    .format("tui.resourceReadFailed", &[format!("{}", error)])
            }
        }
    }

    pub(super) async fn attach_directory(&mut self, path: &str) {
        if path.is_empty() {
            self.input_failed = true;
            self.status = self.host.language.text("tui.attachUsage").to_string();
            return;
        }
        if let Err(error) = self.ensure_session().await {
            self.input_failed = true;
            self.status = error;
            return;
        }
        let Some(session_id) = self
            .projection
            .as_ref()
            .map(|projection| projection.session_id.clone())
        else {
            self.input_failed = true;
            self.status = self
                .host
                .language
                .text("tui.sessionNotInitialized")
                .to_string();
            return;
        };
        match self
            .client
            .attach_conversation_directory_index(&session_id, path)
            .await
        {
            Ok(projection) => {
                self.replace_projection(Some(projection));
                self.status = self.host.language.text("tui.directoryAttached").to_string();
            }
            Err(error) => {
                self.input_failed = true;
                self.status = self
                    .host
                    .language
                    .format("tui.directoryAttachFailed", &[format!("{}", error)])
            }
        }
    }

    pub(super) async fn detach_directory(&mut self, workspace_id: &str) {
        if workspace_id.is_empty() {
            self.input_failed = true;
            self.status = self.host.language.text("tui.detachUsage").to_string();
            return;
        }
        let Some(session_id) = self
            .projection
            .as_ref()
            .map(|projection| projection.session_id.clone())
        else {
            self.input_failed = true;
            self.status = self
                .host
                .language
                .text("tui.sessionNotInitialized")
                .to_string();
            return;
        };
        match self
            .client
            .detach_conversation_directory_index(&session_id, workspace_id)
            .await
        {
            Ok(projection) => {
                self.replace_projection(Some(projection));
                self.status = self.host.language.text("tui.directoryDetached").to_string();
            }
            Err(error) => {
                self.input_failed = true;
                self.status = self
                    .host
                    .language
                    .format("tui.directoryDetachFailed", &[format!("{}", error)])
            }
        }
    }
}
