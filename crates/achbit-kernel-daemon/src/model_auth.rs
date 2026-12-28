use crate::model_connections::{self, ModelConnection};
use crate::prelude::*;
use crate::*;
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use sha2::{Digest, Sha256};
use std::future::IntoFuture;
use tokio::sync::{oneshot, Mutex as AsyncMutex};

#[cfg(test)]
mod tests;

// Public OAuth client and callback contract used by the independent Pi Codex adapter.
const CLIENT_ID: &str = "app_EMoamEEZ73f0CkXaXp7hrann";
const AUTH_ORIGIN: &str = "https://auth.openai.com";
const REDIRECT: &str = "http://localhost:1455/auth/callback";
const DEVICE_REDIRECT: &str = "https://auth.openai.com/deviceauth/callback";
const LOGIN_LIFETIME: Duration = Duration::from_secs(15 * 60);

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Credential {
    pub access_token: String,
    pub refresh_token: String,
    pub expires_at: u64,
    pub account_id: String,
    pub label: String,
    pub plan: Option<String>,
    #[serde(skip)]
    revision: String,
}

pub(crate) fn decode_credential(value: &str) -> Result<Credential, String> {
    serde_json::from_str(value)
        .map_err(|_| "Invalid subscription credentials. Please sign in again.".into())
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct AuthFlow {
    id: String,
    connection_id: String,
    status: String,
    method: String,
    verification_url: Option<String>,
    user_code: Option<String>,
    expires_at: u64,
    error: Option<String>,
}

struct LiveFlow {
    state: AuthFlow,
    task: Option<tokio::task::JoinHandle<()>>,
}

impl LiveFlow {
    fn cancel(&mut self) -> Option<tokio::task::JoinHandle<()>> {
        if self.state.status != "pending" {
            return None;
        }
        self.state.status = "cancelled".into();
        self.task.take()
    }
}

// Remove a pending start if preparation fails or the request is dropped.
struct StartingFlow<'a> {
    auth: &'a AuthService,
    id: String,
}

impl Drop for StartingFlow<'_> {
    fn drop(&mut self) {
        let mut flows = self.auth.flows.lock().expect("auth flows");
        if flows
            .get(&self.id)
            .is_some_and(|f| f.task.is_none() && f.state.status == "pending")
        {
            flows.remove(&self.id);
        }
    }
}

impl StartingFlow<'_> {
    fn launch(
        self,
        flow: &AuthFlow,
        worker: impl std::future::Future<Output = ()> + Send + 'static,
    ) -> Result<(), StartFailure> {
        let mut flows = self.auth.flows.lock().expect("auth flows");
        let current = flows
            .get_mut(&self.id)
            .filter(|entry| entry.state.status == "pending")
            .ok_or("The sign-in was cancelled or replaced.")?;
        current.state = flow.clone();
        current.task = Some(tokio::spawn(worker));
        Ok(())
    }
}

#[derive(Default)]
pub(crate) struct AuthService {
    flows: Mutex<HashMap<String, LiveFlow>>,
    refresh: AsyncMutex<()>,
}

impl Drop for AuthService {
    fn drop(&mut self) {
        for flow in self.flows.get_mut().expect("auth flows").values_mut() {
            if let Some(task) = flow.task.take() {
                task.abort();
            }
        }
    }
}

pub(crate) fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("system clock")
        .as_millis() as u64
}

fn random_code() -> Result<String, String> {
    let mut value = [0_u8; 32];
    getrandom::fill(&mut value).map_err(|e| e.to_string())?;
    Ok(URL_SAFE_NO_PAD.encode(value))
}

fn jwt_payload(token: &str) -> Result<Value, String> {
    let encoded = token
        .split('.')
        .nth(1)
        .ok_or("The authorization response has no account information.")?;
    let bytes = URL_SAFE_NO_PAD
        .decode(encoded)
        .map_err(|_| "Could not read the authorized account information.")?;
    serde_json::from_slice(&bytes)
        .map_err(|_| "Could not read the authorized account information.".into())
}

async fn checked_json(response: reqwest::Response) -> Result<Value, String> {
    let status = response.status();
    if !status.is_success() {
        return Err(format!("OpenAI authentication failed (HTTP {status})."));
    }
    response
        .json()
        .await
        .map_err(|_| "Invalid OpenAI authentication response.".into())
}

