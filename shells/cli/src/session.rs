use super::*;

#[derive(Debug)]
pub(super) struct ProjectionWait {
    pub(super) plain: bool,
    pub(super) timeout: Option<Duration>,
}

pub(super) fn run_timeout(
    command: &Command,
    configured: Result<String, env::VarError>,
) -> Result<Option<Duration>, String> {
    let waits = match command {
        Command::Ask(text) => !conversation_input::is_session_setting(text),
        Command::CancelPlan => true,
        _ => false,
    };
    if !waits {
        return Ok(None);
    }
    let invalid = || language().text("cli.invalidRunTimeout").to_string();
    match configured {
        Err(env::VarError::NotPresent) => Ok(None),
        Err(env::VarError::NotUnicode(_)) => Err(invalid()),
        Ok(value) => value
            .parse::<u64>()
            .map(Duration::from_millis)
            .map(Some)
            .map_err(|_| invalid()),
    }
}

pub(super) async fn open_session(
    client: &HttpKernelClient,
    session_id: Option<&str>,
    workspace: Option<&PathBuf>,
    profile_id: Option<&str>,
    recipe: Option<&Value>,
    minimal: bool,
) -> Result<SessionProjection, String> {
    if let Some(session_id) = session_id {
        if recipe.is_some() {
            return Err(crate::language().text("cli.recipeExisting").into());
        }
        return client
            .conversation_projection(session_id)
            .await
            .map_err(|error| error.to_string());
    }
    let workspace_paths = match workspace {
        Some(path) => Some(vec![path
            .canonicalize()
            .map_err(|error| {
                crate::language().format(
                    "cli.workspaceUnavailable",
                    &[(path.display()).to_string(), error.to_string()],
                )
            })?
            .to_string_lossy()
            .to_string()]),
        None => None,
    };
    let created = client
        .create_conversation_session(&CreateConversationSessionRequest {
            subagent_settings: None,
            recipe: recipe.cloned(),
            session_id: None,
            workspace_paths,
            project_id: None,
            profile_id: profile_id.map(str::to_owned),
        })
        .await
        .map_err(|error| error.to_string())?;
    if minimal {
        let id = new_id("command");
        conversation_input::start_minimal(language(), client, &created, &id)
            .await
            .map_err(|e| format!("{}: {e}", created.session_id))
    } else {
        Ok(created)
    }
}

pub(super) async fn submit_input_and_wait(
    client: &HttpKernelClient,
    before: &SessionProjection,
    text: &str,
    profile_id: Option<&str>,
    filesystem_references: &[FilesystemReference],
    plugin_binding: Option<&PluginBinding>,
    wait: ProjectionWait,
) -> Result<Outcome, String> {
    let child =
        conversation_input::child_reply_projection(language(), client, before, text).await?;
    let target = child.as_ref().unwrap_or(before);
    let mut command = contextual_input_command(
        target,
        text,
        profile_id,
        filesystem_references,
        plugin_binding,
    )?;
    if matches!(
        command["type"].as_str(),
        Some("message.submit" | "context.focus")
    ) {
        terminal_mentions::attach_readers(
            language(),
            client,
            target,
            filesystem_references,
            &mut command,
        )
        .await?;
    }
    submit_checked(client, &target.session_id, &command).await?;
    if let Some(notice) = saved_mode_notice(&command) {
        println!("{notice}");
        return Ok(Outcome::Done);
    }
    if matches!(
        command["type"].as_str(),
        Some("session.permissions.set" | "approval.revoke")
    ) {
        println!("{}", crate::language().text("cli.permissionsSaved"));
        return Ok(Outcome::Done);
    }
    wait_for_projection(client, before, wait).await
}

pub(super) fn saved_mode_notice(command: &Value) -> Option<String> {
    if command["type"] != "session.mode.set" {
        return None;
    }
    Some(language().format("cli.nextMode", &[command["mode"].as_str()?.into()]))
}

pub(super) fn contextual_input_command(
    projection: &SessionProjection,
    text: &str,
    profile_id: Option<&str>,
    filesystem_references: &[FilesystemReference],
    plugin_binding: Option<&PluginBinding>,
) -> Result<serde_json::Value, String> {
    if let (Some(("reply", _)), Some(recovery)) = (
        conversation_input::slash_command(text),
        projection.approval_recovery(),
    ) {
        return Err(crate::render::recovery_hint(projection, recovery, false));
    }
    conversation_input::contextual_input_command(
        language(),
        projection,
        text,
        &new_id("command"),
        profile_id,
        filesystem_references,
        plugin_binding.map_or(&[], |binding| binding.selections.as_slice()),
    )
}

