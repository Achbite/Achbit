mod completion;
use self::completion::plugin_selections_from_uris;
mod agents;
mod input;
mod models;
mod resources;
mod sessions;
use crate::conversation_input::new_id;
use crate::i18n::Language;
use crate::renderer::{Renderer, ToolFolds, ToolTarget};
use crate::terminal_approval::ApprovalMenu;
use crate::terminal_editor::{Draft, Editor, Interrupt};
use crate::terminal_mentions::Mentions;
mod history;
mod terminal;
use achbit_kernel_client::{
    can_cancel_run, cancel_command, plan_cancel_command, AgentTaskStatus,
    ConversationResourceReadResult, ConversationSessionSummary, CreateConversationSessionRequest,
    HttpKernelClient, PluginCatalogProjection, PluginSelectionInput, SessionProjection,
};
use crossterm::event::KeyCode;
use serde_json::json;
use std::cell::Cell;
use std::collections::{HashSet, VecDeque};
use std::future::Future;
use std::path::PathBuf;
use std::pin::Pin;

fn agent_status_key(status: achbit_kernel_client::AgentTaskStatus) -> &'static str {
    use achbit_kernel_client::AgentTaskStatus::*;
    match status {
        Running => "agent.team.status.running",
        Completed => "agent.team.status.completed",
        Failed => "agent.team.status.failed",
        Cancelled => "agent.team.status.cancelled",
        Indeterminate => "agent.team.status.indeterminate",
    }
}

// Presentation metadata for the existing submit_line commands. Completion never executes them.
const COMMANDS: &[(&str, &str, bool)] = &[
    ("/help", "tui.command.help", false),
    ("/new", "tui.command.new", false),
    ("/branch", "tui.command.branch", true),
    ("/sessions", "tui.command.sessions", false),
    ("/resume", "tui.command.resume", false),
    ("/search", "tui.command.historySearch", true),
    ("/search-next", "tui.command.historySearchNext", true),
    ("/around", "tui.command.historyAround", true),
    ("/model", "tui.command.model", false),
    ("/simloop", "tui.command.simloop", false),
    ("/fullloop", "tui.command.fullloop", false),
    ("/connection", "tui.command.model", false),
    ("/context", "tui.command.context", false),
    ("/storage", "tui.command.storage", false),
    ("/font", "tui.command.font", false),
    ("/pet", "tui.command.pet", false),
    ("/language", "tui.command.language", false),
    ("/tasks", "tui.command.tasks", false),
    ("/agents", "tui.command.agents", false),
    ("/agent", "tui.command.agent", true),
    ("/back", "tui.command.back", false),
    ("/focus", "tui.command.focus", true),
    ("/plan", "tui.command.plan", true),
    ("/reply", "tui.command.reply", true),
    ("/reassess", "agent.approval.reassess", false),
    ("/attach", "tui.command.attach", true),
    ("/detach", "tui.command.detach", true),
    ("/open", "tui.command.open", true),
    ("/next", "tui.command.next", false),
    ("/diff", "tui.command.diff", true),
    ("/reasoning", "tui.command.reasoning", false),
    ("/reasoning-history", "tui.command.reasoningHistory", false),
    ("/tool", "tui.command.tool", true),
    ("/show", "tui.command.show", false),
    ("/error", "tui.command.error", false),
    ("/decision", "tui.command.decision", false),
    ("/permissions", "tui.command.permissions", true),
    ("/revoke", "tui.command.revoke", true),
    ("/cancel", "tui.command.cancel", false),
    ("/cancel-plan", "tui.command.cancelPlan", false),
    ("/close", "tui.command.close", false),
    ("/clear", "tui.command.clear", false),
    ("/quit", "tui.command.quit", false),
    ("/exit", "tui.command.quit", false),
];

pub struct CommandPickerEntry {
    pub command: &'static str,
    pub description: &'static str,
    pub highlighted: bool,
}