#[derive(Debug)]
struct RefreshFailure {
    message: String,
    needs_login: bool,
}

// Do not forward OAuth error descriptions or arbitrary server fields to the
// conversation. Only a definitive rejection of this grant survives the request.
async fn checked_refresh(response: reqwest::Response) -> Result<Value, RefreshFailure> {
    let status = response.status();
    if status.is_success() {
        return checked_json(response)
            .await
            .map_err(|message| RefreshFailure {
                message,
                needs_login: false,
            });
    }
    let rejected = matches!(status.as_u16(), 400 | 401 | 403);
    let body = if rejected {
        response.json::<Value>().await.unwrap_or(Value::Null)
    } else {
        Value::Null
    };
    let code = body["error"]["code"]
        .as_str()
        .or_else(|| body["error"].as_str())
        .or_else(|| body["code"].as_str());
    let reason = code.filter(|code| {
        matches!(
            *code,
            "refresh_token_reused"
                | "refresh_token_expired"
                | "refresh_token_invalidated"
                | "refresh_token_revoked"
                | "invalid_grant"
        )
    });
    let detail = match reason {
        Some(reason) => {
            format!(" {reason}. Please sign in again under Settings > Models & Services.")
        }
        None if status == StatusCode::UNAUTHORIZED => {
            " Check the subscription sign-in status.".into()
        }
        None => String::new(),
    };
    Err(RefreshFailure {
        message: format!("OpenAI subscription refresh failed (HTTP {status}).{detail}"),
        needs_login: reason.is_some(),
    })
}

fn credential_from_token(
    value: Value,
    previous: Option<&Credential>,
) -> Result<Credential, String> {
    let access = value["access_token"]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or("Missing access token in the authorization response.")?;
    let access_claims = jwt_payload(access)?;
    let id_claims = value["id_token"].as_str().map(jwt_payload).transpose()?;
    let auth = access_claims
        .get("https://api.openai.com/auth")
        .ok_or("Missing account identity in the authorization response.")?;
    let account_id = auth["chatgpt_account_id"]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or("Missing account ID in the authorization response.")?
        .to_owned();
    if previous.is_some_and(|credential| credential.account_id != account_id) {
        return Err(
            "The refreshed credentials belong to a different account. Please sign in again.".into(),
        );
    }
    let refresh = value["refresh_token"]
        .as_str()
        .or_else(|| previous.map(|c| c.refresh_token.as_str()))
        .filter(|s| !s.is_empty())
        .ok_or("Missing refresh token in the authorization response.")?;
    let expires = value["expires_in"]
        .as_u64()
        .ok_or("Missing expiration time in the authorization response.")?;
    let label = id_claims
        .as_ref()
        .and_then(|v| v["email"].as_str())
        .or_else(|| access_claims["email"].as_str())
        .or_else(|| previous.map(|c| c.label.as_str()))
        .unwrap_or(&account_id)
        .to_owned();
    Ok(Credential {
        revision: String::new(),
        access_token: access.into(),
        refresh_token: refresh.into(),
        expires_at: now_ms() + expires * 1000,
        account_id,
        label,
        plan: auth["chatgpt_plan_type"].as_str().map(str::to_owned),
    })
}

async fn exchange(
    client: &reqwest::Client,
    code: &str,
    verifier: &str,
    redirect: &str,
) -> Result<Credential, String> {
    let response = client
        .post(format!("{AUTH_ORIGIN}/oauth/token"))
        .form(&[
            ("grant_type", "authorization_code"),
            ("client_id", CLIENT_ID),
            ("code", code),
            ("code_verifier", verifier),
            ("redirect_uri", redirect),
        ])
        .send()
        .await
        .map_err(|e| e.without_url().to_string())?;
    credential_from_token(checked_json(response).await?, None)
}

// A new login can reuse the same credential reference. The vault replaces
// the opaque entry atomically, including when profile delivery is pending.
fn login_epoch<'a>(gui: &'a GuiState, key: &str, revision: &'a str) -> &'a str {
    gui.subscription_logins
        .get(key)
        .filter(|(id, _)| id == revision)
        .map_or(revision, |(_, epoch)| epoch.as_str())
}

