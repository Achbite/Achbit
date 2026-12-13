use achbit_kernel_client::{ActivityProjection, SessionProjection, ToolOutputProjection};
use std::io::{self, Write};
use std::time::{SystemTime, UNIX_EPOCH};

pub(super) fn render_tool_activity(
    out: &mut impl Write,
    projection: &SessionProjection,
    activity: &ActivityProjection,
) -> io::Result<()> {
    let operation = activity
        .tool
        .as_ref()
        .map(|tool| tool.operation.as_str())
        .unwrap_or(activity.label.as_str());
    let status = activity
        .not_executed
        .as_ref()
        .map_or(activity.status.as_str(), |result| {
            match result.reason.as_str() {
                "approvalRequired" => crate::language().text("cli.approvalRequired"),
                "dependencyFailed" => crate::language().text("cli.dependencyFailed"),
                "dependencyPending" => crate::language().text("cli.dependencyPending"),
                _ => crate::language().text("cli.cancelled"),
            }
        });
    writeln!(
        out,
        "{}",
        crate::language().format(
            "cli.toolStatus",
            &[operation.to_string(), status.to_string()]
        )
    )?;
    if activity.status == "active" {
        if let Some(elapsed) = activity.started_at.as_ref().and_then(|started| {
            let started = started.parse::<u128>().ok()?;
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .ok()?
                .as_millis()
                .checked_sub(started)
        }) {
            writeln!(
                out,
                "{}",
                crate::language()
                    .format("cli.elapsed", &[format!("{:.1}", elapsed as f64 / 1_000.0)])
            )?;
        }
        if let Some(output) = activity.live_output.as_ref() {
            render_live_tool_output(out, output, None)?;
        }
    }
    if let Some(error) = &activity.interruption {
        writeln!(out, "  {}: {}", error.code, error.message)?;
    }
    if let Some(error) = &activity.input_rejection {
        writeln!(out, "  {}: {}", error.code, error.message)?;
        for issue in &error.issues {
            writeln!(out, "  {}: {}", issue.path, issue.message)?;
        }
    }
    if let Some(tool) = activity.tool.as_ref() {
        for error in tool.error.iter().chain(&tool.projection_error) {
            writeln!(out, "  {}: {}", error.code, error.message)?;
        }
        if let Some(process) = &tool.process {
            writeln!(out, "  $ {}", process.command)?;
            if activity.status != "active" {
                render_live_tool_output(out, &process.output, None)?;
            }
            if let Some(result) = &process.result {
                writeln!(
                    out,
                    "  exit={:?} · {} ms · timedOut={}",
                    result.exit_code, result.duration_ms, result.timed_out
                )?;
            }
        }
        if let Some(shell) = tool.shell.as_ref() {
            writeln!(out, "  $ {}", shell.command)?;
            writeln!(out, "  cwd: {}", shell.cwd)?;
            if let Some(result) = shell.result.as_ref() {
                writeln!(out,
                    "  environment: shell={} · interactive={} · pathSource={} · writeScope={} · homeWritable={}",
                    result.environment.shell,
                    result.environment.interactive,
                    result.environment.path_source,
                    result.environment.write_scope,
                    result.environment.home_writable,
                )?;
                let exit = result
                    .exit_code
                    .map_or_else(|| "signal/timeout".to_string(), |code| code.to_string());
                writeln!(
                    out,
                    "  exit: {exit} · {} ms · {} bytes{}{}",
                    result.duration_ms,
                    result.captured_bytes,
                    if result.timed_out {
                        " · timed out"
                    } else {
                        ""
                    },
                    if result.truncated {
                        " · truncated"
                    } else {
                        ""
                    },
                )?;
                print_tool_stream(out, "stdout", &result.stdout)?;
                print_tool_stream(out, "stderr", &result.stderr)?;
            }
        }
        for (index, change) in tool.file_changes.iter().enumerate() {
            if let Some(record) = &tool.record_id {
                writeln!(
                    out,
                    "  {} {} -> achbit-cli diff --session {} {} {}",
                    change.kind, change.path, projection.session_id, record, index
                )?;
            }
        }
        for resource in &tool.resources {
            match (
                resource.kind.as_str(),
                resource.workspace_id.as_deref(),
                resource.logical_path.as_deref(),
                resource.uri.as_deref(),
            ) {
                ("workspacePath", Some(workspace_id), Some(logical_path), _) => writeln!(
                    out,
                    "  {} -> achbit-cli open-resource --session {} {} {:?}",
                    resource.label, projection.session_id, workspace_id, logical_path,
                )?,
                ("url", _, _, Some(uri)) => writeln!(out, "  {} -> {uri}", resource.label)?,
                _ => writeln!(out, "  {}", resource.label)?,
            }
        }
    }
    Ok(())
}

fn print_tool_stream(out: &mut impl Write, label: &str, output: &str) -> io::Result<()> {
    if output.is_empty() {
        return Ok(());
    }
    writeln!(out, "  {label}:")?;
    for line in output.lines() {
        writeln!(out, "    {line}")?;
    }
    Ok(())
}

pub(super) fn render_live_tool_output(
    out: &mut impl Write,
    output: &ToolOutputProjection,
    previous: Option<&ToolOutputProjection>,
) -> io::Result<()> {
    writeln!(
        out,
        "{}",
        crate::language().format(
            "cli.liveOutput",
            &[
                output.stdout_bytes.to_string(),
                output.stderr_bytes.to_string(),
                (if output.truncated {
                    crate::language().text("cli.truncated")
                } else {
                    ""
                })
                .to_string()
            ]
        )
    )?;
    for (label, text, total, before) in [
        (
            "stdout",
            output.stdout.as_str(),
            output.stdout_bytes,
            previous.map(|value| (value.stdout.as_str(), value.stdout_bytes)),
        ),
        (
            "stderr",
            output.stderr.as_str(),
            output.stderr_bytes,
            previous.map(|value| (value.stderr.as_str(), value.stderr_bytes)),
        ),
    ] {
        // Raw-byte totals can include an unfinished UTF-8 character. Compare
        // decoded text rather than treating those totals as string offsets.
        if before.is_some_and(|(old, bytes)| output.truncated && old == text && bytes != total) {
            print_tool_stream(
                out,
                &crate::language().format("cli.latestFragment", &[label.to_string()]),
                text,
            )?;
        } else if let Some(delta) = text.strip_prefix(before.map_or("", |(text, _)| text)) {
            print_tool_stream(out, label, delta)?;
        } else {
            print_tool_stream(
                out,
                &crate::language().format("cli.latestFragment", &[label.to_string()]),
                text,
            )?;
        }
    }
    Ok(())
}
