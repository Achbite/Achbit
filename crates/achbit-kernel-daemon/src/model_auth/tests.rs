use super::*;

#[test]
fn only_callback_bind_failure_reports_the_listener_reason() {
    let response = StartFailure::Callback(std::io::Error::from(std::io::ErrorKind::AddrInUse))
        .response()
        .0;
    assert_eq!(
        response.error.as_deref(),
        Some("authentication_start_failed")
    );
    assert_eq!(
        response.data.unwrap()["reason"],
        "oauth_callback_bind_failed"
    );
    let detail = response.message.unwrap();
    assert!(detail.contains("1455") && detail.is_ascii(), "{detail}");
    let other = StartFailure::from("Invalid sign-in method.").response().0;
    assert_eq!(other.error.as_deref(), Some("authentication_start_failed"));
    assert!(other.data.is_none());
}

fn refresh_response(status: u16, body: Value) -> reqwest::Response {
    axum::http::Response::builder()
        .status(status)
        .body(body.to_string())
        .unwrap()
        .into()
}

#[tokio::test]
async fn refresh_rejection_is_actionable_and_does_not_echo_server_details() {
    let failure = checked_refresh(refresh_response(
        401,
        json!({"error":{"code":"refresh_token_reused", "message":"private response"}}),
    ))
    .await
    .unwrap_err();
    assert!(failure.needs_login);
    let result = failure.message;
    assert!(result.contains("401"), "{result}");
    assert!(result.contains("sign in again"), "{result}");
    assert!(result.contains("refresh_token_reused"), "{result}");
    assert!(!result.contains("private response"));
}

#[tokio::test]
async fn transient_or_unrecognized_failures_do_not_invalidate_login() {
    for (status, body) in [
        (401, json!({"error":{"code":"private response"}})),
        (429, json!({"error":"invalid_grant"})),
        (503, json!({"error":{"code":"refresh_token_expired"}})),
        (403, json!({"error":"access_denied"})),
    ] {
        let failure = checked_refresh(refresh_response(status, body))
            .await
            .unwrap_err();
        assert!(!failure.needs_login);
        assert!(failure.message.contains(&status.to_string()));
        assert!(!failure.message.contains("private response"));
    }
    assert!(
        checked_refresh(refresh_response(400, json!({"error":"invalid_grant"})))
            .await
            .unwrap_err()
            .needs_login
    );
}

fn sign_in(gui: &mut GuiState, id: &str, credential: &Credential) {
    let storage = credential_vault::Storage::for_login(&gui.paths).unwrap();
    save_login(gui, id, credential, storage).unwrap();
}

fn apply_refresh(
    gui: &mut GuiState,
    bound: &ModelConnection,
    previous: &Credential,
    result: Result<Value, RefreshFailure>,
) -> Result<Credential, String> {
    let writer = credential_vault::lock_model_store(&gui.paths)?;
    finish_refresh_locked(writer, gui, bound, previous, result)
}

fn fixture() -> (tempfile::TempDir, GuiState, ModelConnection, Credential) {
    let root = tempfile::tempdir().unwrap();
    let mut gui = GuiState::open_at(root.path()).unwrap();
    let mut profiles = crate::llm_profiles::fixture_profiles();
    profiles["connections"][0] = json!({
        "id":"connection:fixture", "name":"Codex","adapterId":"openai-codex",
        "billingMode":"subscription","baseUrl":"https://chatgpt.com/backend-api/codex",
        "credentialKind":"oauth"
    });
    profiles["profiles"][0]["model"] = json!("gpt-6.3-astra");
    model_connections::store(&mut gui, profiles, None).unwrap();
    let previous = Credential {
        revision: String::new(),
        access_token: "test-old".into(),
        refresh_token: "test-before".into(),
        account_id: "example".into(),
        expires_at: 0,
        label: "fixture".into(),
        plan: None,
    };
    sign_in(&mut gui, "connection:fixture", &previous);
    let bound = model_connections::connection(&gui, "connection:fixture").unwrap();
    let previous = current_grant(&gui, &bound).unwrap();
    (root, gui, bound, previous)
}