pub(crate) fn binding_for_revision(
    gui: &GuiState,
    connection: &ModelConnection,
    revision: Option<&str>,
) -> Option<String> {
    if connection.credential_kind != "oauth" {
        return None;
    }
    let key = local_secret_ref_key(connection.credential_ref.as_deref()?)?;
    let epoch = login_epoch(gui, key, revision?);
    let identity = Sha256::digest(format!("{}:{epoch}", gui.restored_subscription_scope));
    Some(format!("subscription:{identity:x}:{}", connection.id))
}

fn subscription_binding(gui: &GuiState, connection: &ModelConnection) -> Option<String> {
    let key = local_secret_ref_key(connection.credential_ref.as_deref()?)?;
    let revisions = credential_vault::active_revisions(&gui.paths).ok()?;
    binding_for_revision(gui, connection, revisions.get(key).map(String::as_str))
}

fn save_login(
    gui: &mut GuiState,
    id: &str,
    credential: &Credential,
    destination: credential_vault::Storage,
) -> Result<(), String> {
    let writer = model_connections::begin_profile_edit(gui, true)?;
    let mut next = model_connections::document(gui)?;
    let item = next["connections"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|c| c["id"] == id)
        .ok_or("The connection was removed.")?;
    if item["adapterId"] != "openai-codex" {
        return Err("The connection authentication type changed.".into());
    }
    let mut key = item["credentialRef"]
        .as_str()
        .and_then(local_secret_ref_key)
        .unwrap_or(id)
        .to_owned();
    if model_connections::shared_secret(gui, &model_connections::connections(gui)?, id, &key) {
        key = new_runtime_ref("key")?;
    }
    item["credentialRef"] = json!(format!("local-secret:{key}"));
    let value = serde_json::to_string(credential)
        .map_err(|_| "Could not save the authorization credentials.")?;
    let result = model_connections::store_locked(
        &writer,
        gui,
        next,
        [(key.clone(), Some(value))].into(),
        Some(destination),
    );
    // A committed sign-in invalidates old logout requests even if profile
    // installation failed. Refreshing a token keeps the same sign-in.
    if let Err(credential_vault::UpdateError::BeforeCommit(message)) = result {
        return Err(message);
    }
    gui.subscription_logins.remove(&key);
    result.map_err(String::from)
}

fn current_grant(gui: &GuiState, bound: &ModelConnection) -> Result<Credential, String> {
    let current = model_connections::connection(gui, &bound.id)?;
    if current.adapter_id != "openai-codex" || current.credential_ref != bound.credential_ref {
        return Err("Connection credentials changed. Start a new turn.".into());
    }
    let key = current
        .credential_ref
        .as_deref()
        .and_then(local_secret_ref_key)
        .ok_or("Sign in to use this subscription.")?;
    if let Some((revision, reason)) = gui.rejected_subscriptions.get(key) {
        if credential_vault::active_revisions(&gui.paths)?.get(key) == Some(revision) {
            return Err(reason.clone());
        }
    }
    let (raw, revision) = credential_vault::read_with_revision(&gui.paths, key)?
        .ok_or("Sign in to use this subscription.")?;
    let mut credential = decode_credential(&raw)?;
    credential.revision = revision;
    Ok(credential)
}

fn refresh_target<'a>(
    writer: &credential_vault::ModelStoreLock,
    gui: &GuiState,
    bound: &'a ModelConnection,
    previous: &Credential,
) -> Result<Option<&'a str>, String> {
    let key = bound
        .credential_ref
        .as_deref()
        .and_then(local_secret_ref_key)
        .ok_or("Missing connection credential reference.")?;
    model_connections::verify_refresh_connection(writer, &gui.paths, bound)?;
    let current = credential_vault::active_revisions(&gui.paths)?;
    Ok((current.get(key) == Some(&previous.revision)).then_some(key))
}

