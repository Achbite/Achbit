use super::{checked_binding, page_state, require_main, Viewport};
use serde_json::{json, Value};
use tauri::{
    menu::{Menu, MenuItem, PredefinedMenuItem},
    AppHandle, Emitter, LogicalPosition, Webview,
};

const PREFIX: &str = "reader-tools/";

fn selection(id: &str) -> Option<(&str, &str, &str)> {
    let mut fields = id.strip_prefix(PREFIX)?.split('/');
    let (page, request, action) = (fields.next()?, fields.next()?, fields.next()?);
    if fields.next().is_some()
        || page.is_empty()
        || request.is_empty()
        || !matches!(
            action,
            "find" | "zoomOut" | "resetZoom" | "zoomIn" | "close"
        )
    {
        return None;
    }
    Some((page, request, action))
}

pub(crate) fn selected(app: &AppHandle, id: &str) {
    let Some((preview_id, request, action)) = selection(id) else {
        return;
    };
    let Ok(page) = page_state(app, preview_id) else {
        return;
    };
    if !page.visible || page.status == "closed" {
        return;
    }
    let _ = app.emit_to(
        page.binding.window_label.as_str(),
        "achbit:browser-chrome",
        json!({"previewId":preview_id,"menuRequest":request,"action":action}),
    );
}

#[tauri::command]
pub async fn achbit_browser_tools_menu(
    app: AppHandle,
    webview: Webview,
    binding: Value,
    preview_id: String,
    request_id: String,
    anchor: [f64; 2],
    language: String,
    busy: bool,
) -> Result<(), String> {
    require_main(&webview)?;
    let expected = checked_binding(&app, &binding)?;
    let page = page_state(&app, &preview_id)?;
    if !page.visible
        || page.status == "closed"
        || page.binding.window_label != expected.window_label
        || page.session_id.as_deref() != binding["sessionId"].as_str()
    {
        return Err("native_browser_tools_target_changed".into());
    }
    if request_id.len() > 64
        || request_id.is_empty()
        || !request_id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        || !anchor.iter().all(|n| n.is_finite() && *n >= 0.)
    {
        return Err("native_browser_tools_anchor_invalid".into());
    }
    let labels = crate::native_ui::language_pack(&language);
    let label = |key: &str| labels["messages"][key].as_str().unwrap_or(key).to_owned();
    let menu = Menu::new(&app).map_err(|e| e.to_string())?;
    let add = |action: &str, text: String, enabled: bool| -> tauri::Result<()> {
        let id = format!("{PREFIX}{preview_id}/{request_id}/{action}");
        menu.append(&MenuItem::with_id(&app, id, text, enabled, None::<&str>)?)
    };
    let separator = || -> tauri::Result<()> { menu.append(&PredefinedMenuItem::separator(&app)?) };
    let build = || -> tauri::Result<()> {
        add("find", label("reader.find"), true)?;
        if matches!(page.viewport, Viewport::Adaptive {}) {
            separator()?;
            add(
                "zoom",
                format!("{}   {:.0}%", label("reader.zoom"), page.zoom * 100.),
                false,
            )?;
            add(
                "zoomOut",
                label("reader.zoom.out"),
                !busy && page.zoom > 0.25,
            )?;
            add("resetZoom", label("reader.zoom.reset"), !busy)?;
            add("zoomIn", label("reader.zoom.in"), !busy && page.zoom < 3.)?;
        }
        separator()?;
        add("close", label("reader.page.close"), true)
    };
    build().map_err(|e| e.to_string())?;
    webview
        .window()
        .popup_menu_at(&menu, LogicalPosition::new(anchor[0], anchor[1]))
        .map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn browser_tools_selection_is_scoped_to_the_opening_and_supported_actions() {
        assert_eq!(
            selection("reader-tools/page-42/request-1/zoomIn"),
            Some(("page-42", "request-1", "zoomIn"))
        );
        for id in [
            "reload-interface",
            "reader-tools/page-42/request-1/zoom",
            "reader-tools/page-42/request-1/close/other",
            "reader-tools//r/find",
        ] {
            assert!(selection(id).is_none());
        }
    }
}