#[tokio::test]
async fn a_rejected_subscription_is_recoverable_without_deleting_the_saved_login() {
    let (_root, mut gui, bound, previous) = fixture();
    let failure = checked_refresh(refresh_response(
        401,
        json!({"error":{"code":"refresh_token_expired"}}),
    ))
    .await;
    assert!(apply_refresh(&mut gui, &bound, &previous, failure).is_err());
    assert_eq!(
        model_connections::summary(&gui).unwrap()["connections"][0]["authStatus"],
        "needsLogin"
    );
    assert!(model_connections::read_secret(&gui, &bound)
        .unwrap()
        .is_some());
    assert!(current_grant(&gui, &bound)
        .err()
        .unwrap()
        .contains("refresh_token_expired"));
    let same = model_connections::document(&gui).unwrap();
    model_connections::store(&mut gui, same, None).unwrap();
    assert!(current_grant(&gui, &bound).is_err());

    let new = Credential {
        refresh_token: "test-after".into(),
        expires_at: now_ms() + 600_000,
        ..previous.clone()
    };
    sign_in(&mut gui, &bound.id, &new);
    assert_eq!(
        model_connections::summary(&gui).unwrap()["connections"][0]["authStatus"],
        "ready"
    );
    let gui = Arc::new(Mutex::new(gui));
    assert!(AuthService::default()
        .credential(&gui, &bound, Some("example"), &reqwest::Client::new())
        .await
        .is_ok());
}

#[tokio::test]
async fn a_rotated_grant_is_saved_for_the_next_host_and_a_late_failure_cannot_reject_it() {
    let (root, mut gui, bound, previous) = fixture();
    let binding = subscription_binding(&gui, &bound).unwrap();
    let claims = json!({"https://api.openai.com/auth": {"chatgpt_account_id":"example"}});
    let access = format!(
        "fixture.{}.fixture",
        URL_SAFE_NO_PAD.encode(claims.to_string())
    );
    let result = checked_refresh(refresh_response(
        200,
        json!({
            "access_token": access, "refresh_token": "test-rotated", "expires_in": 3600
        }),
    ))
    .await;
    let next = apply_refresh(&mut gui, &bound, &previous, result).unwrap();
    assert_eq!(subscription_binding(&gui, &bound).unwrap(), binding);
    assert_eq!(next.refresh_token, "test-rotated");
    assert_eq!(next.label, previous.label);
    drop(gui);
    let mut gui = GuiState::open_at(root.path()).unwrap();
    assert_ne!(subscription_binding(&gui, &bound).unwrap(), binding);
    let late = checked_refresh(refresh_response(
        401,
        json!({"error":{"code":"refresh_token_reused"}}),
    ))
    .await;
    let selected = apply_refresh(&mut gui, &bound, &previous, late).unwrap();
    assert_eq!(selected.access_token, access);
    assert_eq!(
        current_grant(&gui, &bound).unwrap().refresh_token,
        "test-rotated"
    );
}

#[tokio::test]
async fn late_refresh_cannot_replace_or_reject_a_new_sign_in() {
    let (_root, mut gui, bound, previous) = fixture();
    let mut new = Credential {
        refresh_token: "test-after".into(),
        expires_at: now_ms() + 600_000,
        ..previous.clone()
    };
    sign_in(&mut gui, &bound.id, &new);
    let rejected = checked_refresh(refresh_response(401, json!({"error":"invalid_grant"}))).await;
    let result = apply_refresh(&mut gui, &bound, &previous, rejected).unwrap();
    assert_eq!(result.refresh_token, "test-after");
    assert!(gui.rejected_subscriptions.is_empty());
    new.account_id = "other".into();
    sign_in(&mut gui, &bound.id, &new);
    assert!(apply_refresh(&mut gui, &bound, &previous, Ok(json!({})))
        .err()
        .unwrap()
        .contains("account binding"));
    assert_eq!(current_grant(&gui, &bound).unwrap().account_id, "other");
}

