//! Folded tool text comes exclusively from the recorded Session projection.
//! In particular, a resource address is not a snapshot of the file's contents.
use super::*;

fn operation(activity: &ActivityProjection) -> &str {
    activity
        .tool
        .as_ref()
        .map_or(&activity.label, |tool| &tool.operation)
}

fn plain(text: &str) -> String {
    text.replace(char::is_control, " ")
}

fn command(activity: &ActivityProjection) -> Option<&str> {
    let tool = activity.tool.as_ref()?;
    tool.shell
        .as_ref()
        .map(|shell| shell.command.as_str())
        .or_else(|| {
            tool.process
                .as_ref()
                .map(|process| process.command.as_str())
        })
}

fn command_meta(language: Language, activity: &ActivityProjection) -> Option<String> {
    let tool = activity.tool.as_ref()?;
    let (exit, duration, timeout, truncated) = if let Some(shell) = &tool.shell {
        let result = shell.result.as_ref()?;
        (
            result.exit_code,
            result.duration_ms,
            result.timed_out,
            result.truncated,
        )
    } else {
        let process = tool.process.as_ref()?;
        let result = process.result.as_ref()?;
        (
            result.exit_code,
            result.duration_ms,
            result.timed_out,
            process.output.truncated,
        )
    };
    let mut meta = match exit {
        Some(0) => format!("{duration} ms"),
        Some(code) => language.format(
            "tui.toolFold.exit",
            &[code.to_string(), duration.to_string()],
        ),
        None if timeout => format!(
            "{} · {duration} ms",
            language.text("agent.tool.shell.timedOut")
        ),
        None => format!("{} · {duration} ms", language.text("tui.signalTimeout")),
    };
    if timeout && exit.is_some() {
        meta.push_str(language.text("tui.timedOut"));
    }
    if truncated {
        meta.push_str(language.text("tui.truncated"));
    }
    Some(meta)
}

pub(super) fn summary(
    language: Language,
    activity: &ActivityProjection,
) -> (String, String, String) {
    let action = match operation(activity) {
        "bash" => "Bash",
        "powershell" => "PowerShell",
        "fs.read" => language.text("tui.toolFold.read"),
        "fs.write" => language.text("tui.toolFold.write"),
        "fs.edit" => language.text("tui.toolFold.edit"),
        "artifact.prepare" => language.text("tui.toolFold.prepare"),
        other => other,
    };
    let target = if let Some(cmd) = command(activity) {
        let mut lines = cmd.trim().lines();
        let first = lines.next().unwrap_or_default();
        let mut text = plain(first);
        if lines.next().is_some() {
            text.push_str(" …");
        }
        text
    } else if let Some(tool) = &activity.tool {
        tool.resources
            .first()
            .map(|r| plain(r.logical_path.as_deref().unwrap_or(&r.label)))
            .or_else(|| tool.file_changes.first().map(|change| plain(&change.path)))
            .unwrap_or_default()
    } else {
        String::new()
    };
    (
        plain(action),
        target,
        command_meta(language, activity).unwrap_or_default(),
    )
}

// Count calls, not distinct files or subprocesses. A read may list a directory,
// and a single shell command may contain a pipeline or multiple commands.
pub(super) fn group_summary(language: Language, activities: &[&ActivityProjection]) -> String {
    let mut counts = [0usize; 3];
    for activity in activities {
        counts[match activity.tool.as_ref().map(|t| t.operation.as_str()) {
            Some("fs.read") => 0,
            Some("bash" | "powershell") => 1,
            _ => 2,
        }] += 1;
    }
    let mut parts = Vec::new();
    for (count, one, many) in [
        (counts[0], "tui.toolFold.oneRead", "tui.toolFold.reads"),
        (
            counts[1],
            "tui.toolFold.oneCommand",
            "tui.toolFold.commands",
        ),
        (counts[2], "tui.toolFold.oneCall", "tui.toolFold.calls"),
    ] {
        match count {
            0 => {}
            1 => parts.push(language.text(one).to_owned()),
            _ => parts.push(language.format(many, &[count.to_string()])),
        }
    }
    parts.join(" · ")
}

fn append_lines(lines: &mut Vec<String>, text: &str) {
    lines.extend(text.lines().flat_map(|line| line.split('\r')).map(plain));
}

fn streams(activity: &ActivityProjection) -> Option<(&str, &str)> {
    let tool = activity.tool.as_ref();
    let output = activity
        .live_output
        .as_ref()
        .or_else(|| tool?.process.as_ref().map(|process| &process.output));
    output
        .map(|o| (o.stdout.as_str(), o.stderr.as_str()))
        .or_else(|| {
            let result = tool?.shell.as_ref()?.result.as_ref()?;
            Some((result.stdout.as_str(), result.stderr.as_str()))
        })
}

