use super::*;

fn finished_run(p: &SessionProjection) -> Option<String> {
    p.run
        .as_ref()
        .filter(|r| is_terminal_run_status(&r.status))
        .map(|r| r.run_id.clone())
}

fn show_session(
    projection: &SessionProjection,
    interactive: bool,
    startup: bool,
) -> io::Result<()> {
    let mut out = io::stdout().lock();
    if interactive {
        let size = crossterm::terminal::size().unwrap_or((80, 24));
        if startup {
            regular::begin_chat(&mut out, size.1)?;
        }
        if projection.mode.as_deref() == Some("minimal") {
            let hint =
                chat_style::clip("minimal · /fullloop", usize::from(size.0.saturating_sub(1)));
            writeln!(out, "{}", chat_style::Theme::terminal().subtle(&hint))?;
        }
        let mut history = chat_style::ChatBuffer::new(true);
        render::render_chat_projection(&mut history, projection)?;
        out.write_all(&history.bytes)
    } else {
        writeln!(out, "session: {}", projection.session_id)?;
        if startup && projection.mode.as_deref() == Some("minimal") {
            writeln!(
                out,
                "{}",
                language().format("cli.nextMode", &["minimal".into()])
            )?;
        }
        render_projection(&mut out, projection)
    }
}

pub(super) async fn run_chat(
    client: &HttpKernelClient,
    session_id: Option<&str>,
    workspace: Option<&PathBuf>,
    initial_plugin_uris: &[String],
    initial_profile_id: Option<&str>,
    recipe: Option<&Value>,
    minimal: bool,
) -> Result<Outcome, String> {
    if !io::stdin().is_terminal() {
        return Err(crate::language().text("cli.chatTerminal").to_string());
    }
    let mut projection = open_session(
        client,
        session_id,
        workspace,
        initial_profile_id,
        recipe,
        minimal,
    )
    .await?;
    let mut plugin_catalog = client
        .conversation_plugin_catalog()
        .await
        .map_err(|error| error.to_string())?;
    let mut selected_plugins = if initial_plugin_uris.is_empty() {
        Vec::new()
    } else {
        plugin_binding_from_catalog(plugin_catalog.clone(), initial_plugin_uris)?.selections
    };
    let rich = io::stdout().is_terminal() && env::var("TERM").as_deref() != Ok("dumb");
    show_session(&projection, rich, true).map_err(|error| error.to_string())?;
    if !rich {
        println!("{}", language().text("cli.navigationHelp"));
        println!("{}", language().text("cli.chatHelp"));
        println!("{}", language().text("cli.chatManagement"));
    }
    render_pending_agent_decisions(client, &projection).await?;
    let mut editor = chat_editor::ChatEditor::default();
    editor.editor.draft.extra_plugins = std::mem::take(&mut selected_plugins);
    let (mut screen, mut keys, mut lines) = if rich {
        let welcome =
            session_id.is_none() && projection.timeline.is_empty() && projection.run.is_none();
        let (s, rx) = regular::Regular::enter(welcome).map_err(|e| e.to_string())?;
        (Some(s), Some(rx), None)
    } else {
        (None, None, Some(chat_input_lines()?))
    };
    let mut refresh = tokio::time::interval(POLL_INTERVAL);
    refresh.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut output = CliRenderState::after(&projection).interactive(rich);
    let mut rendered_revision = projection.revision;
    let mut summary_id = finished_run(&projection);
    let mut rendered_agent_decisions = projection.pending_agent_decisions.clone();
    let mut session_list: Option<Vec<achbit_kernel_client::ConversationSessionSummary>> = None;
    let mut confirm_delete: Option<(String, String)> = None;
    let mut next_message_profile_id: Option<String> = initial_profile_id.map(str::to_owned);
    let mut prompt_needed = true;
    loop {
        if prompt_needed {
            if let Some(s) = screen.as_mut() {
                s.draw(
                    &editor,
                    &editor.rows(&plugin_catalog),
                    &projection,
                    next_message_profile_id.as_deref(),
                    output.preview(),
                    confirm_delete.is_some(),
                )
                .map_err(|e| e.to_string())?
            } else {
                print!("achbit> ");
                io::stdout().flush().map_err(|error| error.to_string())?;
            }
            prompt_needed = false;
        }
        let line = tokio::select! {
            line = async { lines.as_mut().unwrap().recv().await }, if !rich => line,
            event = async { keys.as_mut().unwrap().recv().await }, if rich => {
                match event.transpose().map_err(|e| e.to_string())? {
                    None => None,
                    Some(crossterm::event::Event::Key(key)) if confirm_delete.is_some()
                        && key.code == crossterm::event::KeyCode::Esc
                        && key.kind == crossterm::event::KeyEventKind::Press
                        && editor.idle() => {
                            screen.as_mut().unwrap().finish_tail().map_err(|e|e.to_string())?;
                            Some(Ok(String::new()))
                        }
                    Some(event) => match editor.key(event, client, &projection, &plugin_catalog).await {
                        chat_editor::Action::Redraw => { prompt_needed = true; continue; }
                        chat_editor::Action::Quit => return Ok(Outcome::Done),
                        chat_editor::Action::Decisions(bytes, shown) => {
                            // F2 inspects a decision without consuming the draft or a delete confirmation.
                            screen.as_mut().unwrap().output(&bytes).map_err(|e| e.to_string())?;
                            projection = *shown;
                            prompt_needed = true;
                            continue;
                        }
                        chat_editor::Action::Submit(text) => {
                            screen.as_mut().unwrap().finish_tail().map_err(|e| e.to_string())?;
                            // Ordinary messages are displayed once by the shared timeline, including
                            // submissions from other windows. Local commands have no message of their own.
                            if !text.trim().is_empty() && (confirm_delete.is_some()
                                || conversation_input::slash_command(&text).is_some_and(|(name, _)|
                                    name != "reply" || projection.pending_interaction.is_none())) {
                                println!("{}{}",crate::regular::PROMPT,text.replace(|c:char| c.is_control() && !matches!(c,'\t'|'\n'),""));
                            }
                            Some(Ok(text))
                        }
                    },
                }
            },
            _ = refresh.tick() => {
                let updated = refresh_projection(client, &projection.session_id).await?;
                let mut live=chat_style::ChatBuffer::new(rich);
                let mut errors=Vec::new();
                let previous_preview = output.preview().len();
                output.render(&mut live, &updated).map_err(|error| error.to_string())?;
                if updated.revision != rendered_revision || updated.approval_recovery() != projection.approval_recovery() {
                    let terminal = updated.run.as_ref().is_some_and(|run| is_terminal_run_status(&run.status));
                    if terminal {
                        output.finish_run(&mut live, &updated).map_err(|error| error.to_string())?;
                        if rich && summary_id != finished_run(&updated) {
                            summary_id = finished_run(&updated);
                            render::render_remaining(&mut live, &updated).map_err(|error| error.to_string())?;
                            chat_style::summary(&mut live, &updated).map_err(|error| error.to_string())?;
                        } else if !rich {
                            render_run_state(&mut live, &updated).map_err(|error| error.to_string())?;
                        }
                        render_terminal_error(&mut errors, &updated).map_err(|error| error.to_string())?;
                    }
                    if !terminal || updated.approval_recovery().is_some() {
                        output.render_action_required(&mut live, &updated).map_err(|error| error.to_string())?;
                    }
                }
                if let Some(screen) = screen.as_mut() {
                    if !live.bytes.is_empty() || !errors.is_empty() {
                        screen.output(&live.bytes).map_err(|e| e.to_string())?;
                        prompt_needed = true;
                    }
                    prompt_needed |= previous_preview != output.preview().len();
                    prompt_needed |= chat_style::activity(&updated) != chat_style::activity(&projection);
                    prompt_needed |= editor.tick(&mut plugin_catalog).await;
                    if !prompt_needed {
                        screen.pulse().map_err(|e| e.to_string())?;
                    }
                } else {
                    let mut out = io::stdout().lock();
                    out.write_all(&live.bytes).and_then(|_| out.flush()).map_err(|e| e.to_string())?;
                }
                if !errors.is_empty() {
                    if let Some(screen) = screen.as_mut() { screen.finish_tail().map_err(|e| e.to_string())?; }
                    io::stderr().write_all(&errors).map_err(|e| e.to_string())?;
                }
                if updated.pending_agent_decisions != rendered_agent_decisions {
                    if let Some(s)=screen.as_mut(){s.finish_tail().map_err(|e|e.to_string())?;prompt_needed=true;}
                    output.finish_text(&mut io::stdout().lock()).map_err(|error| error.to_string())?;
                    render_pending_agent_decisions(client, &updated).await?;
                    rendered_agent_decisions = updated.pending_agent_decisions.clone();
                }
                rendered_revision = updated.revision;
                projection = updated;
                continue;
            }
            interrupted = tokio::signal::ctrl_c() => {
                interrupted.map_err(|error| error.to_string())?;
                if let Some(run) = projection.run.as_ref().filter(|run| !is_terminal_run_status(&run.status)) {
                    submit_checked(client, &projection.session_id, &cancel_command(&projection.session_id, &new_id("command"), &run.run_id)).await?;
                }
                if let Some(s) = screen.as_mut(){ s.finish_tail().map_err(|e|e.to_string())?; }
                output.finish_text(&mut io::stdout().lock()).map_err(|error| error.to_string())?;
                return Ok(Outcome::Interrupted);
            }
        };
        let Some(line) = line else {
            return Ok(
                if projection
                    .pending_plan
                    .as_ref()
                    .is_some_and(|plan| !plan.is_model_reviewing(projection.run.as_ref()))
                    || projection.pending_interaction.is_some()
                    || projection
                        .pending_agent_decisions
                        .iter()
                        .flatten()
                        .next()
                        .is_some()
                    || approval_action_required(&projection)
                {
                    Outcome::ActionRequired
                } else {
                    Outcome::Done
                },
            );
        };
        let line = line.map_err(|error| error.to_string())?;
        prompt_needed = true;
        let input = line.trim();
        if let Some((selector, id)) = confirm_delete.take() {
            if rich {
                editor.editor.reset_text();
            }
            if !manage::confirmed(input) {
                println!("{}", language().text("cli.deleteCancelled"));
                continue;
            }
            match manage::target(client, &selector).await {
                Ok(item) if item.id == id => {
                    match manage::delete(client, &id, Some(&projection.session_id)).await {
                        Ok(true) => return Ok(Outcome::Done),
                        Ok(false) => session_list = None,
                        Err(error) => eprintln!("{error}"),
                    }
                }
                Ok(_) => eprintln!("{}", language().text("cli.exactSession")),
                Err(error) => eprintln!("{error}"),
            }
            continue;
        }
        if input.is_empty() {
            continue;
        }
        let (command, argument) = conversation_input::slash_command(&line).unwrap_or_default();
        match command {
            "quit" | "exit" | "status" | "decision" | "sessions" | "new" | "show"
            | "cancel-plan" | "cancel" | "connections"
                if !argument.is_empty() =>
            {
                eprintln!(
                    "{}",
                    language().format("terminal.noArguments", &[command.into()])
                );
            }
            "quit" | "exit" => return Ok(Outcome::Done),
            "help" if !argument.is_empty() => command_help(argument),
            "help" => {
                command_help("chat");
                if rich {
                    println!("{}", language().text("cli.navigationHelp"));
                }
                println!("{}", language().text("terminal.keys"));
            }
            "status" => println!("{}", manage::status(&projection)),
            "config" | "settings" => match settings::Setting::slash(argument) {
                Ok(change) => match change.run(client).await {
                    Ok(data) => println!("{data}"),
                    Err(error) => eprintln!("{error}"),
                },
                Err(error) => eprintln!("{error}"),
            },
            "rename" | "move" => {
                match manage::Change::parse(
                    command,
                    &[argument.to_string()],
                    Some(&projection.session_id),
                    false,
                ) {
                    Ok(change) => {
                        match manage::update(client, &projection.session_id, change.operation).await
                        {
                            Ok(()) => session_list = None,
                            Err(error) => eprintln!("{error}"),
                        }
                    }
                    Err(error) => eprintln!("{error}"),
                }
            }
            "delete" => match manage::target(client, argument).await {
                Ok(session) => {
                    println!("{}", manage::confirm_prompt(&session));
                    confirm_delete = Some((argument.into(), session.id));
                }
                Err(error) => eprintln!("{error}"),
            },
            "storage" => match storage::display(client, argument, language()).await {
                Ok(output) => println!("{output}"),
                Err(error) => eprintln!("{error}"),
            },
            "decision" => {
                let fresh = refresh_projection(client, &projection.session_id).await?;
                let details = decision_details(client, &fresh, rich).await?;
                if details.is_empty() {
                    println!("{}", language().text("tui.noPendingDecision"));
                } else {
                    io::stdout()
                        .write_all(&details)
                        .map_err(|e| e.to_string())?;
                }
                projection = fresh;
            }
            "sessions" | "resume" if argument.is_empty() => {
                session_list = None;
                match client.conversation_catalog().await {
                    Ok(catalog) => {
                        let sessions = session_navigation::ordered_sessions(catalog);
                        print_sessions(&sessions, Some(&projection.session_id));
                        session_list = Some(sessions);
                    }
                    Err(error) => eprintln!("{error}"),
                }
            }
            "new" | "branch" | "fork" | "resume" => 'navigate: {
                let next = if matches!(command, "branch" | "fork") {
                    session_navigation::branch(language(), client, &projection, argument).await
                } else if command == "new" {
                    open_session(client, None, workspace, None, recipe, minimal)
                        .await
                        .map_err(|error| format!("/new: {error}"))
                } else {
                    let result = if argument.parse::<usize>().is_ok() {
                        session_navigation::resolve_selector(
                            language(),
                            argument,
                            session_list.as_deref(),
                        )
                    } else {
                        manage::resolve(client, argument).await
                    };
                    let id = match result {
                        Ok(id) => id,
                        Err(error) => {
                            eprintln!("{error}");
                            break 'navigate;
                        }
                    };
                    if id == projection.session_id {
                        break 'navigate;
                    }
                    open_session(client, Some(&id), None, None, None, false)
                        .await
                        .map_err(|error| format!("{id}: {error}"))
                };
                match next {
                    Ok(next) => {
                        output
                            .finish_text(&mut io::stdout().lock())
                            .map_err(|error| error.to_string())?;
                        if let Some(notice) =
                            session_navigation::background_notice(language(), Some(&projection))
                        {
                            println!("{notice}");
                        }
                        projection = next;
                        editor = chat_editor::ChatEditor::default();
                        next_message_profile_id = None;
                        output = CliRenderState::after(&projection).interactive(rich);
                        rendered_revision = projection.revision;
                        summary_id = finished_run(&projection);
                        rendered_agent_decisions = projection.pending_agent_decisions.clone();
                        show_session(&projection, rich, false)
                            .map_err(|error| error.to_string())?;
                        render_pending_agent_decisions(client, &projection).await?;
                    }
                    Err(error) => eprintln!("{error}"),
                }
            }
            "show" => render_projection(&mut io::stdout().lock(), &projection)
                .map_err(|error| error.to_string())?,
            "cancel-plan" => {
                if let Some(plan) = projection.pending_plan.as_ref() {
                    let command =
                        plan_cancel_command(&projection.session_id, &new_id("command"), plan);
                    submit_checked(client, &projection.session_id, &command).await?;
                    projection = refresh_projection(client, &projection.session_id).await?;
                } else {
                    eprintln!("{}", crate::language().text("cli.noPlan"));
                }
            }
            "cancel" => {
                if let Some(run) = projection
                    .run
                    .as_ref()
                    .filter(|run| achbit_kernel_client::can_cancel_run(&run.status))
                {
                    let command =
                        cancel_command(&projection.session_id, &new_id("command"), &run.run_id);
                    submit_checked(client, &projection.session_id, &command).await?;
                    projection = refresh_projection(client, &projection.session_id).await?;
                    render_run_state(&mut io::stdout().lock(), &projection)
                        .map_err(|error| error.to_string())?;
                }
            }
            "model" | "connections" if argument.is_empty() => {
                model_services::connections(client).await?;
            }
            "model" => {
                next_message_profile_id = Some(argument.to_string());
                println!(
                    "{}",
                    crate::language().format("cli.nextModel", &[argument.to_string()])
                );
            }
            "attach" | "detach" if argument.is_empty() => {
                let usage = if command == "attach" {
                    "cli.chatAttachUsage"
                } else {
                    "cli.chatDetachUsage"
                };
                println!("{}", crate::language().text(usage));
            }
            "attach" | "detach" => {
                let attach = command == "attach";
                let updated = if attach {
                    client
                        .attach_conversation_directory_index(&projection.session_id, argument)
                        .await
                } else {
                    client
                        .detach_conversation_directory_index(&projection.session_id, argument)
                        .await
                };
                match updated {
                    Ok(next) => {
                        projection = next;
                        let message = if attach {
                            "cli.chatAttached"
                        } else {
                            "cli.chatDetached"
                        };
                        println!("{}", crate::language().text(message));
                    }
                    Err(error) => eprintln!("{error}"),
                }
            }
            _ if input.starts_with('@')
                && editor.editor.draft.marks.is_empty()
                && (!rich
                    || input == "@"
                    || plugin_catalog.plugins.iter().any(|p| {
                        p.uri == input[1..].trim()
                            || p.display_name.eq_ignore_ascii_case(input[1..].trim())
                    })) =>
            {
                let query = input.trim_start_matches('@').trim();
                plugin_catalog = match client.conversation_plugin_catalog().await {
                    Ok(catalog) => catalog,
                    Err(error) => {
                        eprintln!(
                            "{}",
                            crate::language()
                                .format("tui.pluginRefreshFailed", &[error.to_string()])
                        );
                        continue;
                    }
                };
                if query.is_empty() {
                    print_plugin_catalog(&plugin_catalog, &editor.editor.draft.extra_plugins, "");
                    editor.editor.reset_text();
                    continue;
                }
                let exact = plugin_catalog.plugins.iter().find(|plugin| {
                    plugin.uri == query || plugin.display_name.eq_ignore_ascii_case(query)
                });
                if let Some(plugin) = exact {
                    if let Some(error) = plugin_unavailable_reason(plugin) {
                        println!("{error}");
                        continue;
                    }
                    if editor
                        .editor
                        .draft
                        .plugins()
                        .any(|selection| selection.uri == plugin.uri)
                    {
                        println!(
                            "{}",
                            crate::language()
                                .format("cli.nextPlugin", &[plugin.display_name.to_string()])
                        );
                    } else {
                        editor
                            .editor
                            .draft
                            .extra_plugins
                            .push(PluginSelectionInput {
                                selection_id: new_id("plugin-selection"),
                                uri: plugin.uri.clone(),
                                label: plugin.display_name.clone(),
                            });
                        println!(
                            "{}",
                            crate::language()
                                .format("cli.pluginSelected", &[plugin.display_name.to_string()])
                        );
                    }
                } else {
                    print_plugin_catalog(
                        &plugin_catalog,
                        &editor.editor.draft.extra_plugins,
                        query,
                    );
                }
            }
            _ => {
                // Polling may still show a run that settled before this input arrived.
                let current = refresh_projection(client, &projection.session_id).await?;
                let text = line.trim_end_matches(['\r', '\n']);
                let check = conversation_input::check_reply_refresh(
                    language(),
                    &projection,
                    &current,
                    text,
                );
                projection = current;
                if let Err(error) = check {
                    eprintln!("{error}");
                    continue;
                }
                let consumes_plugins = conversation_input::consumes_plugin_selections(text);
                let selected_plugins: Vec<_> = editor.editor.draft.plugins().cloned().collect();
                let plugin_binding = if selected_plugins.is_empty() || !consumes_plugins {
                    None
                } else {
                    Some(PluginBinding {
                        selections: selected_plugins.clone(),
                    })
                };
                let child = match conversation_input::child_reply_projection(
                    language(),
                    client,
                    &projection,
                    text,
                )
                .await
                {
                    Ok(child) => child,
                    Err(error) => {
                        eprintln!("{error}");
                        continue;
                    }
                };
                let target = child.as_ref().unwrap_or(&projection);
                let mut command = match contextual_input_command(
                    target,
                    line.trim_end_matches(['\r', '\n']),
                    next_message_profile_id.as_deref(),
                    &[],
                    plugin_binding.as_ref(),
                ) {
                    Ok(command) => command,
                    Err(error) => {
                        eprintln!("{error}");
                        continue;
                    }
                };
                let task = matches!(
                    command["type"].as_str(),
                    Some("message.submit" | "context.focus")
                );
                if task && editor.editor.draft.files().next().is_some() {
                    if let Err(e) = terminal_mentions::attach(
                        language(),
                        client,
                        target,
                        &editor.editor.draft,
                        &mut command,
                    )
                    .await
                    {
                        eprintln!("{e}");
                        continue;
                    }
                }
                if let Err(error) = submit_checked(client, &target.session_id, &command).await {
                    eprintln!("{error}");
                    continue;
                }
                if task {
                    if rich {
                        editor.editor.remember(editor.editor.draft.clone())
                    }
                    editor.editor.draft.extra_plugins.clear();
                }
                if let Some(notice) = saved_mode_notice(&command) {
                    println!("{notice}");
                }
                projection = refresh_projection(client, &projection.session_id).await?;
            }
        }
        if rich {
            editor.editor.reset_text();
        }
    }
}