#[cfg(target_os = "linux")]
#[test]
fn sign_in_and_refresh_stay_in_the_checked_store_when_the_preference_changes() {
    use achbit_host_connection::credential_mode::CredentialMode;
    for (initial, changed, after_restart) in [
        (CredentialMode::File, CredentialMode::Ephemeral, "ready"),
        (
            CredentialMode::Ephemeral,
            CredentialMode::File,
            "needsLogin",
        ),
    ] {
        let (root, mut gui, bound, previous) = fixture();
        initial.save(&gui.paths.directories.data_dir).unwrap();
        let checked = credential_vault::Storage::for_login(&gui.paths).unwrap();
        changed.save(&gui.paths.directories.data_dir).unwrap();
        save_login(&mut gui, &bound.id, &previous, checked).unwrap();
        let previous = current_grant(&gui, &bound).unwrap();
        let claims = json!({"https://api.openai.com/auth":{"chatgpt_account_id":"example"}});
        let token = json!({
            "access_token":format!("fixture.{}.fixture", URL_SAFE_NO_PAD.encode(claims.to_string())),
            "refresh_token":"rotated-fixture","expires_in":3600
        });
        apply_refresh(&mut gui, &bound, &previous, Ok(token)).unwrap();
        assert_eq!(
            current_grant(&gui, &bound).unwrap().refresh_token,
            "rotated-fixture"
        );
        drop(gui);
        let gui = GuiState::open_at(root.path()).unwrap();
        assert_eq!(
            model_connections::summary(&gui).unwrap()["connections"][0]["authStatus"],
            after_restart
        );
        if initial == CredentialMode::File {
            assert_eq!(
                current_grant(&gui, &bound).unwrap().refresh_token,
                "rotated-fixture"
            );
        } else {
            assert!(current_grant(&gui, &bound).is_err());
            assert!(!gui
                .paths
                .directories
                .data_dir
                .join("model-credentials.key")
                .exists());
        }
    }
}

#[tokio::test]
async fn browser_callback_uses_the_selected_locale_without_claiming_login_success() {
    for lang in ["zh-CN", "en-US"] {
        let labels = host_labels::for_settings(&json!({"workbench.language":lang}));
        let (sender, receiver) = oneshot::channel();
        let state = CallbackState {
            labels,
            state: "expected".into(),
            sender: Arc::new(Mutex::new(Some(sender))),
        };
        let wrong = callback(State(state.clone()), Query(HashMap::new())).await;
        assert_eq!(
            wrong,
            (StatusCode::BAD_REQUEST, labels.callback_mismatch.as_str())
        );
        let input = HashMap::from([
            ("state".into(), "expected".into()),
            ("code".into(), "fixture".into()),
        ]);
        let accepted = callback(State(state.clone()), Query(input.clone())).await;
        assert_eq!(accepted.1, labels.callback_received);
        assert!(accepted.1.contains(if lang == "en-US" {
            "check sign-in status"
        } else {
            "查看登录结果"
        }));
        assert_eq!(receiver.await.unwrap().unwrap(), "fixture");
        assert_eq!(
            callback(State(state), Query(input)).await.1,
            labels.callback_incomplete
        );
    }
}

#[test]
fn signing_in_again_replaces_the_binding_even_when_the_reference_and_label_match() {
    let (_root, mut gui, bound, previous) = fixture();
    let before = model_connections::summary(&gui).unwrap()["connections"][0].clone();
    let replacement = Credential {
        account_id: "second".into(),
        refresh_token: "test-new-login".into(),
        ..previous
    };
    sign_in(&mut gui, &bound.id, &replacement);
    assert_eq!(current_grant(&gui, &bound).unwrap().account_id, "second");
    let after = model_connections::summary(&gui).unwrap()["connections"][0].clone();
    assert_eq!(before["credentialRef"], after["credentialRef"]);
    assert_ne!(before["subscriptionBinding"], after["subscriptionBinding"]);
    let target = |snapshot: &Value| {
        Some(LogoutTarget {
            expected_binding: snapshot["subscriptionBinding"].as_str().unwrap().to_owned(),
        })
    };
    let stale = clear_login(&mut gui, &bound.id, target(&before));
    assert_eq!(stale.error.as_deref(), Some("subscription_binding_changed"));
    assert_eq!(current_grant(&gui, &bound).unwrap().account_id, "second");
    assert!(clear_login(&mut gui, &bound.id, target(&after)).ok);
    assert!(gui.subscription_logins.is_empty());
    assert!(model_connections::read_secret(&gui, &bound)
        .unwrap()
        .is_none());
}