pub(super) fn last_diagnostic(activity: &ActivityProjection) -> Option<String> {
    streams(activity)?
        .1
        .rsplit(['\r', '\n'])
        .find(|s| !s.trim().is_empty())
        .map(|s| plain(s.trim()))
}

pub(super) fn details(language: Language, activity: &ActivityProjection) -> Vec<String> {
    let mut lines = Vec::new();
    for error in tool_error_lines(activity, |code, message| {
        language.error_detail(code, message)
    }) {
        append_lines(&mut lines, error.trim_start());
    }
    // Never put an entire script between a failed call and its diagnostic.
    let cmd = command(activity);
    let script = cmd.is_some_and(|s| s.lines().nth(2).is_some());
    if let Some(cmd) = cmd.filter(|_| !script) {
        append_lines(&mut lines, &format!("$ {cmd}"));
    }
    let tool = activity.tool.as_ref();
    if let Some((stdout, stderr)) = streams(activity) {
        for (name, stream) in [("stderr", stderr), ("stdout", stdout)] {
            if !stream.is_empty() {
                lines.push(format!("{name}:"));
                append_lines(&mut lines, stream);
            }
        }
    }
    if let Some(cmd) = cmd.filter(|_| script) {
        append_lines(&mut lines, &format!("$ {cmd}"));
    }
    if let Some(tool) = tool {
        for resource in &tool.resources {
            match (&resource.workspace_id, &resource.logical_path) {
                (Some(workspace), Some(path)) => {
                    lines.push(plain(&format!("/open {workspace} {path}")))
                }
                _ => lines.push(plain(resource.uri.as_deref().unwrap_or(&resource.label))),
            }
        }
        for (i, change) in tool.file_changes.iter().enumerate() {
            lines.push(match &tool.record_id {
                Some(record) => plain(&format!("{} · /diff {record} {i}", change.path)),
                None => plain(&change.path),
            });
        }
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn activity(tool: serde_json::Value) -> ActivityProjection {
        serde_json::from_value(json!({
            "activityId":"tool:x","kind":"tool","status":"completed","label":"tool",
            "runId":"run:x","callId":"call:x","sequence":1,"tool":tool
        }))
        .unwrap()
    }

    #[test]
    fn reads_count_calls_and_show_only_recorded_paths() {
        let read = activity(json!({
            "operation":"fs.read","resources":[{"kind":"workspacePath","workspaceId":"ws:x",
            "logicalPath":"src/lib.rs","label":"lib.rs"}]
        }));
        let command = activity(json!({
            "operation":"bash","resources":[],
            "projectionError":{"code":"projection_invalid","message":"details unavailable"}
        }));
        let group = [&read, &read, &command];
        assert_eq!(
            group_summary(Language::ZhCn, &group),
            "读取 2 次 · 执行 1 条命令"
        );
        assert_eq!(group_summary(Language::EnUs, &group), "2 reads · 1 command");
        assert_eq!(
            summary(Language::EnUs, &read),
            ("Read".into(), "src/lib.rs".into(), String::new())
        );
        assert_eq!(details(Language::ZhCn, &read), ["/open ws:x src/lib.rs"]);
    }

    #[test]
    fn failed_command_keeps_diagnostics_and_neutralizes_control_characters() {
        let mut task = activity(json!({
            "operation":"bash","resources":[],"error":{"code":"test_failed","message":"native diagnostic"},
            "process":{"jobId":"job:x","command":"echo ok\nexit 1",
            "output":{"stdout":"ok","stderr":"\u{1b}[31merr\rnext","stdoutBytes":2,"stderrBytes":13,"truncated":true},
            "result":{"durationMs":58,"exitCode":1,"timedOut":false}}
        }));
        task.status = "failed".into();
        let (_, target, meta) = summary(Language::ZhCn, &task);
        assert_eq!(target, "echo ok …");
        assert_eq!(meta, "退出码 1 · 58 ms · 已截断");
        let lines = details(Language::ZhCn, &task);
        assert!(lines[0].contains("native diagnostic"));
        assert!(lines.iter().all(|line| !line.contains(char::is_control)));
        assert!(lines.ends_with(&["next".into(), "stdout:".into(), "ok".into()]));
    }

    #[test]
    fn live_output_replaces_an_older_process_snapshot() {
        let mut task = activity(json!({
            "operation":"bash","resources":[],"process":{"jobId":"job:x","command":"build",
            "output":{"stdout":"old","stderr":"","stdoutBytes":3,"stderrBytes":0,"truncated":false}}
        }));
        task.status = "active".into();
        task.live_output = Some(
            serde_json::from_value(json!({
                "stdout":"new","stderr":"","stdoutBytes":3,"stderrBytes":0,"truncated":false
            }))
            .unwrap(),
        );
        assert_eq!(
            details(Language::EnUs, &task),
            ["$ build", "stdout:", "new"]
        );
    }
}
