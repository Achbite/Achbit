use super::*;
pub use achbit_kernel_client::valid_session_path_id as valid_id;
use achbit_kernel_client::ConversationSessionSummary as Summary;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Operation {
    Rename(String),
    Move(Option<String>),
    Delete { yes: bool },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Change {
    pub selector: String,
    pub operation: Operation,
}

fn valid_title(value: &str) -> bool {
    !value.trim().is_empty() && !value.chars().any(char::is_control)
}

pub fn check_selector(selector: &str) -> Result<(), String> {
    if valid_id(selector)
        || (valid_title(selector)
            && !selector.starts_with("session:")
            && !selector.starts_with('-')
            && !selector.bytes().all(|b| b.is_ascii_digit()))
    {
        return Ok(());
    }
    Err(language().text("cli.exactSession").into())
}

impl Change {
    pub fn parse(
        command: &str,
        args: &[String],
        id: Option<&str>,
        yes: bool,
    ) -> Result<Self, String> {
        let (selector, rest) = match id {
            Some(id) if valid_id(id) => (id, args),
            None if !args.is_empty() => (args[0].as_str(), &args[1..]),
            _ => return Err(language().text("cli.manageUsage").into()),
        };
        check_selector(selector)?;
        let operation = match (command, rest) {
            ("delete", []) => Operation::Delete { yes },
            ("rename", [title]) if valid_title(title) => Operation::Rename(title.trim().into()),
            ("move", [project]) if project == "none" => Operation::Move(None),
            ("move", [project]) if project.starts_with("project:") && project.len() > 8 => {
                Operation::Move(Some(project.clone()))
            }
            _ => return Err(language().text("cli.manageUsage").into()),
        };
        Ok(Self {
            selector: selector.into(),
            operation,
        })
    }
}

pub async fn sessions(client: &HttpKernelClient) -> Result<Vec<Summary>, String> {
    client
        .conversation_catalog()
        .await
        .map(session_navigation::ordered_sessions)
        .map_err(|e| e.to_string())
}

// A title must identify exactly one visible session. Never reinterpret a missing
// ID as a title, accept a prefix, or apply chat list numbers to a write.
pub fn select<'a>(items: &'a [Summary], selector: &str) -> Result<&'a Summary, String> {
    check_selector(selector)?;
    let by_id = valid_id(selector);
    let mut matches = items.iter().filter(|s| {
        if by_id {
            s.id == selector
        } else {
            s.title == selector
        }
    });
    let target = matches
        .next()
        .ok_or_else(|| language().text("cli.notFound").to_string())?;
    if matches.next().is_some() || !valid_id(&target.id) {
        return Err(language().text("cli.exactSession").into());
    }
    Ok(target)
}

pub async fn resolve(client: &HttpKernelClient, selector: &str) -> Result<String, String> {
    if valid_id(selector) {
        return Ok(selector.into());
    }
    let items = sessions(client).await?;
    let item = if selector == "--last" {
        items
            .first()
            .ok_or_else(|| language().text("tui.sessionsEmpty").to_owned())?
    } else {
        select(&items, selector)?
    };
    if !valid_id(&item.id) {
        return Err(language().text("cli.exactSession").into());
    }
    Ok(item.id.clone())
}

pub async fn pick(client: &HttpKernelClient) -> Result<Option<String>, String> {
    let items = sessions(client).await?;
    print_sessions(&items, None);
    if items.is_empty() || !io::stdin().is_terminal() {
        return Ok(None);
    }
    eprint!("{} ", language().text("cli.pickSession"));
    io::stderr().flush().map_err(|e| e.to_string())?;
    let mut line = String::new();
    io::stdin()
        .read_line(&mut line)
        .map_err(|e| e.to_string())?;
    let input = line.trim();
    if input.is_empty() {
        return Ok(None);
    }
    if input.parse::<usize>().is_ok() {
        return session_navigation::resolve_selector(language(), input, Some(&items)).map(Some);
    }
    Ok(Some(select(&items, input)?.id.clone()))
}

pub async fn target(client: &HttpKernelClient, selector: &str) -> Result<Summary, String> {
    Ok(select(&sessions(client).await?, selector)?.clone())
}

pub fn confirm_prompt(session: &Summary) -> String {
    language().format(
        "cli.deleteConfirm",
        &[session.id.clone(), json!(session.title).to_string()],
    )
}