#[test]
fn committed_login_rejects_stale_logout_even_when_profile_install_fails() {
    let (_root, mut gui, bound, previous) = fixture();
    let storage = credential_vault::Storage::for_login(&gui.paths).unwrap();
    let before = subscription_binding(&gui, &bound).unwrap();
    let replacement = Credential {
        account_id: "second".into(),
        refresh_token: "test-new-login".into(),
        ..previous.clone()
    };
    let path = gui.paths.llm_profiles_path.clone();
    let saved = path.with_extension("saved");
    std::fs::rename(&path, &saved).unwrap();
    std::fs::create_dir(&path).unwrap();
    let failure = save_login(&mut gui, &bound.id, &replacement, storage).unwrap_err();
    assert!(!failure.is_empty());
    assert_eq!(current_grant(&gui, &bound).unwrap().account_id, "second");
    let after = subscription_binding(&gui, &bound).unwrap();

    // Replaying the pending profile blocks this next attempt before it can commit.
    assert!(save_login(&mut gui, &bound.id, &previous, storage).is_err());
    assert_eq!(subscription_binding(&gui, &bound).unwrap(), after);
    assert_eq!(current_grant(&gui, &bound).unwrap().account_id, "second");
    std::fs::remove_dir(&path).unwrap();
    std::fs::rename(saved, &path).unwrap();

    let target = |expected_binding| Some(LogoutTarget { expected_binding });
    let stale = clear_login(&mut gui, &bound.id, target(before));
    assert_eq!(stale.error.as_deref(), Some("subscription_binding_changed"));
    assert_eq!(current_grant(&gui, &bound).unwrap().account_id, "second");
    assert!(clear_login(&mut gui, &bound.id, target(after)).ok);
}

fn device_flow(id: &str, connection: &str) -> AuthFlow {
    AuthFlow {
        id: id.into(),
        connection_id: connection.into(),
        method: "deviceCode".into(),
        status: "pending".into(),
        verification_url: None,
        user_code: None,
        expires_at: now_ms() + 60_000,
        error: None,
    }
}

#[tokio::test]
async fn a_late_device_code_cannot_displace_the_newer_login_or_start_polling() {
    let auth = AuthService::default();
    let old = device_flow("old", "subscription");
    let mut new = device_flow("new", "subscription");
    let early = auth.begin(&old).await;
    let latest = auth.begin(&new).await;
    new.user_code = Some("new-code".into());
    let (tx, rx) = oneshot::channel::<()>();
    assert!(latest
        .launch(&new, async move {
            let _ = rx.await;
        })
        .is_ok());
    let (stale, attempted) = oneshot::channel();
    assert!(early
        .launch(&old, async move {
            let _ = stale.send(());
        })
        .is_err());
    assert!(attempted.await.is_err());
    {
        let flows = auth.flows.lock().unwrap();
        assert_eq!(flows.len(), 1);
        assert_eq!(flows["new"].state.user_code.as_deref(), Some("new-code"));
    }
    assert!(!tx.is_closed());
    auth.cancel_connection("subscription").await;
    assert!(tx.is_closed());
}

