//! A decision is bound to the operation the human actually inspected, not its displayed ordinal.
use crate::i18n::Language;
use crate::terminal_editor::wrapped_lines;
use achbit_host_connection::plugin_artifact::NativePlugin;
use achbit_kernel_client::{
    approval_response_command, cancel_command, reassess_command, ApprovalProjection,
    ApprovalRecovery, EffectPreview, HttpKernelClient, SessionProjection, AUTHORIZATION_OPTIONS,
};
use unicode_width::UnicodeWidthStr;

/// Keep the Kernel target, argument and human-readable action in agreement.
/// Custom warnings and broader grants always keep their original summary.
pub(crate) fn plugin_setup_summary(l: Language, preview: &EffectPreview) -> Option<String> {
    let op = preview.operation.as_ref()?;
    let (prefix, key) = match op.tool_name.as_str() {
        "plugin.install" => ("official-market:", "agent.approval.installPlugin"),
        "plugin.enable" => ("official-plugin:", "agent.approval.enablePlugin"),
        _ => return None,
    };
    let id = op.arguments.get("registrationId")?.as_str()?;
    let plugin = NativePlugin::from_registration(id)?;
    let [target] = preview.logical_targets.as_slice() else {
        return None;
    };
    if target.strip_prefix(prefix) != Some(id)
        || op.arguments.len() != 1
        || op.execution_scope.is_some()
        || preview.effects != ["external"]
        || preview.authorization_scope.is_some()
        || preview.authorization_context.is_some()
        || preview
            .authorization_scopes
            .as_deref()
            .is_some_and(|v| !v.is_empty())
        || preview.summary
            != Language::EnUs.format(
                "agent.approval.runTarget",
                &[op.tool_name.clone(), target.clone()],
            )
    {
        return None;
    }
    let name = l.text(&format!("plugins.builtin.{}.name", plugin.slug()));
    Some(l.format(key, &[name.to_owned()]))
}

/// Old Hosts embedded login instructions in their summary. Leave that text and
/// custom warnings intact and add guidance only to a plain operation summary.
pub(crate) fn github_connection_hint(l: Language, preview: &EffectPreview) -> Option<&'static str> {
    if preview.review_policy.as_ref()?["githubConnection"] != true {
        return None;
    }
    let tool = &preview.operation.as_ref()?.tool_name;
    let summary = if preview.logical_targets.is_empty() {
        Language::EnUs.format("agent.approval.runTool", std::slice::from_ref(tool))
    } else {
        Language::EnUs.format(
            "agent.approval.runTarget",
            &[tool.clone(), preview.logical_targets.join(", ")],
        )
    };
    (preview.summary == summary).then(|| l.text("agent.approval.githubConnection"))
}

pub(crate) fn recovery_reason(l: Language, recovery: ApprovalRecovery) -> &'static str {
    l.text(match recovery {
        ApprovalRecovery::Reassess => "agent.approval.restart",
        ApprovalRecovery::Stop => "agent.approval.stopOnly",
        ApprovalRecovery::Retry => "agent.approval.retry",
    })
}

pub(crate) fn recovery_hint(l: Language, recovery: ApprovalRecovery) -> String {
    let reason = recovery_reason(l, recovery);
    let actions = recovery_actions(l, recovery)
        .into_iter()
        .map(|(command, label)| format!("/{command} {label}"))
        .collect::<Vec<_>>()
        .join(" · ");
    format!("{reason}\n{actions}")
}

pub(crate) fn recovery_actions(
    l: Language,
    recovery: ApprovalRecovery,
) -> Vec<(&'static str, String)> {
    let mut actions = Vec::new();
    if recovery != ApprovalRecovery::Stop {
        actions.push(("reassess", l.text("agent.approval.reassess").into()));
    }
    if recovery != ApprovalRecovery::Retry {
        actions.push(("cancel", l.text("agent.approval.stopRun").into()));
    }
    actions
}

