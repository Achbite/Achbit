use super::*;
use crossterm::event::{KeyCode as K, KeyEvent, KeyModifiers as M};
fn fixture() -> TuiApp {
    let mut app = test_app();
    app.initialized = true;
    app.push_input_text("keep draft");
    let mut p = waiting_projection("pendingPlan", serde_json::Value::Null);
    p.run.as_mut().unwrap().status = "completed".into();
    for i in 1..=3 {
        let mut a = json!({
            "activityId":format!("tool:{i}"),"kind":"tool","status":"completed","label":"fs.read",
            "runId":"run:test","callId":format!("call:{i}"),"sequence":i,
            "tool":{"operation":"fs.read","resources":[{"kind":"workspacePath","workspaceId":"files",
            "logicalPath":format!("docs/file{i}.md"),"label":format!("file{i}.md")}]}
        });
        if i == 3 {
            a["status"] = json!("failed");
            a["tool"]["error"] = json!({"code":"check_failure","message":"check-path"});
        }
        p.activities.push(serde_json::from_value(a).unwrap());
    }
    p.timeline = serde_json::from_value(json!([
        {"kind":"toolGroup","timelineId":"g","sequence":1,"providerRequestId":"p","activityIds":["tool:1","tool:2"]},
        {"kind":"toolGroup","timelineId":"h","sequence":3,"providerRequestId":"q","activityIds":["tool:3"]}
    ])).unwrap();
    app.replace_projection(Some(p));
    app
}
async fn press(app: &mut TuiApp, code: K, modifiers: M) {
    assert!(app.terminal_key(KeyEvent::new(code, modifiers), 100).await);
}
#[tokio::test]
async fn tui_tone_preserves_failure_emphasis_on_focus_and_separates_output_from_status() {
    use crate::mascot::Palette;
    use ratatui::{
        backend::TestBackend,
        buffer::Buffer,
        style::{Color, Modifier},
        Terminal,
    };
    let draw = |app: &TuiApp| {
        let mut terminal = Terminal::new(TestBackend::new(100, 32)).unwrap();
        terminal
            .draw(|frame| app.renderer().draw(frame, app))
            .unwrap();
        terminal.backend().buffer().clone()
    };
    let find =
        |b: &Buffer, label: &str| b.content.iter().position(|c| c.symbol() == label).unwrap();
    for palette in [Palette::Rgb, Palette::Indexed, Palette::Mono] {
        let mut app = fixture();
        app.appearance.palette = palette;
        let before = draw(&app);
        let error = find(&before, "!");
        let done = find(&before, "✓");
        assert_ne!(before.content[done].fg, before.content[done + 2].fg);
        press(&mut app, K::Tab, M::NONE).await;
        draw(&app);
        press(&mut app, K::Tab, M::NONE).await;
        let focused = draw(&app);
        assert_eq!(before.content[error].fg, focused.content[error].fg);
        if palette == Palette::Mono {
            assert!(focused.content[error].modifier.contains(Modifier::REVERSED));
        } else {
            assert_ne!(focused.content[error].bg, Color::Reset);
        }
        press(&mut app, K::Esc, M::NONE).await;
        press(&mut app, K::Char('o'), M::CONTROL).await;
        let expanded = draw(&app);
        let open = expanded
            .content
            .windows(5)
            .position(|cells| {
                cells
                    .iter()
                    .map(|c| c.symbol())
                    .eq(["/", "o", "p", "e", "n"])
            })
            .unwrap();
        let detail = expanded.content[open].bg;
        assert_eq!(detail, expanded.content[open / 100 * 100 + 90].bg);
        assert_eq!(detail == Color::Reset, palette == Palette::Mono);
        assert_eq!(expanded.content[open - 100].bg, Color::Reset);
        assert_eq!(app.input(), "keep draft");
    }
}