#[tokio::test]
async fn abandoned_and_cancelled_starts_do_not_block_or_restart_a_login() {
    let auth = AuthService::default();
    let cancelled = device_flow("cancelled", "one");
    let other = device_flow("other", "two");
    let first = auth.begin(&cancelled).await;
    let unrelated = auth.begin(&other).await;
    auth.cancel_connection("one").await;
    assert!(first.launch(&cancelled, async {}).is_err());
    assert!(unrelated.launch(&other, async {}).is_ok());

    drop(auth.begin(&device_flow("failed", "one")).await);
    let flows = auth.flows.lock().unwrap();
    assert!(!flows.contains_key("failed"));
    assert!(flows.contains_key("other"));
}

#[tokio::test]
async fn a_committed_deletion_invalidates_pending_sign_in_before_id_reuse() {
    let (_root, mut gui, bound, credential) = fixture();
    let mut spare = bound.clone();
    spare.id = "subscription:other".into();
    spare.name = "Other".into();
    spare.credential_ref = None;
    let mut doc = model_connections::document(&gui).unwrap();
    doc["connections"]
        .as_array_mut()
        .unwrap()
        .push(json!(spare));
    model_connections::store(&mut gui, doc, None).unwrap();
    sign_in(&mut gui, &spare.id, &credential);
    let current = model_connections::connection(&gui, &spare.id).unwrap();
    let path = gui.paths.llm_profiles_path.clone();
    let gui = Mutex::new(gui);
    let auth = AuthService::default();
    let pending = device_flow("pending", &spare.id);
    // No poll yet. A deletion can win the transition lock before the join runs.
    let reservation = auth.begin(&pending);
    assert!(auth.flows.lock().unwrap().contains_key("pending"));
    let edit =
        |args| model_connections::publish_edit(&gui, &auth, serde_json::from_value(args).unwrap());
    let remove = |expected: &ModelConnection| {
        edit(json!({"removeConnectionId":spare.id,"expectedConnection":expected}))
    };
    assert_eq!(
        remove(&spare).0.error.as_deref(),
        Some("connection_changed")
    );
    assert_eq!(
        auth.flows.lock().unwrap()["pending"].state.status,
        "pending"
    );
    let saved = path.with_extension("saved");
    std::fs::rename(&path, &saved).unwrap();
    std::fs::create_dir(&path).unwrap();
    let failure = remove(&current).0;
    assert_eq!(failure.error.as_deref(), Some("connection_save_failed"));
    assert!(failure.message.as_ref().is_some_and(|s| !s.is_empty()));
    assert!(model_connections::connection(&gui.lock().unwrap(), &spare.id).is_err());
    std::fs::remove_dir(&path).unwrap();
    std::fs::rename(saved, path).unwrap();
    assert!(
        edit(json!({"connection":spare,"expectedConnection":null}))
            .0
            .ok
    );
    let start = reservation.await;
    assert!(start.launch(&pending, async {}).is_err());
    assert_eq!(
        auth.flows.lock().unwrap()["pending"].state.status,
        "cancelled"
    );
    let active = device_flow("active", &spare.id);
    let (tx, rx) = oneshot::channel::<()>();
    assert!(auth
        .begin(&active)
        .await
        .launch(&active, async move {
            let _ = rx.await;
        })
        .is_ok());
    let (response, worker) = remove(&spare);
    assert!(response.ok);
    assert!(worker.unwrap().await.unwrap_err().is_cancelled());
    assert!(tx.is_closed());
}

fn open_other_data_root(gui: &GuiState) -> GuiState {
    let mut paths = gui.paths.directories.clone();
    paths.data_dir = paths.data_dir.with_file_name("other-data");
    GuiState::open_in(&paths).unwrap()
}