fn finish_refresh_locked(
    writer: credential_vault::ModelStoreLock,
    gui: &mut GuiState,
    bound: &ModelConnection,
    previous: &Credential,
    result: Result<Value, RefreshFailure>,
) -> Result<Credential, String> {
    let Some(key) = refresh_target(&writer, gui, bound, previous)? else {
        // A later sign-in or rotation supersedes both successes and failures.
        // Re-reading may itself need to acquire the store for migration.
        drop(writer);
        let current = current_grant(gui, bound)?;
        if current.account_id != previous.account_id {
            return Err("The active account binding changed. Start a new turn.".into());
        }
        return if current.expires_at > now_ms() + 60_000 {
            Ok(current)
        } else {
            Err("Authorization changed. Retry this operation.".into())
        };
    };
    let token = result.map_err(|failure| {
        if failure.needs_login {
            gui.rejected_subscriptions.insert(
                key.to_owned(),
                (previous.revision.clone(), failure.message.clone()),
            );
        }
        failure.message
    })?;
    let mut refreshed = credential_from_token(token, Some(previous))?;
    let value = serde_json::to_string(&refreshed)
        .map_err(|_| "Could not save the authorization credentials.")?;
    let epoch = login_epoch(gui, key, &previous.revision).to_owned();
    let committed = credential_vault::rotate(&writer, &gui.paths, key, &previous.revision, value);
    if let Err(credential_vault::UpdateError::BeforeCommit(message)) = committed {
        return Err(message);
    }
    gui.rejected_subscriptions.remove(key);
    refreshed.revision =
        match credential_vault::active_revisions(&gui.paths).and_then(|mut entries| {
            entries
                .remove(key)
                .ok_or_else(|| "The refreshed credentials are unavailable.".to_owned())
        }) {
            Ok(id) => id,
            Err(error) => return committed.map_err(String::from).and(Err(error)),
        };
    gui.subscription_logins
        .insert(key.to_owned(), (refreshed.revision.clone(), epoch));
    committed.map_err(String::from)?;
    Ok(refreshed)
}