#[derive(Debug, Clone)]
pub struct TuiHostOptions {
    pub language: Language,
    pub workspace_path: Option<PathBuf>,
    pub session_id: Option<String>,
    pub plugin_uris: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct PluginPickerEntry {
    pub display_name: String,
    pub short_description: String,
    pub uri: String,
    pub highlighted: bool,
    pub already_selected: bool,
}

#[derive(Clone)]
struct ModelPicker {
    connection_id: Option<String>,
    selected: usize,
}

struct AgentReturnView {
    projection: SessionProjection,
    input: Editor,
    next_message_profile_id: Option<String>,
    transcript_scroll: Option<usize>,
    tool_folds: ToolFolds,
}

type ProjectionRead = Pin<
    Box<dyn Future<Output = achbit_kernel_client::KernelClientResult<SessionProjection>> + Send>,
>;

pub type StartupData = (Option<SessionProjection>, PluginCatalogProjection);

pub struct TuiApp {
    client: HttpKernelClient,
    renderer: Renderer,
    host: TuiHostOptions,
    projection: Option<SessionProjection>,
    pending_refresh: Option<ProjectionRead>,
    input: Editor,
    interrupt_key: Interrupt,
    pub(crate) approval_menu: ApprovalMenu,
    pub(crate) appearance: crate::mascot::Appearance,
    pub(crate) local_startup_root: bool,
    pub(crate) start_minimal: bool,
    pending_start_mode: bool,
    input_failed: bool,
    command_picker: Option<usize>,
    recent_commands: VecDeque<&'static str>,
    initialized: bool,
    pub startup_message: Option<String>,
    status: String,
    connection_error: Option<String>,
    next_message_profile_id: Option<String>,
    model_connections: Option<achbit_kernel_client::ModelConnections>,
    model_profiles: Vec<achbit_kernel_client::ModelProfile>,
    model_picker: Option<ModelPicker>,
    session_list: Option<Vec<ConversationSessionSummary>>,
    session_picker: Option<usize>,
    agent_picker: Option<usize>,
    agent_return_views: Vec<AgentReturnView>,
    plugin_catalog: Option<PluginCatalogProjection>,
    mentions: Mentions,
    resource_preview: Option<ConversationResourceReadResult>,
    context_open: bool,
    tasks_open: bool,
    detail_preview: Option<String>,
    tool_detail: Option<(String, String)>,
    reasoning_enabled: bool,
    detail_scroll: Cell<usize>,
    detail_scroll_max: Cell<usize>,
    viewport_height: Cell<u16>,
    pub(crate) turn_selection: Cell<Option<usize>>,
    pub(crate) tool_folds: ToolFolds,
    transcript_scroll: Cell<Option<usize>>,
    transcript_scroll_max: Cell<usize>,
}

impl TuiApp {
    pub fn new(client: HttpKernelClient, renderer: Renderer, host: TuiHostOptions) -> Self {
        let language = host.language;
        Self {
            status: language.format("tui.initializingApi", &[format!("{}", client.base_url())]),
            connection_error: None,
            client,
            renderer,
            host,
            projection: None,
            pending_refresh: None,
            input: Editor::default(),
            interrupt_key: Interrupt::default(),
            approval_menu: ApprovalMenu::default(),
            appearance: Default::default(),
            local_startup_root: false,
            start_minimal: false,
            pending_start_mode: false,
            input_failed: false,
            command_picker: None,
            recent_commands: VecDeque::new(),
            initialized: false,
            startup_message: None,
            next_message_profile_id: None,
            model_connections: None,
            model_profiles: Vec::new(),
            model_picker: None,
            session_list: None,
            session_picker: None,
            agent_picker: None,
            agent_return_views: Vec::new(),
            plugin_catalog: None,
            mentions: Mentions::default(),
            resource_preview: None,
            context_open: false,
            tasks_open: false,
            detail_preview: None,
            tool_detail: None,
            reasoning_enabled: false,
            detail_scroll: Cell::new(0),
            detail_scroll_max: Cell::new(0),
            viewport_height: Cell::new(1),
            turn_selection: Cell::new(None),
            transcript_scroll: Cell::new(None),
            tool_folds: Default::default(),
            transcript_scroll_max: Cell::new(0),
        }
    }