fn chat_input_lines() -> Result<tokio::sync::mpsc::Receiver<io::Result<String>>, String> {
    let (sender, receiver) = tokio::sync::mpsc::channel(16);
    // The chat process owns this blocking reader; process exit releases stdin.
    std::thread::Builder::new()
        .name("chat-stdin".into())
        .spawn(move || loop {
            let mut line = String::new();
            match io::stdin().read_line(&mut line) {
                Ok(0) => break,
                Ok(_) => {
                    if sender.blocking_send(Ok(line)).is_err() {
                        break;
                    }
                }
                Err(error) => {
                    let _ = sender.blocking_send(Err(error));
                    break;
                }
            }
        })
        .map_err(|error| error.to_string())?;
    Ok(receiver)
}

async fn refresh_projection(
    client: &HttpKernelClient,
    session_id: &str,
) -> Result<SessionProjection, String> {
    client
        .conversation_projection(session_id)
        .await
        .map_err(|error| error.to_string())
}

pub(super) async fn decision_details(
    client: &HttpKernelClient,
    projection: &SessionProjection,
    rich: bool,
) -> Result<Vec<u8>, String> {
    let mut details = chat_style::ChatBuffer::new(rich);
    render_action_required_if_any(&mut details, projection).map_err(|e| e.to_string())?;
    write_pending_agent_decisions(client, projection, &mut details).await?;
    Ok(details.bytes)
}