#[test]
fn shared_config_relogin_rejects_another_hosts_stale_logout() {
    let (_root, mut first, bound, previous) = fixture();
    let target = LogoutTarget {
        expected_binding: subscription_binding(&first, &bound).unwrap(),
    };
    let stale_binding = target.expected_binding.clone();
    let old_revision = credential_vault::active_revisions(&first.paths)
        .unwrap()
        .into_values()
        .next()
        .unwrap();
    let mut second = open_other_data_root(&first);
    let replacement = Credential {
        refresh_token: "other-login".into(),
        ..previous
    };
    sign_in(&mut second, &bound.id, &replacement);
    assert_eq!(
        model_connections::document(&first).unwrap(),
        model_connections::document(&second).unwrap()
    );
    let stale = clear_login(&mut first, &bound.id, Some(target));
    assert_eq!(stale.error.as_deref(), Some("subscription_binding_changed"));
    let writer = credential_vault::lock_model_store(&first.paths).unwrap();
    let key = local_secret_ref_key(bound.credential_ref.as_deref().unwrap()).unwrap();
    assert!(credential_vault::rotate(
        &writer,
        &first.paths,
        key,
        &old_revision,
        serde_json::to_string(&replacement).unwrap()
    )
    .is_err());
    drop(writer);
    assert_eq!(
        current_grant(&second, &bound).unwrap().refresh_token,
        "other-login"
    );
    let fresh = subscription_binding(&first, &bound).unwrap();
    assert_ne!(fresh, stale_binding);
    assert!(
        clear_login(
            &mut first,
            &bound.id,
            Some(LogoutTarget {
                expected_binding: fresh
            })
        )
        .ok
    );
    assert!(current_grant(&second, &bound).is_err());
}

#[test]
fn shared_config_relogin_preserves_another_connections_grant() {
    let (_root, mut gui, bound, previous) = fixture();
    let mut profiles = model_connections::document(&gui).unwrap();
    let mut other = bound.clone();
    other.id = "connection:other".into();
    profiles["connections"]
        .as_array_mut()
        .unwrap()
        .push(json!(other));
    model_connections::store(&mut gui, profiles, None).unwrap();
    sign_in(
        &mut gui,
        &bound.id,
        &Credential {
            refresh_token: "replacement".into(),
            ..previous.clone()
        },
    );
    assert_eq!(
        current_grant(&gui, &other).unwrap().refresh_token,
        previous.refresh_token
    );
    let current = model_connections::connection(&gui, &bound.id).unwrap();
    assert_ne!(current.credential_ref, other.credential_ref);
    assert_eq!(
        current_grant(&gui, &current).unwrap().refresh_token,
        "replacement"
    );
    assert!(clear_login(&mut gui, &bound.id, None).ok);
    assert_eq!(
        current_grant(&gui, &other).unwrap().refresh_token,
        previous.refresh_token
    );
}

#[cfg(target_os = "linux")]
#[test]
fn shared_config_other_host_startup_keeps_the_active_hosts_ephemeral_login_private() {
    let (root, mut first, bound, previous) = fixture();
    save_login(
        &mut first,
        &bound.id,
        &previous,
        credential_vault::Storage::Ephemeral,
    )
    .unwrap();
    let second = open_other_data_root(&first);
    assert_eq!(
        current_grant(&first, &bound).unwrap().refresh_token,
        previous.refresh_token
    );
    assert!(current_grant(&second, &bound).is_err());
    assert_eq!(
        model_connections::summary(&second).unwrap()["connections"][0]["authStatus"],
        "needsLogin"
    );
    drop(second);
    drop(first);
    let reopened = GuiState::open_at(root.path()).unwrap();
    assert!(current_grant(&reopened, &bound).is_err());
    assert_eq!(
        model_connections::summary(&reopened).unwrap()["connections"][0]["authStatus"],
        "needsLogin"
    );
}

#[test]
fn shared_config_relogin_supersedes_a_previous_refresh_rejection() {
    let (_root, mut first, bound, previous) = fixture();
    let mut second = open_other_data_root(&first);
    let failure = RefreshFailure {
        message: "fixture rejection".into(),
        needs_login: true,
    };
    assert!(apply_refresh(&mut first, &bound, &previous, Err(failure)).is_err());
    assert_eq!(
        model_connections::summary(&first).unwrap()["connections"][0]["authStatus"],
        "needsLogin"
    );
    sign_in(&mut second, &bound.id, &previous);
    assert_eq!(
        model_connections::summary(&first).unwrap()["connections"][0]["authStatus"],
        "ready"
    );
    assert!(current_grant(&first, &bound).is_ok());
}