    pub fn load_startup(
        &mut self,
    ) -> Result<impl Future<Output = Result<StartupData, String>> + use<>, String> {
        let language = self.host.language;
        if let Some(path) = self.host.workspace_path.as_mut() {
            *path = path.canonicalize().map_err(|error| {
                language.format("tui.workspaceUnavailable", &[error.to_string()])
            })?;
        }
        let session = self.host.session_id.clone();
        let client = self.client.clone();
        Ok(async move {
            let projection = if let Some(id) = session {
                Some(client.conversation_projection(&id).await.map_err(|error| {
                    language.format("tui.sessionInitializationFailed", &[error.to_string()])
                })?)
            } else {
                None
            };
            let catalog = client
                .conversation_plugin_catalog()
                .await
                .map_err(|error| {
                    language.format("tui.pluginCatalogLoadFailed", &[error.to_string()])
                })?;
            Ok((projection, catalog))
        })
    }

    pub fn startup_message_read(&self) -> impl Future<Output = Option<(u64, String)>> + use<> {
        let session = self.host.session_id.clone();
        let language = self.host.language;
        let client = self.client.clone();
        async move {
            let session = session?;
            let result = client
                .conversation_read(&session, &json!({"view":"messages","limit":4}))
                .await
                .ok()?;
            let revision = result["revision"]
                .as_u64()
                .filter(|revision| *revision > 0)?;
            let mut latest = None;
            for item in result["items"].as_array()? {
                if item["type"] != "message.committed" {
                    continue;
                }
                let label = match item["role"].as_str() {
                    Some("user") => language.text("tui.kind.user"),
                    Some("assistant") => language.text("tui.kind.assistant"),
                    _ => continue,
                };
                let id = item["messageId"].as_str()?;
                if id.is_empty() || id.trim() != id {
                    return None;
                }
                latest = Some((
                    label,
                    item["content"].as_str()?,
                    item["truncated"].as_bool()?,
                ));
            }
            let (label, content, truncated) = latest?;
            let suffix = if truncated {
                language.text("tui.truncated")
            } else {
                ""
            };
            Some((revision, format!("{label}{suffix}\n{content}")))
        }
    }

    pub fn finish_startup(&mut self, (projection, catalog): StartupData) -> Result<(), String> {
        self.input.draft.extra_plugins =
            plugin_selections_from_uris(self.host.language, &catalog, &self.host.plugin_uris)?;
        self.plugin_catalog = Some(catalog);
        self.replace_projection(projection);
        self.startup_message = None;
        self.initialized = true;
        self.status = self.host.language.text("tui.ready").to_string();
        self.sync_input_pickers();
        Ok(())
    }

    pub async fn bootstrap(&mut self) -> Result<(), String> {
        let data = self.load_startup()?.await?;
        self.finish_startup(data)
    }

    // Opening the shell is a local draft. Persist a Session only for an explicit
    // session action; the shared Session service remains its sole owner.
    async fn ensure_session(&mut self) -> Result<(), String> {
        if self.projection.is_some() {
            return self.apply_start_mode().await;
        }
        let result = if let Some(session_id) = self.host.session_id.as_deref() {
            self.client.conversation_projection(session_id).await
        } else {
            self.client
                .create_conversation_session(&CreateConversationSessionRequest {
                    subagent_settings: None,
                    recipe: None,
                    session_id: None,
                    workspace_paths: self
                        .host
                        .workspace_path
                        .as_ref()
                        .map(|path| vec![path.to_string_lossy().to_string()]),
                    project_id: None,
                    profile_id: None,
                })
                .await
        };
        self.replace_projection(Some(result.map_err(|error| {
            self.host
                .language
                .format("tui.sessionInitializationFailed", &[error.to_string()])
        })?));
        self.pending_start_mode = self.start_minimal && self.host.session_id.is_none();
        self.apply_start_mode().await
    }
    async fn apply_start_mode(&mut self) -> Result<(), String> {
        if self.pending_start_mode {
            let id = new_id("command");
            let p = crate::conversation_input::start_minimal(
                self.host.language,
                &self.client,
                self.projection.as_ref().unwrap(),
                &id,
            )
            .await?;
            self.replace_projection(Some(p));
            self.pending_start_mode = false;
        }
        Ok(())
    }

