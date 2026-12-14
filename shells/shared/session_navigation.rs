use crate::i18n::Language;
use achbit_kernel_client::{
    is_terminal_run_status, ConversationCatalog, ConversationSessionSummary, HttpKernelClient,
    SessionProjection,
};

pub fn ordered_sessions(mut catalog: ConversationCatalog) -> Vec<ConversationSessionSummary> {
    catalog.sessions.sort_by(|a, b| {
        b.updated_at
            .cmp(&a.updated_at)
            .then_with(|| a.id.cmp(&b.id))
    });
    catalog.sessions
}

// Numbers refer only to the last displayed snapshot, never to a freshly reordered catalog.
pub fn resolve_selector(
    language: Language,
    selector: &str,
    sessions: Option<&[ConversationSessionSummary]>,
) -> Result<String, String> {
    if selector.starts_with("session:")
        && selector.len() > "session:".len()
        && !selector
            .chars()
            .any(|c| c.is_whitespace() || c.is_control())
    {
        return Ok(selector.into());
    }
    if let Ok(number) = selector.parse::<usize>() {
        let sessions =
            sessions.ok_or_else(|| language.text("tui.sessionsListFirst").to_string())?;
        if let Some(session) = number.checked_sub(1).and_then(|index| sessions.get(index)) {
            return Ok(session.id.clone());
        }
    }
    Err(language.format("tui.sessionSelectionInvalid", &[selector.to_string()]))
}

/// Creation already returns the verified destination. Reopening it could
/// misreport a successful branch as failed if the next read is interrupted.
pub async fn branch(
    language: Language,
    client: &HttpKernelClient,
    source: &SessionProjection,
    selector: &str,
) -> Result<SessionProjection, String> {
    let message = if selector.is_empty() {
        source
            .last_assistant_message(0)
            .map(|message| message.message_id.as_str())
            .ok_or_else(|| language.text("cli.branchUsage").to_string())?
    } else {
        selector
    };
    client
        .branch_conversation(&source.session_id, message)
        .await
        .map_err(|error| error.to_string())
}

pub fn session_label(
    number: usize,
    session: &ConversationSessionSummary,
    current: Option<&str>,
) -> String {
    let title = session
        .title
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    let directories = session
        .workspace_bindings
        .iter()
        .map(|binding| {
            binding
                .display_name
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ")
        })
        .collect::<Vec<_>>()
        .join(", ");
    format!(
        "{} {number}. {title} · {} · {} · {directories}",
        if current == Some(session.id.as_str()) {
            "*"
        } else {
            " "
        },
        session.id,
        session.updated_at
    )
}

pub fn background_notice(
    language: Language,
    projection: Option<&SessionProjection>,
) -> Option<String> {
    projection
        .filter(|projection| {
            projection
                .run
                .as_ref()
                .is_some_and(|run| !is_terminal_run_status(&run.status))
        })
        .map(|projection| {
            language.format("tui.sessionBackground", &[projection.session_id.clone()])
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[tokio::test]
    async fn branch_uses_the_creation_receipt_even_if_the_host_disconnects() {
        use crate::conversation_input::fixtures::projection_value;
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let client = HttpKernelClient::new(
            achbit_kernel_client::KernelClientConfig::new(format!(
                "http://{}",
                listener.local_addr().unwrap()
            ))
            .with_host_shell_token(format!("achost_{}", "01".repeat(32))),
        )
        .unwrap();
        let source: SessionProjection = serde_json::from_value(projection_value()).unwrap();
        let server = async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            drop(listener);
            let mut request = Vec::new();
            let mut buffer = [0; 1024];
            while !request.ends_with(br#"{"messageId":"message:tip"}"#) {
                let count = socket.read(&mut buffer).await.unwrap();
                assert_ne!(count, 0);
                request.extend_from_slice(&buffer[..count]);
            }
            assert!(request.starts_with(b"POST /api/conversation/sessions/session:test/branch "));
            let mut destination = projection_value();
            destination["run"] = json!(null);
            destination["sessionId"] = json!("session:branch");
            destination["revision"] = json!(2);
            destination["timeline"] = json!([{
                "kind":"message","timelineId":"message:message:tip","sequence":2,
                "messageId":"message:tip","streamId":"stream:tip"
            }]);
            destination["messages"] = json!([{
                "messageId":"message:tip","role":"assistant","sequence":2,"createdAt":"now",
                "content":"selected reply","runId":"run:test","providerRequestId":"request:test",
                "filesystemReferences":[],"pluginSelections":[],
                "branchOrigin":{"sessionId":"session:test","messageId":"message:tip","sequence":2,"tip":true}
            }]);
            let body = json!({"ok":true,"data":destination}).to_string();
            socket.write_all(format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            ).as_bytes()).await.unwrap();
        };
        let (_, destination) = tokio::time::timeout(std::time::Duration::from_secs(5), async {
            tokio::join!(
                server,
                branch(Language::EnUs, &client, &source, "message:tip")
            )
        })
        .await
        .expect("one branch creation must finish");
        let destination = destination.unwrap();
        assert_eq!(destination.session_id, "session:branch");
        assert_eq!(
            destination.messages.last().unwrap().content,
            "selected reply"
        );
    }

    #[test]
    fn selectors_keep_the_displayed_order_and_require_a_snapshot_for_numbers() {
        let catalog: ConversationCatalog = serde_json::from_value(json!({"projects":[], "sessions":[
            {"id":"session:old", "title":"Old", "workspaceBindings":[], "createdAt":"1", "updatedAt":"1"},
            {"id":"session:new", "title":"New", "workspaceBindings":[], "createdAt":"2", "updatedAt":"2"}
        ]})).unwrap();
        let sessions = ordered_sessions(catalog);
        assert_eq!(
            resolve_selector(Language::ZhCn, "1", Some(&sessions)).unwrap(),
            "session:new"
        );
        assert_eq!(
            resolve_selector(Language::ZhCn, "session:unknown", None).unwrap(),
            "session:unknown"
        );
        for selector in ["0", "3", "bad", "session:", "session:with space"] {
            assert!(resolve_selector(Language::ZhCn, selector, Some(&sessions)).is_err());
        }
        assert!(resolve_selector(Language::ZhCn, "1", None).is_err());
    }
}