#[tokio::test]
async fn mouse_and_keyboard_open_individual_reads_without_submitting_the_draft() {
    let mut app = fixture();
    let folded = screen_rows(&app, 100, 32);
    let text = folded.join("\n");
    assert!(
        text.contains("读取 2 次") && text.contains("check-path"),
        "{text}"
    );
    assert!(!text.contains("tool:1") && !text.contains("file1.md"));
    let y = folded
        .iter()
        .position(|s| s.contains("▸") && s.contains("读取 2 次"))
        .unwrap();
    app.turn_click(13, y as u16);
    let list = screen_rows(&app, 100, 32);
    assert!(list[y].contains("▾") && list[y + 1].contains("file1.md"));
    for k in [K::Tab, K::Tab, K::Enter] {
        press(&mut app, k, M::NONE).await;
    }
    let detail = screen_rows(&app, 100, 32).join("\n");
    assert!(
        detail.contains("/open files docs/file1.md")
            && !detail.contains("/open files docs/file2.md"),
        "{detail}"
    );
    press(&mut app, K::Esc, M::NONE).await;
    press(&mut app, K::Char('o'), M::CONTROL).await;
    let open = screen_rows(&app, 100, 32).join("\n");
    assert!(
        open.contains("/open files docs/file2.md") && open.contains("全部收起"),
        "{open}"
    );
    press(&mut app, K::Char('o'), M::CONTROL).await;
    assert_eq!(folded, screen_rows(&app, 100, 32));
    assert_eq!(app.input(), "keep draft");
}
#[tokio::test]
async fn new_messages_count_once_and_ctrl_end_restores_follow() {
    let mut app = fixture();
    for i in 4..=25 {
        let p = app.projection.as_mut().unwrap();
        p.revision += 1;
        p.messages.push(serde_json::from_value(json!({"messageId":format!("m{i}"),"sequence":i,"role":"assistant",
            "content":format!("answer-{i}"),"createdAt":"now","filesystemReferences":[],"pluginSelections":[]})).unwrap());
        p.timeline.push(serde_json::from_value(json!({"kind":"message","timelineId":format!("t{i}"),"sequence":i,"messageId":format!("m{i}")})).unwrap());
        if i == 23 {
            screen_rows(&app, 100, 18);
            app.scroll_lines(false, 12);
        }
    }
    for _ in 0..2 {
        let shown = screen_rows(&app, 100, 18).join("\n");
        assert!(
            shown.contains("2 条新消息") && !shown.contains("answer-25"),
            "{shown}"
        );
    }
    press(&mut app, K::End, M::CONTROL).await;
    let text = screen_rows(&app, 100, 18).join("\n");
    assert!(text.contains("answer-25") && !text.contains("F6"), "{text}");
    assert_eq!(app.input(), "keep draft");
}

#[tokio::test]
async fn failure_diagnostics_precede_a_long_script_and_extra_lines_reopen_in_place() {
    let mut app = fixture();
    let failed = &mut app.projection.as_mut().unwrap().activities[2];
    failed.tool=Some(serde_json::from_value(json!({
        "operation":"bash","resources":[],
        "process":{"jobId":"job:test","command":format!("python3 -\n{}script_end","line\n".repeat(10)),
        "output":{"stdout":"","stderr":"trace\nAssertionError: R1\n","stdoutBytes":0,"stderrBytes":25,"truncated":false},
        "result":{"durationMs":20,"exitCode":1,"timedOut":false}}
    })).unwrap());
    let folded = screen_rows(&app, 100, 32);
    assert!(folded.iter().any(|s| s.contains("AssertionError: R1")));
    let i = folded.iter().position(|s| s.contains("Bash")).unwrap();
    app.turn_click(10, i as u16);
    let open = screen_rows(&app, 100, 32);
    assert!(
        open.iter().any(|s| s.contains("stderr:"))
            && !open.iter().any(|s| s.contains("script_end"))
    );
    let j = open.iter().position(|s| s.contains("再看")).unwrap();
    app.turn_click(14, j as u16);
    let all = screen_rows(&app, 100, 32);
    assert!(all[j].contains("收起") && all.iter().any(|s| s.contains("script_end")));
    app.turn_click(14, j as u16);
    assert_eq!(open, screen_rows(&app, 100, 32));
    app.turn_click(10, i as u16);
    assert_eq!(folded, screen_rows(&app, 100, 32));
}

#[tokio::test]
async fn menu_owns_tool_rows_and_switching_sessions_drops_fold_state() {
    let mut app = fixture();
    let initial = screen_rows(&app, 48, 18);
    let y = initial
        .iter()
        .position(|s| s.contains("读取 2 次"))
        .unwrap();
    press(&mut app, K::F(4), M::NONE).await;
    screen_rows(&app, 48, 18);
    app.turn_click(11, y as u16);
    press(&mut app, K::Esc, M::NONE).await;
    assert_eq!(initial, screen_rows(&app, 48, 18));
    app.turn_click(11, y as u16);
    assert!(screen_rows(&app, 48, 18)[y + 1].contains("file1.md"));
    assert!(screen_rows(&app, 100, 28).join("\n").contains("file1.md"));
    let mut next = app.projection.clone().unwrap();
    next.session_id = "session:next".into();
    app.replace_projection(Some(next));
    assert_eq!(initial, screen_rows(&app, 48, 18));
}

#[tokio::test]
async fn wrapped_paths_keep_the_detail_guide_after_resize() {
    let mut app = fixture();
    screen_rows(&app, 100, 32);
    press(&mut app, K::Char('o'), M::CONTROL).await;
    let wide = screen_rows(&app, 100, 32);
    let narrow = screen_rows(&app, 32, 32);
    let index = narrow
        .iter()
        .position(|row| row.contains("/open files"))
        .unwrap();
    assert!(narrow[index + 1].contains("docs/file1.md"));
    assert_eq!(narrow[index].find('│'), narrow[index + 1].find('│'));
    assert_eq!(wide, screen_rows(&app, 100, 32));
}