async fn finish_refresh(
    gui: &Arc<Mutex<GuiState>>,
    bound: &ModelConnection,
    previous: &Credential,
    result: Result<Value, RefreshFailure>,
) -> Result<Credential, String> {
    // The server may have invalidated the previous token. Keep the response
    // while a writer finishes, without holding GUI state or resending it.
    loop {
        {
            let mut gui = gui.lock().expect("gui state");
            if let Some(writer) = credential_vault::try_lock_model_store(&gui.paths)? {
                return finish_refresh_locked(writer, &mut gui, bound, previous, result);
            }
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

impl AuthService {
    pub(crate) async fn credential(
        &self,
        gui: &Arc<Mutex<GuiState>>,
        bound: &ModelConnection,
        account: Option<&str>,
        client: &reqwest::Client,
    ) -> Result<Credential, String> {
        let _refresh = self.refresh.lock().await;
        let credential = current_grant(&gui.lock().expect("gui state"), bound)?;
        if account.is_some_and(|id| id != credential.account_id) {
            return Err("The active account binding changed. Start a new turn.".into());
        }
        if credential.expires_at > now_ms() + 60_000 {
            return Ok(credential);
        }
        {
            let gui = gui.lock().expect("gui state");
            let writer = credential_vault::lock_model_store(&gui.paths)?;
            refresh_target(&writer, &gui, bound, &credential)?
                .ok_or("Authorization changed. Retry this operation.")?;
        }
        let response = client
            .post(format!("{AUTH_ORIGIN}/oauth/token"))
            .form(&[
                ("grant_type", "refresh_token"),
                ("refresh_token", credential.refresh_token.as_str()),
                ("client_id", CLIENT_ID),
            ])
            .send()
            .await
            .map_err(|e| e.without_url().to_string())?;
        let result = checked_refresh(response).await;
        finish_refresh(gui, bound, &credential, result).await
    }

    // Reserve synchronously under the connection edit lock. Only joining
    // the previous worker needs to wait until after the lock is released.
    fn begin(&self, flow: &AuthFlow) -> impl std::future::Future<Output = StartingFlow<'_>> {
        let start = StartingFlow {
            auth: self,
            id: flow.id.clone(),
        };
        let previous = self.replace_flow(&flow.connection_id, Some(flow));
        async move {
            if let Some(task) = previous {
                let _ = task.await;
            }
            start
        }
    }

    pub(crate) async fn cancel_connection(&self, id: &str) {
        if let Some(task) = self.detach_connection(id) {
            let _ = task.await;
        }
    }

    pub(crate) fn detach_connection(&self, id: &str) -> Option<tokio::task::JoinHandle<()>> {
        self.replace_flow(id, None)
    }

    fn replace_flow(
        &self,
        id: &str,
        next: Option<&AuthFlow>,
    ) -> Option<tokio::task::JoinHandle<()>> {
        let task = {
            let mut flows = self.flows.lock().expect("auth flows");
            let mut task = None;
            flows.retain(|_, flow| {
                if flow.state.connection_id != id {
                    return true;
                }
                task = flow.cancel();
                next.is_none()
            });
            if let Some(flow) = next {
                flows.insert(
                    flow.id.clone(),
                    LiveFlow {
                        state: flow.clone(),
                        task: None,
                    },
                );
            }
            task
        };
        if let Some(task) = &task {
            task.abort();
        }
        task
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct StartAuth {
    connection_id: String,
    method: String,
}

#[derive(Clone)]
struct CallbackState {
    labels: &'static host_labels::HostLabels,
    state: String,
    sender: Arc<Mutex<Option<oneshot::Sender<Result<String, String>>>>>,
}

async fn callback(
    State(state): State<CallbackState>,
    Query(query): Query<HashMap<String, String>>,
) -> (StatusCode, &'static str) {
    if query.get("state") != Some(&state.state) {
        return (StatusCode::BAD_REQUEST, &state.labels.callback_mismatch);
    }
    let code = query
        .get("code")
        .cloned()
        .ok_or_else(|| "Authorization was not completed.".to_owned());
    let received = code.is_ok();
    let delivered = state
        .sender
        .lock()
        .expect("auth callback")
        .take()
        .is_some_and(|sender| sender.send(code).is_ok());
    let message = if received && delivered {
        &state.labels.callback_received
    } else {
        &state.labels.callback_incomplete
    };
    (StatusCode::OK, message)
}

pub(crate) async fn start(
    ReadyState(state): ReadyState,
    Json(input): Json<StartAuth>,
) -> Json<ApiResponse> {
    match start_flow(state, input).await {
        Ok(flow) => ApiResponse::ok(json!(flow)),
        Err(error) => error.response(),
    }
}

enum StartFailure {
    Callback(std::io::Error),
    Other(String),
}

impl From<String> for StartFailure {
    fn from(message: String) -> Self {
        Self::Other(message)
    }
}

impl From<&str> for StartFailure {
    fn from(message: &str) -> Self {
        Self::Other(message.to_owned())
    }
}

impl StartFailure {
    fn response(self) -> Json<ApiResponse> {
        const CODE: &str = "authentication_start_failed";
        match self {
            Self::Callback(error) => ApiResponse::error_with_data(
                CODE,
                format!("Could not listen on OAuth callback port 1455: {error}"),
                json!({"reason": "oauth_callback_bind_failed"}),
            ),
            Self::Other(message) => ApiResponse::error(CODE, message),
        }
    }
}

async fn start_flow(state: AppState, input: StartAuth) -> Result<AuthFlow, StartFailure> {
    if !matches!(input.method.as_str(), "browser" | "deviceCode") {
        return Err("Invalid sign-in method.".into());
    }
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(30))
        .build()
        .map_err(|e| e.to_string())?;
    let mut flow = AuthFlow {
        id: new_runtime_ref("auth")?,
        connection_id: input.connection_id,
        method: input.method,
        status: "pending".into(),
        verification_url: None,
        user_code: None,
        expires_at: now_ms() + LOGIN_LIFETIME.as_millis() as u64,
        error: None,
    };
    let verifier = random_code()?;
    let (labels, destination, reservation) = {
        let _transition = state.local_agent.runtime_transition()?;
        let gui = state.gui.lock().expect("gui state");
        let connection = model_connections::connection(&gui, &flow.connection_id)?;
        if connection.adapter_id != "openai-codex" {
            return Err("This connection does not support subscription sign-in.".into());
        }
        let labels = host_labels::for_settings(&gui.user_settings);
        let destination = credential_vault::Storage::for_login(&gui.paths)?;
        drop(gui);
        (labels, destination, state.model_auth.begin(&flow))
    };
    let start = reservation.await;
    let mut listener = None;
    let mut callback_rx = None;
    let mut callback_app = None;
    let mut device_id = None;
    let mut interval = 5;
    if flow.method == "browser" {
        let tcp = tokio::net::TcpListener::bind(("127.0.0.1", 1455))
            .await
            .map_err(StartFailure::Callback)?;
        let nonce = random_code()?;
        let (sender, receiver) = oneshot::channel();
        callback_app = Some(
            Router::new()
                .route("/auth/callback", axum::routing::get(callback))
                .with_state(CallbackState {
                    labels,
                    state: nonce.clone(),
                    sender: Arc::new(Mutex::new(Some(sender))),
                }),
        );
        listener = Some(tcp);
        callback_rx = Some(receiver);
        let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
        let mut url = reqwest::Url::parse(&format!("{AUTH_ORIGIN}/oauth/authorize"))
            .map_err(|e| e.to_string())?;
        url.query_pairs_mut().extend_pairs([
            ("response_type", "code"),
            ("client_id", CLIENT_ID),
            ("redirect_uri", REDIRECT),
            ("scope", "openid profile email offline_access"),
            ("state", &nonce),
            ("code_challenge", &challenge),
            ("code_challenge_method", "S256"),
            ("id_token_add_organizations", "true"),
            ("codex_cli_simplified_flow", "true"),
            ("originator", "achbit"),
        ]);
        flow.verification_url = Some(url.into());
    } else {
        let response = client
            .post(format!("{AUTH_ORIGIN}/api/accounts/deviceauth/usercode"))
            .json(&json!({"client_id":CLIENT_ID}))
            .send()
            .await
            .map_err(|e| e.without_url().to_string())?;
        let value = checked_json(response).await?;
        device_id = Some(
            value["device_auth_id"]
                .as_str()
                .ok_or("Missing device ID in the authorization response.")?
                .to_owned(),
        );
        flow.user_code = Some(
            value["user_code"]
                .as_str()
                .ok_or("Missing device code in the authorization response.")?
                .to_owned(),
        );
        interval = value["interval"]
            .as_u64()
            .or_else(|| value["interval"].as_str().and_then(|s| s.parse().ok()))
            .ok_or("Missing polling interval in the authorization response.")?
            .max(1);
        flow.verification_url = Some(format!("{AUTH_ORIGIN}/codex/device"));
    }
    let task_flow = flow.clone();
    let weak_auth = Arc::downgrade(&state.model_auth);
    let gui = state.gui.clone();
    start.launch(&flow, async move {
        let operation = async {
            if let (Some(listener), Some(app), Some(receiver)) =
                (listener, callback_app, callback_rx)
            {
                let server = axum::serve(listener, app).into_future();
                let code = tokio::select! {
                    result = receiver => result.map_err(|_| "The authorization callback was closed.".to_owned())??,
                    result = server => return Err(format!("The authorization callback service stopped: {result:?}")),
                };
                exchange(&client, &code, &verifier, REDIRECT).await
            } else {
                loop {
                    tokio::time::sleep(Duration::from_secs(interval)).await;
                    let response = client
                        .post(format!("{AUTH_ORIGIN}/api/accounts/deviceauth/token"))
                        .json(
                            &json!({"device_auth_id": device_id, "user_code": task_flow.user_code}),
                        )
                        .send()
                        .await
                        .map_err(|e| e.without_url().to_string())?;
                    if matches!(response.status().as_u16(), 403 | 404) {
                        continue;
                    }
                    if response.status().is_success() {
                        let value = checked_json(response).await?;
                        let code = value["authorization_code"]
                            .as_str()
                            .ok_or("Missing authorization code.")?;
                        let verifier = value["code_verifier"]
                            .as_str()
                            .ok_or("Missing authorization verifier.")?;
                        return exchange(&client, code, verifier, DEVICE_REDIRECT).await;
                    }
                    let status = response.status();
                    let value: Value = response.json().await.map_err(|_| {
                        format!("Device code authentication failed (HTTP {status}).")
                    })?;
                    let code = value["error"]
                        .as_str()
                        .or_else(|| value["error"]["code"].as_str());
                    match code {
                        Some("deviceauth_authorization_pending") => continue,
                        Some("slow_down") => {
                            interval += 5;
                            continue;
                        }
                        _ => {
                            return Err(format!(
                                "Device code authentication failed (HTTP {status})."
                            ))
                        }
                    }
                }
            }
        };
        let result = tokio::time::timeout(LOGIN_LIFETIME, operation)
            .await
            .unwrap_or_else(|_| Err("Sign-in expired. Please start again.".into()));
        if let Some(auth) = weak_auth.upgrade() {
            let mut flows = auth.flows.lock().expect("auth flows");
            if let Some(flow) = flows
                .get_mut(&task_flow.id)
                .filter(|f| f.state.status == "pending")
            {
                let result = result.and_then(|credential| {
                    save_login(
                        &mut gui.lock().expect("gui state"),
                        &task_flow.connection_id,
                        &credential,
                        destination,
                    )
                });
                match result {
                    Ok(()) => flow.state.status = "complete".into(),
                    Err(error) => {
                        flow.state.status = "failed".into();
                        flow.state.error = Some(error);
                    }
                }
            }
        }
    })?;
    Ok(flow)
}

pub(crate) async fn read(
    ReadyState(state): ReadyState,
    Path(id): Path<String>,
) -> Json<ApiResponse> {
    match state.model_auth.flows.lock().expect("auth flows").get(&id) {
        Some(flow) => ApiResponse::ok(json!(flow.state)),
        None => ApiResponse::error(
            "auth_flow_missing",
            "The sign-in flow no longer exists or was replaced.",
        ),
    }
}

pub(crate) async fn cancel(
    ReadyState(state): ReadyState,
    Path(id): Path<String>,
) -> Json<ApiResponse> {
    let result = {
        let mut flows = state.model_auth.flows.lock().expect("auth flows");
        flows.get_mut(&id).map(|flow| {
            let task = flow.cancel();
            (flow.state.clone(), task)
        })
    };
    match result {
        Some((flow, task)) => {
            if let Some(task) = task {
                task.abort();
                let _ = task.await;
            }
            ApiResponse::ok(json!(flow))
        }
        None => ApiResponse::error("auth_flow_missing", "Sign-in flow not found."),
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct LogoutTarget {
    expected_binding: String,
}

fn binding_changed() -> Json<ApiResponse> {
    ApiResponse::error(
        "subscription_binding_changed",
        "Subscription sign-in changed. Check the current status and try again.",
    )
}

pub(crate) async fn logout(
    ReadyState(state): ReadyState,
    Path(id): Path<String>,
    body: axum::body::Bytes,
) -> Json<ApiResponse> {
    // CLI logout explicitly clears a connection. A GUI request, even the {}
    // sent by older versions, must identify the sign-in the user saw.
    let target = if body.is_empty() {
        state.model_auth.cancel_connection(&id).await;
        None
    } else {
        let Ok(target) = serde_json::from_slice::<LogoutTarget>(&body) else {
            return binding_changed();
        };
        Some(target)
    };
    let _refresh = state.model_auth.refresh.lock().await;
    // Same lock order as login completion. Do not cancel a different pending flow.
    let flows = state.model_auth.flows.lock().expect("auth flows");
    if target.is_some()
        && flows
            .values()
            .any(|flow| flow.state.connection_id == id && flow.state.status == "pending")
    {
        return binding_changed();
    }
    let mut gui = state.gui.lock().expect("gui state");
    clear_login(&mut gui, &id, target)
}

fn clear_login(gui: &mut GuiState, id: &str, target: Option<LogoutTarget>) -> Json<ApiResponse> {
    let connection = match model_connections::connection(gui, id) {
        Ok(connection) => connection,
        Err(error) => return ApiResponse::error("logout_failed", error),
    };
    let writer = match model_connections::begin_profile_edit(gui, true) {
        Ok(writer) => writer,
        Err(error) => return ApiResponse::error("logout_failed", error),
    };
    if let Some(target) = target {
        if subscription_binding(gui, &connection).as_deref()
            != Some(target.expected_binding.as_str())
        {
            return binding_changed();
        }
    }
    let result = (|| -> Result<(), String> {
        let mut next = model_connections::document(gui)?;
        let mut changes = crate::credential_vault::Changes::new();
        if let Some(key) = connection
            .credential_ref
            .as_deref()
            .and_then(local_secret_ref_key)
        {
            if !model_connections::shared_secret(
                gui,
                &model_connections::connections(gui)?,
                id,
                key,
            ) {
                changes.insert(key.to_owned(), None);
            }
        }
        if let Some(item) = next["connections"]
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .find(|c| c["id"] == id)
        {
            item.as_object_mut().unwrap().remove("credentialRef");
        }
        model_connections::store_locked(&writer, gui, next, changes, None).map_err(String::from)
    })();
    match result {
        Ok(()) => ApiResponse::ok(json!({})),
        Err(error) => ApiResponse::error("logout_failed", error),
    }
}

pub(crate) async fn quota(
    ReadyState(state): ReadyState,
    Path(id): Path<String>,
) -> Json<ApiResponse> {
    match read_quota(&state, &id).await {
        Ok(value) => ApiResponse::ok(value),
        Err(error) => ApiResponse::error("quota_read_failed", error),
    }
}

async fn read_quota(state: &AppState, id: &str) -> Result<Value, String> {
    let connection = model_connections::connection(&state.gui.lock().expect("gui state"), id)?;
    if connection.adapter_id != "openai-codex" {
        return Err("This service does not support plan limits.".into());
    }
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(20))
        .build()
        .map_err(|e| e.to_string())?;
    let credential = state
        .model_auth
        .credential(&state.gui, &connection, None, &client)
        .await?;
    let response = client
        .get("https://chatgpt.com/backend-api/wham/usage")
        .bearer_auth(credential.access_token)
        .header("ChatGPT-Account-Id", credential.account_id)
        .send()
        .await
        .map_err(|e| e.without_url().to_string())?;
    let status = response.status();
    if !status.is_success() {
        return Err(format!("Could not read plan limits (HTTP {status})."));
    }
    let raw: Value = response
        .json()
        .await
        .map_err(|_| "Invalid plan limits response.")?;
    let mut windows = Vec::new();
    append_windows(&mut windows, "codex", "Codex", &raw["rate_limit"])?;
    if let Some(additional) = raw["additional_rate_limits"].as_array() {
        for limit in additional {
            let id = limit["metered_feature"]
                .as_str()
                .ok_or("Missing limit category ID.")?;
            append_windows(
                &mut windows,
                id,
                limit["limit_name"].as_str().unwrap_or(id),
                &limit["rate_limit"],
            )?;
        }
    }
    if windows.is_empty() {
        return Err("The provider returned no available usage windows.".into());
    }
    let mut result = json!({"connectionId": id, "capturedAt": now_ms(), "windows":windows});
    if raw["credits"]["has_credits"].as_bool() == Some(true) {
        result["credits"] =
            json!({"unlimited": raw["credits"]["unlimited"], "balance":raw["credits"]["balance"]});
    }
    Ok(result)
}

fn append_windows(
    output: &mut Vec<Value>,
    id: &str,
    label: &str,
    limit: &Value,
) -> Result<(), String> {
    for name in ["primary_window", "secondary_window"] {
        let window = &limit[name];
        if window.is_null() {
            continue;
        }
        let used = window["used_percent"]
            .as_f64()
            .filter(|n| n.is_finite() && (0.0..=100.0).contains(n))
            .ok_or("Invalid usage percentage.")?;
        let duration = window["limit_window_seconds"]
            .as_u64()
            .filter(|n| *n > 0)
            .ok_or("Invalid usage window.")?;
        let mut value = json!({"id":format!("{id}:{name}"), "label":label, "usedPercent":used, "windowDurationSeconds":duration});
        if let Some(reset) = window["reset_at"].as_u64() {
            value["resetsAt"] = json!(reset * 1000);
        }
        output.push(value);
    }
    Ok(())
}

/// Refresh only the credential; connection, model and account remain bound to the run.
pub(crate) async fn authorize(
    state: &AppState,
    profile: &mut ResolvedLlmProfile,
) -> Result<(), String> {
    if profile.connection.credential_kind == "oauth" {
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(30))
            .build()
            .map_err(|e| e.to_string())?;
        let credential = state
            .model_auth
            .credential(
                &state.gui,
                &profile.connection,
                profile.account_id.as_deref(),
                &client,
            )
            .await?;
        profile.api_key = Some(credential.access_token);
    }
    Ok(())
}
