use crate::prelude::*;
use crate::*;

#[derive(Clone)]
pub(crate) struct HostState {
    pub(crate) updates: Arc<crate::host_update::Updates>,
    pub(crate) host_connection: crate::host_connection::HostConnection,
    pub(crate) gui: Arc<Mutex<GuiState>>,
    pub(crate) reader_service: tokio::sync::watch::Receiver<
        Option<
            Result<
                crate::session_service::SessionServiceProcess,
                crate::session_service::SessionServiceError,
            >,
        >,
    >,
    pub(crate) service_token: Arc<str>,
    pub(crate) catalog_reader: crate::local_agent_store::SessionCatalogReader,
    pub(crate) execution: crate::host_runtime::HostRuntime,
    pub(crate) host_services: HostServices,
    pub(crate) model_usage: Arc<crate::model_usage::UsageStore>,
    pub(crate) model_auth: Arc<crate::model_auth::AuthService>,
}

impl HostState {
    pub(crate) async fn conversation_reader(
        &self,
    ) -> Result<
        crate::session_service::SessionServiceProcess,
        crate::session_service::SessionServiceError,
    > {
        self.execution.admit_read()?;
        self.reading_service().await
    }

    pub(crate) async fn reading_service(
        &self,
    ) -> Result<
        crate::session_service::SessionServiceProcess,
        crate::session_service::SessionServiceError,
    > {
        let mut ready = self.reader_service.clone();
        let service = ready.wait_for(Option::is_some).await.map_err(|_| {
            crate::session_service::SessionServiceError::new(
                "session_service_start_failed",
                "Session startup ended",
            )
        })?;
        service
            .as_ref()
            .expect("waited for Session service")
            .clone()
    }
}

#[derive(Clone)]
pub(crate) struct AppState {
    pub(crate) local_agent: crate::local_agent_api::LocalAgentRuntime,
    pub(crate) session_service: crate::session_service::SessionServiceProcess,
    pub(crate) host: HostState,
}

impl std::ops::Deref for AppState {
    type Target = HostState;
    fn deref(&self) -> &HostState {
        &self.host
    }
}

/// Execution routes cannot observe partially restored Kernel permissions.
pub(crate) struct ReadyState(pub(crate) AppState);

#[axum::async_trait]
impl axum::extract::FromRequestParts<HostState> for ReadyState {
    type Rejection = Response;
    async fn from_request_parts(
        parts: &mut axum::http::request::Parts,
        host: &HostState,
    ) -> Result<Self, Self::Rejection> {
        // Session must still append settlement facts while shutdown drains work.
        // These internal routes retain their separate service-token authorization.
        let internal = parts.uri.path().starts_with("/api/local-agent/");
        host.execution
            .admit(internal)
            .map(|services| {
                Self(AppState {
                    local_agent: services.local_agent,
                    session_service: services.session_service,
                    host: host.clone(),
                })
            })
            .map_err(|error| {
                (
                    StatusCode::SERVICE_UNAVAILABLE,
                    ApiResponse::error(error.code, error.message),
                )
                    .into_response()
            })
    }
}

#[derive(Debug)]
pub(crate) struct HostPaths {
    pub(crate) directories: achbit_host_connection::UserDirectories,
    pub(crate) temporary_root: PathBuf,
    pub(crate) root_owner_lease_path: PathBuf,
    pub(crate) settings_path: PathBuf,
    pub(crate) llm_profiles_path: PathBuf,
    pub(crate) llm_secrets_path: PathBuf,
    #[cfg(target_os = "linux")]
    pub(crate) session_credentials: crate::credential_vault::SessionCredentials,
    pub(crate) usage_store_path: PathBuf,
    pub(crate) catalog_store_path: PathBuf,
    pub(crate) session_store_path: PathBuf,
    pub(crate) tool_record_store_path: PathBuf,
    pub(crate) attachment_store_root: PathBuf,
    pub(crate) session_workdir_root: PathBuf,
}

#[derive(Debug)]
pub(crate) struct GuiState {
    _config_root_lease: ConfigRootLease,
    pub(crate) paths: HostPaths,
    pub(crate) user_settings: Value,
    pub(crate) settings_changes: tokio::sync::watch::Sender<()>,
    pub(crate) ui_plugin_clients:
        HashMap<String, Option<Vec<crate::plugin_management::UiRuntimeEntry>>>,
    pub(crate) service_plugins: crate::service_plugins::ServicePlugins,
    pub(crate) github_login: crate::github_plugin_account::Login,
    pub(crate) llm_profiles: LlmProfileStore,
    pub(crate) restored_subscription_scope: String,
    pub(crate) subscription_logins: HashMap<String, (String, String)>,
    // Only confirmed refresh denials for the currently installed grants. Never persisted.
    pub(crate) rejected_subscriptions: HashMap<String, (String, String)>,
    pub(crate) conversation_catalog: crate::conversation_catalog::ConversationCatalog,
    pub(crate) conversation_catalog_error: Option<String>,
    pub(crate) conversation_title_tasks: HashMap<String, tokio::task::JoinHandle<()>>,
}