/// Keep explicit read/write directions even when both refer to the same path.
/// A future or malformed access payload is still inspectable in its original form.
pub fn file_scope(preview: &EffectPreview, edit_path: Option<&str>) -> Vec<String> {
    let mut lines = Vec::new();
    let mut shown = std::collections::HashSet::new();
    if let Some(value) = &preview.file_access {
        let known = value.as_object().is_some_and(|fields| {
            fields.iter().all(|(name, paths)| {
                matches!(name.as_str(), "read" | "write")
                    && paths
                        .as_array()
                        .is_some_and(|list| list.iter().all(serde_json::Value::is_string))
            })
        });
        if known {
            for access in ["read", "write"] {
                for path in value[access]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|v| v.as_str())
                {
                    lines.push(format!("{access}: {path}"));
                    shown.insert(path);
                }
            }
        } else {
            lines.push(value.to_string());
        }
    }
    for target in edit_path
        .into_iter()
        .chain(preview.logical_targets.iter().map(String::as_str))
    {
        if shown.insert(target) {
            lines.push(target.to_owned());
        }
    }
    lines
}

#[derive(Clone)]
struct Target {
    recovery: Option<ApprovalRecovery>,
    session: String,
    approval: ApprovalProjection,
}
#[derive(Default)]
pub struct ApprovalMenu {
    origin: String,
    items: Vec<Target>,
    request: usize,
    action: Option<usize>,
    offset: usize,
    visible_choice: std::cell::Cell<bool>,
}
impl ApprovalMenu {
    pub fn open(&self) -> bool {
        !self.items.is_empty()
    }
    pub fn close(&mut self) {
        *self = Self::default()
    }
    pub async fn load(
        &mut self,
        c: &HttpKernelClient,
        p: &SessionProjection,
    ) -> Result<SessionProjection, String> {
        let fresh = c
            .conversation_projection(&p.session_id)
            .await
            .map_err(|e| e.to_string())?;
        let p = &fresh;
        let mut items = p
            .human_approvals()
            .cloned()
            .map(|approval| Target {
                session: p.session_id.clone(),
                recovery: p.approval_recovery(),
                approval,
            })
            .collect::<Vec<_>>();
        // The first route carries the first approval. Other decisions are read
        // by the detail view only when there is no approval to pick.
        for route in p
            .pending_decision_children()
            .filter(|route| route.approval.is_some())
        {
            let child = c
                .conversation_projection(&route.agent_session_id)
                .await
                .map_err(|e| e.to_string())?;
            for a in child.human_approvals() {
                if advertised(p, &child.session_id, a) {
                    items.push(Target {
                        session: child.session_id.clone(),
                        recovery: child.approval_recovery(),
                        approval: a.clone(),
                    })
                }
            }
        }
        *self = Self {
            origin: p.session_id.clone(),
            items,
            ..Self::default()
        };
        Ok(fresh)
    }
    fn choices(&self, l: Language) -> Vec<(&'static str, String)> {
        let target = &self.items[self.request];
        if let Some(recovery) = target.recovery {
            return recovery_actions(l, recovery);
        }
        let a = &target.approval;
        let mut v = vec![
            ("deny", l.text("terminal.deny").into()),
            ("allow", l.text("terminal.allow").into()),
        ];
        for &(scope, code) in AUTHORIZATION_OPTIONS {
            if a.preview
                .authorization_scopes
                .iter()
                .flatten()
                .any(|s| s == scope)
            {
                v.push((
                    code,
                    l.text(&format!("agent.permission.scope.{scope}"))
                        .to_owned(),
                ))
            }
        }
        v
    }
    pub fn move_by(&mut self, l: Language, n: isize) {
        let count = self
            .action
            .map_or(self.items.len(), |_| self.choices(l).len());
        if count == 0 {
            return;
        }
        let ix = self.action.as_mut().unwrap_or(&mut self.request);
        *ix = (*ix as isize + n).rem_euclid(count as isize) as usize;
        self.offset = 0;
        self.visible_choice.set(false);
    }
    pub fn scroll(&mut self, n: isize) {
        self.offset = self.offset.saturating_add_signed(n)
    }
    pub fn rows(&self, l: Language, height: usize, width: u16) -> Vec<String> {
        self.visible_choice.set(false);
        if !self.open() || height == 0 || width == 0 {
            return vec![];
        }
        let t = &self.items[self.request];
        let a = &t.approval;
        let title = format!(
            "{} {}/{}",
            l.text("terminal.decisions"),
            self.request + 1,
            self.items.len()
        );
        let header = format!("{title} · {}", t.session);
        // /decision retains record IDs. Distinguish child sessions and concurrent requests here.
        let identify = self.origin != t.session || self.items.len() > 1 || t.recovery.is_some();
        let show_session = identify && header.width() <= usize::from(width);
        let mut rows = vec![if show_session { header } else { title }];
        let mut details = Vec::new();
        if let Some(recovery) = t.recovery {
            details.push(recovery_reason(l, recovery).to_owned());
        }
        details
            .push(plugin_setup_summary(l, &a.preview).unwrap_or_else(|| a.preview.summary.clone()));
        if t.recovery.is_none() {
            if let Some(hint) = github_connection_hint(l, &a.preview) {
                details.push(hint.to_owned());
            }
        }
        let mut edit_path = None;
        if let Some(op) = &a.preview.operation {
            details.push(
                [
                    Some(op.tool_name.as_str()),
                    op.workspace_root.as_deref(),
                    op.execution_scope.as_deref(),
                ]
                .into_iter()
                .flatten()
                .collect::<Vec<_>>()
                .join(" · "),
            );
            if op.tool_name == "fs.edit" && op.arguments.get("edits").is_some_and(|v| v.is_array())
            {
                edit_path = op.arguments.get("path").and_then(|v| v.as_str());
                details.push(l.text("terminal.proposed").into());
                for e in op.arguments["edits"].as_array().unwrap() {
                    for (field, sign) in [("oldText", "−"), ("newText", "+")] {
                        details.extend(
                            e[field]
                                .as_str()
                                .into_iter()
                                .flat_map(str::lines)
                                .map(|s| format!("{sign} {s}")),
                        )
                    }
                }
            } else {
                details.extend(
                    serde_json::to_string_pretty(&op.arguments)
                        .unwrap_or_default()
                        .lines()
                        .map(str::to_owned),
                )
            }
        }
        details.extend(file_scope(&a.preview, edit_path));
        if let Some(v) = &a.preview.review {
            if let Some(reason) = v["reason"].as_str() {
                details.push(reason.into())
            }
        }
        if identify {
            if !show_session {
                details.push(t.session.clone());
            }
            details.push(format!("{} · {} · {}", a.run_id, a.call_id, a.approval_id));
        }
        let details: Vec<_> = details
            .iter()
            .flat_map(|s| wrapped_lines(s, width))
            .collect();
        let options = if let Some(ix) = self.action {
            self.choices(l)
                .into_iter()
                .enumerate()
                .map(|(i, (_, label))| format!("{} {label}", if i == ix { ">" } else { " " }))
                .collect::<Vec<_>>()
        } else {
            vec![l.text("terminal.chooseRequest").into()]
        };
        let max_opts = height.saturating_sub(5).max(1);
        let selected = self.action.unwrap_or(0);
        let begin = selected.saturating_sub(max_opts - 1);
        let mut option_lines: Vec<_> = options
            .iter()
            .skip(begin)
            .take(max_opts)
            .flat_map(|label| wrapped_lines(label, width))
            .collect();
        if option_lines.len() > max_opts {
            // Keep the full selected scope, including task vs. conversation.
            option_lines = wrapped_lines(&options[selected], width);
        }
        let hint = [
            l.text("terminal.decisionKeys"),
            "↑/↓ · PgUp/PgDn · Enter · Esc",
            "↑/↓ PgUp/PgDn Enter Esc",
            "Enter Esc",
        ]
        .into_iter()
        .find(|s| s.width() <= usize::from(width));
        let room =
            height.saturating_sub(rows.len() + option_lines.len() + usize::from(hint.is_some()));
        if room == 0 || hint.is_none() {
            return vec![if width >= 5 { "↕ Esc" } else { "↕" }.to_owned()];
        }
        // Both shells send four lines per PgUp/PgDn. Shorter viewports must not skip warnings.
        let offset = self.offset / 4 * room.min(4);
        rows.extend(
            details
                .iter()
                .skip(offset.min(details.len().saturating_sub(room)))
                .take(room)
                .cloned(),
        );
        rows.extend(option_lines);
        rows.extend(hint.map(str::to_owned));
        self.visible_choice.set(self.action.is_some());
        rows
    }
    pub async fn enter(
        &mut self,
        l: Language,
        c: &HttpKernelClient,
        view: &str,
        id: &str,
    ) -> Result<(), String> {
        if !self.open() {
            return Ok(());
        }
        let Some(ix) = self.action else {
            self.action = Some(0);
            return Ok(());
        };
        // A resize or queued key can hide the selected scope before confirmation.
        if !self.visible_choice.get() {
            return Ok(());
        }
        let code = self.choices(l)[ix].0;
        let t = self.items[self.request].clone();
        let origin = std::mem::take(&mut self.origin);
        self.close();
        let changed = || l.text("tui.childDecisionChanged").to_owned();
        if view != origin {
            return Err(changed());
        }
        if view != t.session {
            let p = c
                .conversation_projection(view)
                .await
                .map_err(|e| e.to_string())?;
            if !advertised(&p, &t.session, &t.approval) {
                return Err(changed());
            }
        }
        let current = c
            .conversation_projection(&t.session)
            .await
            .map_err(|e| e.to_string())?;
        if current.approval_recovery() != t.recovery
            || !current.human_approvals().any(|a| a == &t.approval)
        {
            return Err(changed());
        }
        let cmd = match code {
            "reassess" => reassess_command(&t.session, id, &t.approval.run_id),
            "cancel" => cancel_command(&t.session, id, &t.approval.run_id),
            _ => approval_response_command(&t.session, id, &t.approval, code),
        };
        let ack = c
            .submit_conversation_command(&t.session, &cmd)
            .await
            .map_err(|e| e.to_string())?;
        if ack.status == "rejected" {
            return Err(ack
                .error
                .map(|e| format!("{}: {}", e.code, e.message))
                .unwrap_or_else(changed));
        }
        Ok(())
    }
}
fn advertised(p: &SessionProjection, sid: &str, a: &ApprovalProjection) -> bool {
    p.pending_agent_decisions.iter().flatten().any(|r| {
        r.agent_session_id == sid
            && r.run_id == a.run_id
            && r.approval
                .as_ref()
                .is_some_and(|v| v.call_id == a.call_id && v.approval_id == a.approval_id)
    })
}