    fn replace_projection(&mut self, projection: Option<SessionProjection>) {
        // Switching views or applying a command result supersedes any read
        // started from the previous snapshot, including same-revision drafts.
        self.pending_refresh = None;
        if self.projection.as_ref().map(|p| &p.session_id)
            != projection.as_ref().map(|p| &p.session_id)
        {
            self.tool_folds = ToolFolds::default();
            self.renderer.blur_tools();
        }
        self.projection = projection;
    }

    pub fn refresh_in_flight(&self) -> bool {
        self.pending_refresh.is_some()
    }

    pub async fn poll(&mut self) {
        // Explicit refreshes after commands read their effects from the Host.
        self.pending_refresh = None;
        self.background_poll().await;
    }

    pub async fn background_poll(&mut self) {
        if let Some(catalog) = &mut self.plugin_catalog {
            if let Err(error) = self
                .mentions
                .collect(&mut self.input, catalog, self.host.language)
                .await
            {
                self.status = error;
            }
        }
        let Some(current) = &self.projection else {
            return;
        };
        let request = self.pending_refresh.get_or_insert_with(|| {
            let client = self.client.clone();
            let session_id = current.session_id.clone();
            Box::pin(async move { client.conversation_projection(&session_id).await })
        });
        let result = request.await;
        self.pending_refresh = None;
        match result {
            Ok(projection) => {
                self.connection_error = None;
                self.projection = Some(projection);
            }
            Err(error) => {
                self.connection_error = Some(
                    self.host
                        .language
                        .format("tui.projectionRefreshFailed", &[error.to_string()]),
                )
            }
        }
    }