fn rotation_response() -> Value {
    let claims = json!({"https://api.openai.com/auth": {"chatgpt_account_id":"example"}});
    json!({
        "access_token":format!("fixture.{}.fixture", URL_SAFE_NO_PAD.encode(claims.to_string())),
        "refresh_token":"rotated-fixture", "expires_in": 3600
    })
}

#[test]
fn shared_config_refresh_preserves_another_hosts_profile_edits() {
    let (_root, mut first, bound, previous) = fixture();
    let mut second = open_other_data_root(&first);
    let mut profiles = model_connections::document(&second).unwrap();
    profiles["profiles"][0]["name"] = json!("Another Host");
    let mut alternate = profiles["profiles"][0].clone();
    alternate["id"] = json!("model:other");
    alternate["name"] = json!("New Default");
    profiles["profiles"].as_array_mut().unwrap().push(alternate);
    profiles["defaultProfileId"] = json!("model:other");
    model_connections::store(&mut second, profiles, None).unwrap();
    let saved = std::fs::read(&second.paths.llm_profiles_path).unwrap();
    apply_refresh(&mut first, &bound, &previous, Ok(rotation_response())).unwrap();
    assert_eq!(
        std::fs::read(&second.paths.llm_profiles_path).unwrap(),
        saved
    );
    assert_eq!(
        current_grant(&second, &bound).unwrap().refresh_token,
        "rotated-fixture"
    );
}

#[test]
fn shared_config_refresh_cannot_replace_or_reject_an_identical_new_login() {
    for result in [
        Ok(rotation_response()),
        Err(RefreshFailure {
            message: "late rejection".into(),
            needs_login: true,
        }),
    ] {
        let (_root, mut first, bound, previous) = fixture();
        let mut second = open_other_data_root(&first);
        sign_in(&mut second, &bound.id, &previous);
        let replacement = subscription_binding(&second, &bound).unwrap();
        assert!(apply_refresh(&mut first, &bound, &previous, result).is_err());
        assert!(first.rejected_subscriptions.is_empty());
        assert_eq!(subscription_binding(&second, &bound).unwrap(), replacement);
        assert_eq!(
            current_grant(&first, &bound).unwrap().refresh_token,
            previous.refresh_token
        );
    }
}

#[tokio::test]
async fn shared_config_refresh_waits_for_the_writer_without_blocking_the_gui() {
    let (_root, first, bound, previous) = fixture();
    let second = open_other_data_root(&first);
    let writer = credential_vault::lock_model_store(&second.paths).unwrap();
    let first = Arc::new(Mutex::new(first));
    let pending = finish_refresh(&first, &bound, &previous, Ok(rotation_response()));
    tokio::pin!(pending);
    assert!(
        tokio::time::timeout(Duration::from_millis(60), &mut pending)
            .await
            .is_err()
    );
    assert!(first.try_lock().is_ok());
    drop(writer);
    tokio::time::timeout(Duration::from_secs(2), pending)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        current_grant(&second, &bound).unwrap().refresh_token,
        "rotated-fixture"
    );
}

#[test]
fn shared_config_refresh_rejects_detached_connection_even_if_old_entry_remains() {
    let (_root, mut first, bound, previous) = fixture();
    let mut second = open_other_data_root(&first);
    let mut profiles = model_connections::document(&second).unwrap();
    profiles["connections"][0]
        .as_object_mut()
        .unwrap()
        .remove("credentialRef");
    model_connections::store(&mut second, profiles, None).unwrap();
    let writer = credential_vault::lock_model_store(&first.paths).unwrap();
    assert!(refresh_target(&writer, &first, &bound, &previous).is_err());
    drop(writer);
    assert!(apply_refresh(&mut first, &bound, &previous, Ok(rotation_response())).is_err());
    assert_eq!(
        current_grant(&first, &bound).unwrap().refresh_token,
        previous.refresh_token
    );
}
