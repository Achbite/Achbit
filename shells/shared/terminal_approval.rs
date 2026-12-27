//! A decision is bound to the operation the human actually inspected, not its displayed ordinal.
use crate::i18n::Language;
use achbit_host_connection::plugin_artifact::NativePlugin;
use achbit_kernel_client::{
    approval_response_command, cancel_command, reassess_command, ApprovalProjection,
    ApprovalRecovery, EffectPreview, HttpKernelClient, SessionProjection, AUTHORIZATION_OPTIONS,
};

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

fn recovery_actions(l: Language, recovery: ApprovalRecovery) -> Vec<(&'static str, String)> {
    let mut actions = Vec::new();
    if recovery != ApprovalRecovery::Stop {
        actions.push(("reassess", l.text("agent.approval.reassess").into()));
    }
    if recovery != ApprovalRecovery::Retry {
        actions.push(("cancel", l.text("agent.approval.stopRun").into()));
    }
    actions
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
    ) -> Result<(), String> {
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
        for route in p.pending_decision_children() {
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
        Ok(())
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
    }
    pub fn scroll(&mut self, n: isize) {
        self.offset = self.offset.saturating_add_signed(n)
    }
    pub fn rows(&self, l: Language, height: usize, width: u16) -> Vec<String> {
        if !self.open() {
            return vec![];
        }
        let t = &self.items[self.request];
        let a = &t.approval;
        let summary =
            plugin_setup_summary(l, &a.preview).unwrap_or_else(|| a.preview.summary.clone());
        let mut rows = vec![
            format!(
                "{} {}/{} · {}",
                l.text("terminal.decisions"),
                self.request + 1,
                self.items.len(),
                t.session
            ),
            summary.lines().next().unwrap_or("").to_owned(),
        ];
        let mut details = Vec::new();
        if let Some(recovery) = t.recovery {
            details.push(recovery_reason(l, recovery).to_owned());
        }
        details.push(summary);
        if t.recovery.is_none() {
            if let Some(hint) = github_connection_hint(l, &a.preview) {
                details.push(hint.to_owned());
            }
        }
        if let Some(op) = &a.preview.operation {
            details.push(format!(
                "{} · {} {}",
                op.tool_name,
                op.workspace_root.as_deref().unwrap_or(""),
                op.execution_scope.as_deref().unwrap_or("")
            ));
            if op.tool_name == "fs.edit" && op.arguments.get("edits").is_some_and(|v| v.is_array())
            {
                if let Some(path) = op.arguments["path"].as_str() {
                    details.push(path.into())
                }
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
        details.extend(a.preview.logical_targets.iter().cloned());
        if let Some(v) = &a.preview.file_access {
            details.push(v.to_string())
        }
        if let Some(v) = &a.preview.review {
            if let Some(reason) = v["reason"].as_str() {
                details.push(reason.into())
            }
        }
        details.push(format!("{} · {} · {}", a.run_id, a.call_id, a.approval_id));
        let details: Vec<_> = details
            .iter()
            .flat_map(|s| crate::terminal_editor::wrapped_lines(s, width))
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
        let begin = self.action.unwrap_or(0).saturating_sub(max_opts - 1);
        let options: Vec<_> = options.into_iter().skip(begin).take(max_opts).collect();
        let room = height.saturating_sub(rows.len() + options.len() + 1).max(1);
        rows.extend(
            details
                .iter()
                .skip(self.offset.min(details.len().saturating_sub(room)))
                .take(room)
                .cloned(),
        );
        rows.extend(options);
        rows.push(l.text("terminal.decisionKeys").into());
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