    pub async fn submit_line(&mut self, line: &str) -> bool {
        let input = line.trim();
        if input.is_empty() {
            return true;
        }
        self.input_failed = false;
        let (command, argument) =
            crate::conversation_input::slash_command(line).unwrap_or_default();
        self.record_command(command);
        if command == "pet" {
            let id = argument;
            if id.is_empty() {
                self.appearance.picker = Some(self.appearance.pet);
            } else if let Some(index) = crate::mascot::CHOICES
                .iter()
                .position(|p| p.id == id || p.name(self.language()) == id)
            {
                self.select_pet(index);
            } else {
                self.input_failed = true;
                self.status = self.language().text("tui.pet.usage").into();
            }
            return true;
        }
        self.tool_detail = None;
        self.transcript_scroll.set(None);
        match command {
            "quit" | "exit" | "sessions" | "agents" | "back" | "new" | "help" | "show"
            | "error" | "decision" | "clear" | "context" | "tasks" | "next"
            | "reasoning-history" | "close" | "cancel-plan" | "cancel" | "connection"
                if !argument.is_empty() =>
            {
                self.input_failed = true;
                self.status = self
                    .language()
                    .format("terminal.noArguments", &[command.into()]);
            }
            "quit" | "exit" => return false,
            "sessions" | "resume" if argument.is_empty() => self.open_sessions().await,
            "agents" => {
                self.agent_picker = Some(0);
            }
            "back" => {
                self.back_from_agent();
                self.poll().await;
            }
            "agent" => {
                let selector = argument;
                let entries = self.agent_entries();
                let selected = selector
                    .parse::<usize>()
                    .ok()
                    .and_then(|number| number.checked_sub(1))
                    .filter(|index| *index < entries.len())
                    .or_else(|| entries.iter().position(|(id, _, _)| id == selector));
                if let Some(index) = selected {
                    self.agent_picker = Some(index);
                    self.select_agent().await;
                } else {
                    self.input_failed = true;
                    self.status = self.host.language.text("tui.agentNotFound").into();
                }
            }
            "new" => self.new_session(),
            "branch" => self.branch_session(argument).await,
            "resume" => self.resume_session(argument).await,
            "search" | "search-next" | "around" => self.show_history(command, argument).await,
            "help" => {
                self.context_open = false;
                self.tasks_open = false;
                self.resource_preview = None;
                self.detail_scroll.set(0);
                self.detail_preview = Some(self.host.language.text("tui.commandHelp").into());
            }
            "storage" => {
                self.context_open = false;
                self.tasks_open = false;
                self.resource_preview = None;
                self.detail_scroll.set(0);
                self.detail_preview = Some(
                    crate::storage::display(&self.client, argument, self.language())
                        .await
                        .unwrap_or_else(|error| error),
                );
            }
            "font" if argument.is_empty() => {
                self.context_open = false;
                self.tasks_open = false;
                self.resource_preview = None;
                self.detail_scroll.set(0);
                self.detail_preview = Some(self.host.language.text("tui.font.help").into());
            }
            "font" => {
                let choice = argument;
                self.status =
                    match crate::fonts::apply(choice, self.host.language, &self.client).await {
                        Ok(()) => self
                            .host
                            .language
                            .format("tui.font.changed", &[choice.into()]),
                        Err(error) => {
                            self.input_failed = true;
                            self.host.language.format("tui.font.failed", &[error])
                        }
                    };
            }
            "language" if argument.is_empty() => {
                self.context_open = false;
                self.tasks_open = false;
                self.resource_preview = None;
                self.detail_scroll.set(0);
                self.detail_preview = Some(self.host.language.text("tui.language.help").into());
            }
            "language" => self.change_language(argument).await,
            "show" => self.status = self.projection_label(),
            "error" | "decision" => {
                self.context_open = false;
                self.tasks_open = false;
                self.resource_preview = None;
                self.detail_scroll.set(0);
                if command == "decision"
                    && self.projection.as_ref().is_some_and(|projection| {
                        projection.pending_plan.is_none()
                            && projection.pending_interaction.is_none()
                            && projection.human_approvals().next().is_none()
                            && projection
                                .pending_agent_decisions
                                .iter()
                                .flatten()
                                .next()
                                .is_some()
                    })
                {
                    let pending = &self
                        .projection
                        .as_ref()
                        .unwrap()
                        .pending_agent_decisions
                        .as_ref()
                        .unwrap()[0]
                        .agent_session_id;
                    self.agent_picker = self
                        .agent_entries()
                        .iter()
                        .position(|(id, _, _)| id == pending);
                    self.detail_preview = None;
                    return true;
                }
                self.detail_preview = Some(if command == "error" {
                    crate::renderer::failure_details(self.host.language, self.projection.as_ref())
                } else {
                    crate::renderer::decision_details(self.host.language, self.projection.as_ref())
                });
            }
            "clear" => {
                self.clear_input();
                self.status = self.host.language.text("tui.inputCleared").to_string();
            }
            "context" => self.toggle_context(),
            "tasks" => {
                self.tasks_open = !self.tasks_open;
                self.context_open = false;
                self.resource_preview = None;
                self.detail_preview = None;
                self.detail_scroll.set(0);
            }
            "next" => self.next_resource().await,
            "reasoning" if argument.is_empty() => {
                self.reasoning_enabled = !self.reasoning_enabled;
                self.status = if self.reasoning_enabled {
                    self.host.language.text("tui.reasoningEnabled")
                } else {
                    self.host.language.text("tui.reasoningDisabled")
                }
                .into();
            }
            "diff" => self.read_detail(argument, false).await,
            "reasoning" | "reasoning-history" => self.read_detail(argument, true).await,
            "close" => {
                self.agent_picker = None;
                self.back_from_agent();
                self.session_picker = None;
                self.context_open = false;
                self.tasks_open = false;
                self.resource_preview = None;
                self.detail_preview = None;
                self.status = self.host.language.text("tui.viewClosed").to_string();
            }
            "tool" if argument.is_empty() => {
                self.input_failed = true;
                self.status = self.language().text("tui.toolUsage").into();
            }
            "tool" => {
                self.context_open = false;
                self.tasks_open = false;
                self.resource_preview = None;
                self.detail_scroll.set(0);
                let activity = argument;
                self.tool_detail = self
                    .projection
                    .as_ref()
                    .map(|projection| (projection.session_id.clone(), activity.to_owned()));
                self.detail_preview = Some(crate::renderer::tool_details(
                    self.host.language,
                    self.projection.as_ref(),
                    activity,
                ));
            }
            "cancel-plan" => self.cancel_plan().await,
            "cancel" => self.cancel_run().await,
            "open" => self.open_resource(argument).await,
            "attach" => self.attach_directory(argument).await,
            "detach" => self.detach_directory(argument).await,
            "model" | "connection" => {
                self.open_model_picker().await;
                if !argument.is_empty() && self.model_picker.is_some() {
                    self.select_model(argument);
                }
            }
            _ if input.starts_with('@') && self.input.draft.marks.is_empty() => {
                // Recheck before interpreting a plain @name as a message. Removing
                // a previously known plugin must not send its name to the model.
                let known = self.is_plugin_directive(input);
                match self.refresh_plugin_catalog().await {
                    Ok(()) if known || self.is_plugin_directive(input) => {
                        self.select_plugin_from_plain_input(input)
                    }
                    Ok(()) => self.submit_contextual_input(line).await,
                    Err(error) => {
                        self.input_failed = true;
                        self.status = self
                            .host
                            .language
                            .format("tui.pluginRefreshFailed", &[error]);
                    }
                }
            }
            _ => self.submit_contextual_input(line).await,
        }
        if self.input_failed && self.input.text().is_empty() {
            self.input.draft = Draft::from_text(line.to_owned());
            self.sync_input_pickers();
        }
        true
    }