pub(super) async fn render_pending_agent_decisions(
    client: &HttpKernelClient,
    parent: &SessionProjection,
) -> Result<bool, String> {
    write_pending_agent_decisions(client, parent, &mut io::stdout()).await
}

/// Management contains identities only. Read the selected child decision from its own Session.
async fn write_pending_agent_decisions(
    client: &HttpKernelClient,
    parent: &SessionProjection,
    out: &mut impl chat_style::Transcript,
) -> Result<bool, String> {
    let mut waiting = false;
    for decision in parent.pending_decision_children() {
        let child = refresh_projection(client, &decision.agent_session_id).await?;
        if !conversation_input::child_decisions_match(parent, decision, &child, false)
            || (child.human_approvals().next().is_none()
                && child.pending_plan.is_none()
                && child.pending_interaction.is_none())
        {
            continue;
        }
        waiting = true;
        writeln!(
            out,
            "{}",
            crate::language().format(
                "cli.childWaiting",
                &[
                    decision.display_name.to_string(),
                    child.session_id.to_string()
                ]
            )
        )
        .map_err(|error| error.to_string())?;
        CliRenderState::default()
            .render_human_decisions(out, &child)
            .map_err(|error| error.to_string())?;
        if child.approval_recovery().is_some() {
            continue;
        }
        let mut approvals = child.human_approvals();
        let reply = match (approvals.next(), approvals.next()) {
            (Some(item), None) => {
                crate::language().format("cli.selectedApproval", &[item.approval_id.to_string()])
            }
            (Some(_), Some(_)) => crate::language().text("cli.chooseApproval").into(),
            _ => crate::language().text("cli.answerHint").into(),
        };
        writeln!(
            out,
            "{}",
            crate::language().format(
                "cli.replyChild",
                &[child.session_id.to_string(), reply.to_string()]
            )
        )
        .map_err(|error| error.to_string())?;
    }
    Ok(waiting)
}