#[test]
fn plugin_setup_displays_only_the_bound_single_action_and_keeps_warnings() {
    for (tool, target, name, action, chinese) in [
        (
            "plugin.install",
            "official-market:native:achbit-pdf",
            "PDF Reader",
            "Download",
            "下载",
        ),
        (
            "plugin.enable",
            "official-plugin:native:achbit-arxiv",
            "arXiv",
            "Enable",
            "启用",
        ),
    ] {
        let mut preview: EffectPreview = serde_json::from_value(serde_json::json!({
            "summary": format!("Run {tool}: {target}"),
            "logicalTargets": [target], "effects": ["external"],
            "operation": {"toolName":tool,"arguments":{"registrationId":target.split_once(':').unwrap().1}}
        })).unwrap();
        let text = plugin_setup_summary(Language::EnUs, &preview).unwrap();
        assert!(text.contains(action) && text.contains(name));
        assert!(plugin_setup_summary(Language::ZhCn, &preview)
            .unwrap()
            .contains(chinese));
        preview.authorization_scopes = Some(vec!["runCommand".to_owned()]);
        assert!(plugin_setup_summary(Language::EnUs, &preview).is_none());
        preview.authorization_scopes = None;
        preview.summary = "custom warning".to_owned();
        assert!(plugin_setup_summary(Language::EnUs, &preview).is_none());
        preview.summary = format!("Run {tool}: {target}");
        preview.operation.as_mut().unwrap().arguments.insert(
            "registrationId".to_owned(),
            serde_json::json!("native:other"),
        );
        assert!(plugin_setup_summary(Language::EnUs, &preview).is_none());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn menu(summary: &str) -> ApprovalMenu {
        let p = crate::conversation_input::fixtures::approval_projection(&["one"]);
        let mut approval = p.human_approvals().next().unwrap().clone();
        approval.preview.summary = summary.into();
        ApprovalMenu {
            items: vec![Target {
                session: p.session_id,
                recovery: None,
                approval,
            }],
            action: Some(1),
            ..Default::default()
        }
    }

    #[test]
    fn plugin_menu_shows_one_bound_action_without_hiding_a_warning() {
        let mut m = menu("");
        m.origin = m.items[0].session.clone();
        m.items[0].approval.preview = serde_json::from_value(serde_json::json!({
            "summary": "Run plugin.install: official-market:native:achbit-pdf",
            "logicalTargets": ["official-market:native:achbit-pdf"], "effects": ["external"],
            "operation": {"toolName":"plugin.install","arguments":{"registrationId":"native:achbit-pdf"}}
        }))
        .unwrap();
        for (l, action) in [
            (Language::EnUs, "Download PDF Reader"),
            (Language::ZhCn, "下载"),
        ] {
            let rows = m.rows(l, 16, 72).concat();
            assert_eq!(rows.matches(action).count(), 1, "{rows}");
            assert!(rows.contains(l.text("terminal.allow")));
            assert!(rows.contains(l.text("terminal.deny")));
            assert_eq!(m.choices(l).len(), 2);
        }
        m.items[0].approval.preview.summary = "Changed target\nCheck before allowing".into();
        let rows = m.rows(Language::EnUs, 16, 72).concat();
        assert!(rows.contains("Changed target") && rows.contains("Check before allowing"));
        assert!(!rows.contains("Download PDF Reader"));
    }

    #[test]
    fn approval_menu_fits_summary_and_keys_once() {
        for l in [Language::ZhCn, Language::EnUs] {
            let m = menu("Write export checklist · docs/export-checklist.md");
            for (height, width) in [(18, 116), (5, 30), (6, 46)] {
                let rows = m.rows(l, height, width);
                let text = rows.concat();
                assert_eq!(
                    text.matches("Write export checklist").count(),
                    1,
                    "{rows:?}"
                );
                assert!(text.contains("docs/export-checklist.md"), "{rows:?}");
                assert!(
                    rows.len() <= height
                        && rows.iter().all(|row| row.width() <= usize::from(width)),
                    "{rows:?}"
                );
                let hint = rows.last().unwrap();
                for key in ["↑/↓", "PgUp/PgDn", "Enter", "Esc"] {
                    assert!(hint.contains(key), "{rows:?}");
                }
                assert!(rows.contains(&format!("> {}", l.text("terminal.allow"))));
            }
        }
    }

    #[tokio::test]
    async fn client_repair_hidden_choice_cannot_submit_an_approval() {
        let client = HttpKernelClient::new(
            achbit_kernel_client::KernelClientConfig::new("http://127.0.0.1:1")
                .with_host_shell_token(format!("achost_{}", "01".repeat(32))),
        )
        .unwrap();
        for language in [Language::ZhCn, Language::EnUs] {
            for (height, width) in [(0, 80), (3, 80), (4, 1)] {
                let mut m = menu("Write file");
                m.origin = m.items[0].session.clone();
                m.rows(language, 12, 80);
                m.rows(language, height, width);
                m.enter(language, &client, "session:test", "command:test")
                    .await
                    .unwrap();
                assert!(m.open());
                let visible = m.rows(language, 12, 80).join("\n");
                assert!(
                    visible.contains("Write file")
                        && visible.contains(language.text("terminal.allow"))
                );
            }
        }
    }

    #[test]
    fn approval_menu_distinguishes_access_without_repeating_the_same_target() {
        let mut m = menu("Write checklist");
        let item = &mut m.items[0];
        m.origin = item.session.clone();
        let p = &mut item.approval.preview;
        p.operation = Some(
            serde_json::from_value(serde_json::json!({
              "toolName": "fs.edit", "arguments":{
                "path":"notes.txt", "edits":[{"oldText":"a", "newText":"b"}]
              }
            }))
            .unwrap(),
        );
        p.logical_targets = vec!["notes.txt".into(), "other.txt".into()];
        p.file_access = Some(serde_json::json!({"write":["notes.txt"], "read":["ref.txt"]}));
        let screen = m.rows(Language::EnUs, 20, 100).join("\n");
        assert_eq!(screen.matches("notes.txt").count(), 1, "{screen}");
        for text in [
            "write: notes.txt",
            "read: ref.txt",
            "other.txt",
            "− a",
            "+ b",
        ] {
            assert!(screen.contains(text), "{screen}");
        }
        assert!(!screen.contains("approval:one"), "{screen}");
        m.items[0].session = "session:child".into();
        let child = m.rows(Language::EnUs, 20, 100).join("\n");
        assert!(child.contains("session:child") && child.contains("approval:one"));
    }

    #[test]
    fn approval_menu_short_pages_keep_every_warning_line() {
        let warning = "Warning\nline 2\nline 3\nline 4\nline 5\nline 6";
        let mut m = menu(warning);
        let mut seen = Vec::new();
        for _ in 0..3 {
            seen.extend(m.rows(Language::EnUs, 5, 30));
            m.scroll(4);
        }
        for line in warning.lines() {
            assert!(
                seen.iter().any(|row| row == line),
                "{line} missing in {seen:?}"
            );
        }
        m.scroll(-12);
        assert!(m
            .rows(Language::EnUs, 5, 30)
            .iter()
            .any(|row| row == "Warning"));
    }
}