    async fn change_language(&mut self, choice: &str) {
        if Language::parse(choice).is_none() {
            self.input_failed = true;
            self.status = self
                .host
                .language
                .format("tui.languageInvalid", &[choice.into()]);
            return;
        }
        let result = self
            .client
            .patch_user_settings(&json!({ "workbench.language": choice }))
            .await
            .map_err(|error| error.to_string())
            .and_then(|settings| Language::from_settings(&settings));
        match result {
            Ok(language) => {
                self.host.language = language;
                self.detail_preview = None;
                self.detail_scroll.set(0);
                self.status = language.text("tui.language.changed").into();
            }
            Err(error) => {
                self.input_failed = true;
                self.status = self.host.language.format("tui.language.failed", &[error]);
            }
        }
    }

    pub fn language(&self) -> Language {
        self.host.language
    }

    pub(super) fn select_pet(&mut self, index: usize) {
        self.appearance.pet = index;
        self.appearance.picker = None;
        let lang = self.language();
        let pet = &crate::mascot::CHOICES[index];
        let key = if pet.id != "text" && self.appearance.art(index, false).is_none() {
            "tui.pet.textFallback"
        } else {
            "tui.pet.selected"
        };
        self.status = lang.format(key, &[pet.name(lang).into()]);
    }

    pub fn renderer(&self) -> &Renderer {
        &self.renderer
    }

    pub fn projection(&self) -> Option<&SessionProjection> {
        self.projection.as_ref()
    }

