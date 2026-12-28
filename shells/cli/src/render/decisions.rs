use achbit_kernel_client::{ApprovalProjection, InteractionProjection};
use std::io::{self, Write};

pub(super) enum ApprovalAction<'a> {
    Reviewing,
    Reply(&'a str),
    Chat(&'a str),
    History,
}

pub(super) fn render_approval(
    out: &mut impl Write,
    approval: &ApprovalProjection,
    action: ApprovalAction<'_>,
) -> io::Result<()> {
    let language = crate::language();
    let label = match action {
        ApprovalAction::Reviewing => "cli.permissionReview",
        ApprovalAction::Reply(_) | ApprovalAction::Chat(_) => "cli.permissionRequired",
        ApprovalAction::History => "agent.approval.detailsTitle",
    };
    writeln!(
        out,
        "{}",
        language.format(
            "shell.labelValue",
            &[
                language.text(label).to_owned(),
                crate::terminal_approval::plugin_setup_summary(language, &approval.preview)
                    .unwrap_or_else(|| approval.preview.summary.clone()),
            ]
        )
    )?;
    if !matches!(action, ApprovalAction::History) {
        if let Some(hint) =
            crate::terminal_approval::github_connection_hint(language, &approval.preview)
        {
            writeln!(out, "{hint}")?;
        }
    }
    if let Some(operation) = &approval.preview.operation {
        writeln!(
            out,
            "{}",
            crate::language().format("cli.operation", &[operation.tool_name.to_string()])
        )?;
        if let Some(root) = &operation.workspace_root {
            writeln!(
                out,
                "{}",
                crate::language().format("cli.root", &[root.to_string()])
            )?;
        }
        if let Some(scope) = &operation.execution_scope {
            writeln!(
                out,
                "{}",
                crate::language().format("cli.executionScope", &[scope.to_string()])
            )?;
        }
        let args = if matches!(action, ApprovalAction::Chat(_)) {
            serde_json::to_string(&operation.arguments)?
        } else {
            serde_json::to_string_pretty(&operation.arguments)?
        };
        writeln!(out, "{}", language.format("cli.arguments", &[args]))?;
    }
    if !matches!(action, ApprovalAction::History)
        && approval.preview.authorization_scope.as_deref() == Some("sessionBrowser")
    {
        writeln!(out, "{}", crate::language().text("cli.sessionBrowser"))?;
    }
    if let Some(review) = approval.preview.review.as_ref() {
        if let Some(reason) = review.get("reason").and_then(serde_json::Value::as_str) {
            writeln!(
                out,
                "{}",
                crate::language().format("cli.reviewResult", &[reason.to_string()])
            )?;
        }
    }
    let chat = matches!(action, ApprovalAction::Chat(_));
    if matches!(action, ApprovalAction::Reply(_) | ApprovalAction::History) {
        writeln!(
            out,
            "{} · {} · {}",
            approval.run_id, approval.call_id, approval.approval_id
        )?;
    }
    if let ApprovalAction::Reply(prefix) | ApprovalAction::Chat(prefix) = action {
        writeln!(
            out,
            "{}",
            crate::language().format("cli.approvalOptions", &[prefix.to_string()])
        )?;
        for (scope, input) in achbit_kernel_client::AUTHORIZATION_OPTIONS {
            if approval
                .preview
                .authorization_scopes
                .as_ref()
                .is_some_and(|scopes| scopes.iter().any(|value| value == scope))
            {
                writeln!(
                    out,
                    "{prefix} {input} {}",
                    crate::language().text(&format!("agent.permission.scope.{scope}"))
                )?;
            }
        }
    }
    if chat {
        for line in crate::terminal_approval::file_scope(&approval.preview, None) {
            writeln!(out, "  {line}")?;
        }
        writeln!(
            out,
            "F2 {} · /decision\n",
            language.text("terminal.decisions")
        )?;
        return Ok(());
    }
    if let Some(files) = &approval.preview.file_access {
        for access in ["read", "write"] {
            if let Some(paths) = files[access].as_array() {
                for path in paths {
                    writeln!(out, "  {}: {}", access, path.as_str().unwrap_or(""))?;
                }
            }
        }
    }
    for target in &approval.preview.logical_targets {
        writeln!(out, "  - {target}")?;
    }
    Ok(())
}

pub(super) fn render_interaction(
    out: &mut impl Write,
    interaction: &InteractionProjection,
) -> io::Result<()> {
    writeln!(
        out,
        "{}",
        crate::language().format("cli.question", &[interaction.prompt.to_string()])
    )?;
    if let Some(options) = interaction.options.as_ref() {
        for (index, option) in options.iter().enumerate() {
            match option.description.as_deref() {
                Some(description) => {
                    writeln!(out, "  {}. {}: {}", index + 1, option.label, description)?
                }
                None => writeln!(out, "  {}. {}", index + 1, option.label)?,
            }
        }
    }
    Ok(())
}
