use super::*;
use crate::conversation_input::fixtures::{pending_decisions, waiting_projection};
fn test_app() -> TuiApp {
    let client = HttpKernelClient::new(
        achbit_kernel_client::KernelClientConfig::new("http://127.0.0.1:1")
            .with_host_shell_token(format!("achost_{}", "01".repeat(32))),
    )
    .unwrap();
    TuiApp::new(
        client,
        Renderer::default(),
        TuiHostOptions {
            language: Language::ZhCn,
            workspace_path: None,
            session_id: None,
            plugin_uris: vec![],
        },
    )
}

fn screen_rows(app: &TuiApp, width: u16, height: u16) -> Vec<String> {
    use ratatui::{backend::TestBackend, text::Span, Terminal};
    let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
    terminal
        .draw(|frame| app.renderer().draw(frame, app))
        .unwrap();
    terminal
        .backend()
        .buffer()
        .content
        .chunks(width as usize)
        .map(|row| {
            let mut line = String::new();
            let mut column = 0;
            while column < row.len() {
                let symbol = row[column].symbol();
                line.push_str(symbol);
                column += Span::raw(symbol).width().max(1);
            }
            line.trim_end().to_string()
        })
        .collect()
}

mod commands;
mod interaction;
mod navigation;
mod tools;
mod viewport;
