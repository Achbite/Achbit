use super::*;

impl TuiApp {
    pub(super) async fn open_sessions(&mut self) {
        self.session_picker = None;
        self.session_list = None;
        match self.client.conversation_catalog().await {
            Ok(catalog) => {
                let sessions = crate::session_navigation::ordered_sessions(catalog);
                let selected = sessions
                    .iter()
                    .position(|session| {
                        self.projection
                            .as_ref()
                            .is_some_and(|projection| projection.session_id == session.id)
                    })
                    .unwrap_or(0);
                self.session_list = Some(sessions);
                self.model_picker = None;
                self.mentions.close();
                self.session_picker = Some(selected);
            }
            Err(error) => {
                self.input_failed = true;
                self.status = error.to_string();
            }
        }
    }

    // A view change never submits a cancellation or copies authority to another Session.
    fn reset_session_view(&mut self) {
        self.pending_start_mode = false;
        self.agent_return_views.clear();
        self.appearance.picker = None;
        self.agent_picker = None;
        self.clear_input();
        self.input = Editor::default();
        self.approval_menu.close();
        self.interrupt_key = Interrupt::default();
        self.next_message_profile_id = None;
        self.model_picker = None;
        self.session_picker = None;
        self.connection_error = None;
        self.resource_preview = None;
        self.context_open = false;
        self.tasks_open = false;
        self.detail_preview = None;
        self.detail_scroll.set(0);
        self.transcript_scroll.set(None);
        self.transcript_scroll_max.set(0);
    }

    pub(super) fn new_session(&mut self) {
        let background = crate::session_navigation::background_notice(
            self.host.language,
            self.projection.as_ref(),
        );
        self.reset_session_view();
        self.host.session_id = None;
        self.replace_projection(None);
        self.status = self.host.language.text("tui.sessionNew").into();
        if let Some(notice) = background {
            self.status.push_str(&format!(" · {notice}"));
        }
    }

    pub(super) async fn branch_session(&mut self, selector: &str) {
        let Some(source) = self.projection.as_ref() else {
            self.input_failed = true;
            self.status = self.host.language.text("cli.branchUsage").into();
            return;
        };
        match crate::session_navigation::branch(self.language(), &self.client, source, selector)
            .await
        {
            Ok(next) => {
                self.reset_session_view();
                self.host.session_id = Some(next.session_id.clone());
                self.status = self
                    .host
                    .language
                    .format("tui.sessionOpened", std::slice::from_ref(&next.session_id));
                self.replace_projection(Some(next));
            }
            Err(error) => {
                self.input_failed = true;
                self.status = error.to_string();
            }
        }
    }

    pub(super) async fn resume_session(&mut self, selector: &str) {
        let session_id = match crate::session_navigation::resolve_selector(
            self.host.language,
            selector,
            self.session_list.as_deref(),
        ) {
            Ok(id) => id,
            Err(error) => {
                self.input_failed = true;
                self.status = error;
                return;
            }
        };
        if self
            .projection
            .as_ref()
            .is_some_and(|projection| projection.session_id == session_id)
        {
            self.session_picker = None;
            self.status = self
                .host
                .language
                .format("tui.sessionOpened", &[session_id]);
            return;
        }
        match self.client.conversation_projection(&session_id).await {
            Ok(projection) => {
                let background = crate::session_navigation::background_notice(
                    self.host.language,
                    self.projection.as_ref(),
                );
                self.reset_session_view();
                self.host.session_id = Some(session_id.clone());
                self.replace_projection(Some(projection));
                self.status = self
                    .host
                    .language
                    .format("tui.sessionOpened", &[session_id]);
                if let Some(notice) = background {
                    self.status.push_str(&format!(" · {notice}"));
                }
            }
            Err(error) => {
                self.input_failed = true;
                self.status = format!("{session_id}: {error}");
            }
        }
    }

    pub fn session_picker_open(&self) -> bool {
        self.session_picker.is_some()
    }

    pub fn close_session_picker(&mut self) {
        self.session_picker = None;
    }

    pub fn session_picker_entries(
        &self,
        visible: usize,
    ) -> impl ExactSizeIterator<Item = (String, bool)> + '_ {
        let start = self
            .session_picker
            .unwrap_or(0)
            .saturating_sub(visible.saturating_sub(1));
        let current = self
            .projection
            .as_ref()
            .map(|projection| projection.session_id.as_str());
        self.session_list
            .as_deref()
            .unwrap_or_default()
            .iter()
            .enumerate()
            .skip(start)
            .take(visible)
            .map(move |(index, session)| {
                (
                    crate::session_navigation::session_label(index + 1, session, current),
                    self.session_picker == Some(index),
                )
            })
    }

    pub fn session_picker_move(&mut self, delta: isize) {
        let count = self.session_list.as_ref().map_or(0, Vec::len);
        if let Some(selected) = self.session_picker.as_mut().filter(|_| count > 0) {
            *selected = (*selected as isize + delta).rem_euclid(count as isize) as usize;
        }
    }

    pub async fn session_picker_select(&mut self) {
        if let Some(selected) = self.session_picker {
            self.resume_session(&(selected + 1).to_string()).await;
        }
    }
}