    pub fn connection_error(&self) -> Option<&str> {
        self.connection_error.as_deref()
    }

    fn toggle_tool(&mut self, id: Option<ToolTarget>) {
        if self.transcript_scroll.get().is_none() {
            self.transcript_scroll
                .set(Some(self.transcript_scroll_max.get()));
        }
        self.tool_folds.toggle(id);
    }
    pub(crate) fn finish_fold(&self, max: usize) {
        if self.transcript_scroll.get().is_some_and(|row| row >= max) {
            self.transcript_scroll.set(None);
        }
    }
    pub fn scroll_content(&mut self, down: bool) {
        self.scroll_lines(down, self.viewport_height.get().saturating_sub(1).max(1));
    }

    pub fn scroll_lines(&mut self, down: bool, lines: u16) {
        self.renderer.blur_tools();
        // An open picker owns navigation; do not scroll the obscured document.
        let delta = if down { 1 } else { -1 };
        if self.turn_selection.get().is_some() {
            self.turn_key(if down { KeyCode::Down } else { KeyCode::Up });
            return;
        }
        if self.appearance.picker.is_some() {
            self.appearance.move_picker(delta);
            return;
        }
        if self.command_picker_open() {
            self.command_completion_key(if down { KeyCode::Down } else { KeyCode::Up });
            return;
        } else if self.plugin_picker_open() {
            self.plugin_picker_move(delta);
            return;
        } else if self.model_picker_open() {
            self.model_picker_move(delta);
            return;
        } else if self.session_picker_open() {
            self.session_picker_move(delta);
            return;
        } else if self.agent_picker_open() {
            self.agent_picker_move(delta);
            return;
        }
        if self.detail_preview.is_some()
            || self.resource_preview.is_some()
            || self.context_open
            || self.tasks_open
        {
            let current = self.detail_scroll.get();
            self.detail_scroll.set(if down {
                current
                    .saturating_add(usize::from(lines))
                    .min(self.detail_scroll_max.get())
            } else {
                current.saturating_sub(usize::from(lines))
            });
        } else {
            let maximum = self.transcript_scroll_max.get();
            let current = self.transcript_offset(maximum);
            let next = if down {
                current.saturating_add(usize::from(lines)).min(maximum)
            } else {
                current.saturating_sub(usize::from(lines))
            };
            self.transcript_scroll.set((next < maximum).then_some(next));
        }
    }

    pub fn reflow_transcript(&self, reflow: impl FnOnce(usize) -> usize) {
        self.transcript_scroll
            .set(self.transcript_scroll.get().map(reflow));
    }

    pub fn transcript_offset(&self, maximum: usize) -> usize {
        self.transcript_scroll_max.set(maximum);
        // A larger viewport can temporarily fit the whole document. Keep the reading anchor.
        self.transcript_scroll.get().unwrap_or(maximum).min(maximum)
    }

    pub fn tasks_open(&self) -> bool {
        self.tasks_open
    }
    pub fn set_viewport_height(&self, height: u16) {
        self.viewport_height.set(height);
    }

    pub fn detail_offset(&self, maximum: usize, height: u16) -> usize {
        self.set_viewport_height(height);
        self.detail_scroll_max.set(maximum);
        let offset = self.detail_scroll.get().min(maximum);
        self.detail_scroll.set(offset);
        offset
    }

    pub fn initialized(&self) -> bool {
        self.initialized
    }

    /// A selected, still-loading history is not an empty local draft. Never cover a run or decision.
    pub(crate) fn welcome_draft(&self) -> bool {
        if self.connection_error.is_some() {
            return false;
        }
        self.projection
            .as_ref()
            .map_or(self.host.session_id.is_none(), |p| {
                p.run.is_none()
                    && p.timeline.is_empty()
                    && p.messages.is_empty()
                    && p.narratives.is_empty()
                    && p.activities.is_empty()
                    && p.assistant_draft.is_none()
                    && p.terminal_error.is_none()
                    && p.plans.is_empty()
                    && p.queued_inputs.is_empty()
                    && p.interactions.is_empty()
                    && p.pending_interaction.is_none()
                    && p.pending_plan.is_none()
                    && p.current_approvals().next().is_none()
                    && p.pending_decision_children().next().is_none()
            })
    }