pub fn confirmed(line: &str) -> bool {
    matches!(
        line.trim().to_ascii_lowercase().as_str(),
        "y" | "yes" | "是"
    )
}

pub async fn run(client: &HttpKernelClient, change: Change) -> Result<(), String> {
    if matches!(change.operation, Operation::Delete { yes: false }) && !io::stdin().is_terminal() {
        return Err(language().text("cli.deleteScript").into());
    }
    let session = target(client, &change.selector).await?;
    match change.operation {
        Operation::Delete { yes } => {
            if !yes {
                eprint!("{} ", confirm_prompt(&session));
                io::stderr().flush().map_err(|e| e.to_string())?;
                let mut answer = String::new();
                io::stdin()
                    .read_line(&mut answer)
                    .map_err(|e| e.to_string())?;
                if !confirmed(&answer) {
                    eprintln!("{}", language().text("cli.deleteCancelled"));
                    return Ok(());
                }
                if target(client, &change.selector).await?.id != session.id {
                    return Err(language().text("cli.exactSession").into());
                }
            }
            delete(client, &session.id, None).await?;
        }
        operation => update(client, &session.id, operation).await?,
    }
    Ok(())
}

pub async fn delete(
    client: &HttpKernelClient,
    id: &str,
    current: Option<&str>,
) -> Result<bool, String> {
    let catalog = client.delete_session(id).await.map_err(|e| e.to_string())?;
    if catalog.sessions.iter().any(|s| s.id == id) {
        return Err(language().text("cli.catalogMismatch").into());
    }
    println!("{}", json!({"sessionId":id,"deleted":true}));
    Ok(current.is_some_and(|active| !catalog.sessions.iter().any(|s| s.id == active)))
}

pub async fn update(client: &HttpKernelClient, id: &str, op: Operation) -> Result<(), String> {
    let catalog = match &op {
        Operation::Rename(title) => client.rename_session(id, title).await,
        Operation::Move(project) => client.move_session(id, project.as_deref()).await,
        Operation::Delete { .. } => return Err(language().text("cli.manageUsage").into()),
    }
    .map_err(|e| e.to_string())?;
    let session = catalog
        .sessions
        .iter()
        .find(|s| s.id == id)
        .ok_or_else(|| language().text("cli.catalogMismatch").to_owned())?;
    println!("{}", summary(session));
    Ok(())
}

pub fn summary(session: &Summary) -> Value {
    json!({"sessionId":session.id,"title":session.title,"projectId":session.project_id,"updatedAt":session.updated_at})
}

pub fn status(projection: &SessionProjection) -> Value {
    json!({"sessionId":projection.session_id,"revision":projection.revision,
        "run":projection.run.as_ref().map(|run| {
            let mut value = json!({"runId":run.run_id,"status":run.status});
            if let Some(recovery) = run.approval_recovery {
                value["approvalRecovery"] = json!(recovery);
            }
            value
        }),
        "pendingApprovals":projection.human_approvals().count(),
        "pendingInteraction":projection.pending_interaction.is_some(),"pendingPlan":projection.pending_plan.is_some()})
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn writes_only_use_unambiguous_exact_names_or_full_ids() {
        let row = |id: &str, title: &str| Summary {
            id: id.into(),
            title: title.into(),
            project_id: None,
            profile_id: None,
            workspace_bindings: vec![],
            created_at: String::new(),
            updated_at: String::new(),
        };
        let rows = [
            row("session:a", "same"),
            row("session:b", "same"),
            row("session:cc", "test session"),
            row("session:d", "session:missing"),
            row("session:e", "1"),
        ];
        for bad in [
            "same",
            "session:c",
            "session:missing",
            "1",
            "--last",
            "session:a?background=true",
            "session:a/..",
            "test",
            "",
        ] {
            assert!(select(&rows, bad).is_err(), "{bad}");
        }
        assert_eq!(select(&rows, "test session").unwrap().id, "session:cc");
        assert_eq!(select(&rows, "session:a").unwrap().id, "session:a");
        for answer in ["", "ok", "no", "/yes", "y\nnext"] {
            assert!(!confirmed(answer));
        }
        assert!(confirmed("YES\n"));
    }
}