pub(super) async fn submit_checked(
    client: &HttpKernelClient,
    session_id: &str,
    command: &serde_json::Value,
) -> Result<(), String> {
    let reply = client
        .submit_conversation_command(session_id, command)
        .await
        .map_err(|error| error.to_string())?;
    if reply.status == "rejected" {
        let error = reply
            .error
            .map(|value| format!("{}: {}", value.code, value.message))
            .unwrap_or_else(|| crate::language().text("cli.commandRejected").to_string());
        return Err(error);
    }
    Ok(())
}

pub(super) async fn wait_for_projection(
    client: &HttpKernelClient,
    before: &SessionProjection,
    wait: ProjectionWait,
) -> Result<Outcome, String> {
    let ProjectionWait { plain, timeout } = wait;
    let started = Instant::now();
    let session_id = &before.session_id;
    // Polling remains the fallback, including when an old Host has no
    // notification stream. One hint can only cause one extra projection read.
    let settlement = async {
        if !client.session_settlement_hint(session_id).await {
            std::future::pending::<()>().await;
        }
    };
    tokio::pin!(settlement);
    let mut received = false;
    let mut output = if plain {
        CliRenderState::default()
    } else {
        CliRenderState::after(before)
    };
    loop {
        if timeout.is_some_and(|limit| started.elapsed() >= limit) {
            output
                .finish_text(&mut io::stdout().lock())
                .map_err(|error| error.to_string())?;
            return Err(crate::language().text("cli.runTimeout").to_string());
        }
        let projection = match client.conversation_projection(session_id).await {
            Ok(projection) => projection,
            Err(error) => {
                output
                    .finish_text(&mut io::stdout().lock())
                    .map_err(|error| error.to_string())?;
                return Err(error.to_string());
            }
        };
        if !plain {
            output
                .render(&mut io::stdout().lock(), &projection)
                .map_err(|error| error.to_string())?;
        }
        if projection
            .pending_agent_decisions
            .iter()
            .flatten()
            .next()
            .is_some()
        {
            output
                .finish_text(&mut io::stdout().lock())
                .map_err(|error| error.to_string())?;
            if render_pending_agent_decisions(client, &projection).await? {
                return Ok(Outcome::ActionRequired);
            }
        }
        if let Some(run) = projection.run.as_ref() {
            if approval_action_required(&projection)
                || (run.status == "waiting" && !model_only_approval_wait(&projection))
            {
                output
                    .render_action_required(&mut io::stdout().lock(), &projection)
                    .map_err(|error| error.to_string())?;
                return Ok(Outcome::ActionRequired);
            }
            if is_terminal_run_status(&run.status) {
                if plain && run.status == "completed" {
                    render::render_final_message(
                        &mut io::stdout().lock(),
                        &projection,
                        before.messages.len(),
                    )
                    .map_err(|error| error.to_string())?;
                } else if !plain {
                    let mut stdout = io::stdout().lock();
                    output
                        .finish_run(&mut stdout, &projection)
                        .map_err(|error| error.to_string())?;
                    render_run_state(&mut stdout, &projection)
                        .map_err(|error| error.to_string())?;
                    stdout.flush().map_err(|error| error.to_string())?;
                }
                render_terminal_error(&mut io::stderr().lock(), &projection)
                    .map_err(|error| error.to_string())?;
                return Ok(outcome_for_projection(&projection).unwrap_or(Outcome::Done));
            }
        }
        tokio::select! {
            _ = tokio::time::sleep(POLL_INTERVAL) => {}
            _ = &mut settlement, if !received => received = true,
            interrupted = tokio::signal::ctrl_c() => {
                interrupted.map_err(|error| error.to_string())?;
                output.finish_text(&mut io::stdout().lock()).map_err(|error| error.to_string())?;
                if let Some(run) = projection.run.as_ref() {
                    let command = cancel_command(session_id, &new_id("command"), &run.run_id);
                    submit_checked(client, session_id, &command).await?;
                    eprintln!("{}", crate::language().format("cli.cancelRequested", &[run.run_id.to_string()]));
                }
                return Ok(Outcome::Interrupted);
            }
        }
    }
}

pub(super) fn print_sessions(
    sessions: &[achbit_kernel_client::ConversationSessionSummary],
    current: Option<&str>,
) {
    let language = language();
    println!("{}", language.text("tui.sessionsTitle"));
    if sessions.is_empty() {
        println!("{}", language.text("tui.sessionsEmpty"));
    }
    for (index, session) in sessions.iter().enumerate() {
        println!(
            "{}",
            session_navigation::session_label(index + 1, session, current)
        );
    }
    println!("{}", language.text("tui.sessionsHint"));
}