impl GuiState {
    #[cfg(test)]
    pub(crate) fn open_at(root: &FsPath) -> Result<Self, String> {
        Self::open_in(&achbit_host_connection::UserDirectories::isolated(root))
    }

    pub(crate) fn open_in(
        directories: &achbit_host_connection::UserDirectories,
    ) -> Result<Self, String> {
        directories.create().map_err(|error| error.to_string())?;
        achbit_host_connection::startup::timing("kernel.config_directories");
        let paths = HostPaths::in_directories(directories);
        let config_root_lease = ConfigRootLease::acquire_for_host(&paths.root_owner_lease_path)?;
        crate::managed_plugins::startup(&directories.data_dir);
        achbit_host_connection::startup::timing("kernel.config_lease");
        let model_writer = crate::credential_vault::lock_model_store(&paths)?;
        crate::credential_vault::prepare_startup(&paths)?;
        let preparation = crate::config_setup::prepare_locked(&paths)?;
        if let Some(backup) = preparation.backup_directory {
            eprintln!(
                "Achbit cleared conflicting settings. Original file and error backup: {}",
                backup.display()
            );
        }
        achbit_host_connection::startup::timing("kernel.config_prepare");
        let user_settings = match read_optional_json_file(&paths.settings_path)? {
            Some(value @ Value::Object(_)) => {
                validate_agent_runtime_settings(&value)?;
                let mut effective = default_user_settings();
                merge_object(&mut effective, &value);
                effective
            }
            Some(_) => return Err("Local user settings file must be a JSON object.".to_string()),
            None => default_user_settings(),
        };
        achbit_host_connection::startup::timing("kernel.settings");
        let llm_profiles =
            LlmProfileStore::load_with_secrets(&paths.llm_profiles_path, &paths.llm_secrets_path);
        drop(model_writer);
        achbit_host_connection::startup::timing("kernel.profiles");
        let (conversation_catalog, conversation_catalog_error) =
            match crate::conversation_catalog::ConversationCatalog::load(&paths.catalog_store_path)
            {
                Ok(catalog) => (catalog, None),
                Err(error) => (
                    crate::conversation_catalog::ConversationCatalog::default(),
                    Some(error),
                ),
            };
        Ok(Self {
            _config_root_lease: config_root_lease,
            paths,
            user_settings,
            settings_changes: tokio::sync::watch::channel(()).0,
            ui_plugin_clients: HashMap::new(),
            service_plugins: crate::service_plugins::ServicePlugins::default(),
            github_login: crate::github_plugin_account::Login::new()?,
            llm_profiles,
            restored_subscription_scope: crate::new_runtime_ref("subscription")?,
            subscription_logins: HashMap::new(),
            rejected_subscriptions: HashMap::new(),
            conversation_catalog,
            conversation_catalog_error,
            conversation_title_tasks: HashMap::new(),
        })
    }
}

impl HostPaths {
    #[cfg(test)]
    pub(crate) fn at(root: &FsPath) -> Self {
        Self::in_directories(&achbit_host_connection::UserDirectories::isolated(root))
    }

    pub(crate) fn in_directories(directories: &achbit_host_connection::UserDirectories) -> Self {
        let settings_dir = directories.config_dir.join("user/local/settings");
        let secrets_dir = directories.config_dir.join("user/local/secrets");
        let runtime_root = directories.data_dir.join("agent-runtime");
        Self {
            directories: directories.clone(),
            temporary_root: directories.temp_dir.clone(),
            root_owner_lease_path: runtime_root.join("root-owner.lock"),
            settings_path: settings_dir.join("user-settings.json"),
            llm_profiles_path: settings_dir.join("llm-profiles.json"),
            llm_secrets_path: secrets_dir.join("llm-secrets.json"),
            #[cfg(target_os = "linux")]
            session_credentials: Default::default(),
            usage_store_path: runtime_root.join("provider-usage.sqlite3"),
            catalog_store_path: runtime_root.join("catalog.sqlite3"),
            session_store_path: runtime_root.join("session.sqlite3"),
            tool_record_store_path: runtime_root.join("tool-record.sqlite3"),
            attachment_store_root: runtime_root.join("attachments"),
            session_workdir_root: runtime_root.join("session-workdirs"),
        }
    }
}