    pub(crate) fn welcome_directory(&self) -> Option<std::borrow::Cow<'_, str>> {
        if let Some(p) = &self.projection {
            return p
                .workspace_bindings
                .iter()
                .chain(&p.session_directory_indexes)
                .map(|dir| dir.display_name.trim())
                .find(|name| !name.is_empty())
                .map(Into::into);
        }
        self.host
            .workspace_path
            .as_ref()
            .map(|dir| dir.to_string_lossy())
    }
    pub fn detail_preview(&self) -> Option<std::borrow::Cow<'_, str>> {
        let text = self.detail_preview.as_deref()?;
        if let Some((session, activity)) = &self.tool_detail {
            if self
                .projection
                .as_ref()
                .is_some_and(|projection| &projection.session_id == session)
            {
                return Some(std::borrow::Cow::Owned(crate::renderer::tool_details(
                    self.host.language,
                    self.projection.as_ref(),
                    activity,
                )));
            }
        }
        Some(std::borrow::Cow::Borrowed(text))
    }

    pub fn reasoning_enabled(&self) -> bool {
        self.reasoning_enabled
    }

    pub fn resource_preview(&self) -> Option<&ConversationResourceReadResult> {
        self.resource_preview.as_ref()
    }

    pub fn context_open(&self) -> bool {
        self.context_open
    }

    pub fn input(&self) -> &str {
        self.input.text()
    }

    pub(crate) fn input_failed(&self) -> bool {
        self.input_failed
    }

    pub fn status(&self) -> &str {
        if let Some(error) = self.connection_error.as_deref() {
            return error;
        }
        // Picker instructions belong to the open picker, not to the draft left behind on Esc.
        if !self.input_failed && self.model_picker.is_some() {
            return self.language().text("tui.modelPickerKeys");
        }
        if !self.input_failed && self.session_picker.is_some() {
            return self.language().text("tui.sessionsHint");
        }
        &self.status
    }

    pub fn next_message_profile(&self) -> Option<&str> {
        self.next_message_profile_id.as_deref()
    }

    pub fn is_run_pending(&self) -> bool {
        self.projection
            .as_ref()
            .and_then(|projection| projection.run.as_ref())
            .is_some_and(|run| {
                run.approval_recovery.is_none()
                    && matches!(run.status.as_str(), "running" | "releasing")
            })
    }

    fn projection_label(&self) -> String {
        self.projection
            .as_ref()
            .map(|projection| {
                self.host.language.format(
                    "tui.projectionLabel",
                    &[
                        format!("{}", projection.session_id),
                        format!("{}", projection.revision),
                        format!(
                            "{}",
                            projection.messages.len() + projection.narratives.len()
                        ),
                        format!(
                            "{}",
                            projection
                                .session_directory_indexes
                                .iter()
                                .map(|binding| format!(
                                    "{} ({})",
                                    binding.display_name, binding.workspace_id
                                ))
                                .collect::<Vec<_>>()
                                .join(", ")
                        ),
                    ],
                )
            })
            .unwrap_or_else(|| {
                self.host
                    .language
                    .text("agent.session.newTitle")
                    .to_string()
            })
    }

    fn toggle_context(&mut self) {
        self.context_open = !self.context_open;
        self.tasks_open = false;
        self.detail_scroll.set(0);
        if self.context_open {
            self.resource_preview = None;
            self.status = self.host.language.text("tui.contextOpened").to_string();
        } else {
            self.status = self.host.language.text("tui.contextClosed").to_string();
        }
    }
}

#[cfg(test)]
mod input_tests;
