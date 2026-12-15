//! An ordinary NSWindow cannot follow another app into its full-screen Space.
//! Tauri owns the WebView and its IPC. AppKit presents the same view in a
//! nonactivating panel so grabbing the pet leaves the active app in place.
use objc2::{rc::Retained, MainThreadOnly};
use objc2_app_kit::{
    NSAutoresizingMaskOptions as Resize, NSBackingStoreType, NSColor, NSFloatingWindowLevel,
    NSPanel, NSWindowCollectionBehavior as Behavior, NSWindowStyleMask,
};
use objc2_foundation::{ns_string, NSPoint, NSRect, NSSize};
use std::cell::RefCell;
use tauri::{Manager, WebviewWindow};

thread_local! {
    static PANEL: RefCell<Option<Retained<NSPanel>>> = const { RefCell::new(None) };
}

pub(super) fn attach(window: &WebviewWindow) -> Result<(), String> {
    let app = window.app_handle().clone();
    window
        .with_webview(move |platform| {
            let view = crate::native_browser::macos_webview(platform);
            let panel = NSPanel::initWithContentRect_styleMask_backing_defer(
                NSPanel::alloc(view.mtm()),
                view.frame(),
                NSWindowStyleMask::NonactivatingPanel,
                NSBackingStoreType::Buffered,
                false,
            );
            panel.setTitle(ns_string!("Achbit Pet"));
            panel.setOpaque(false);
            panel.setBackgroundColor(Some(&NSColor::clearColor()));
            panel.setHasShadow(false);
            panel.setLevel(NSFloatingWindowLevel);
            panel.setHidesOnDeactivate(false);
            panel.setBecomesKeyOnlyIfNeeded(true);
            panel.setExcludedFromWindowsMenu(true);
            panel.setCollectionBehavior(Behavior::CanJoinAllSpaces | Behavior::FullScreenAuxiliary);
            // A reparented WKWebView used as the panel root can keep painting
            // against its original bottom edge even after its DOM has resized.
            // Keep AppKit's unflipped content view and fit the webview inside it.
            let content = panel
                .contentView()
                .expect("new pet panel has a content view");
            view.setFrame(content.bounds());
            view.setAutoresizingMask(Resize::ViewWidthSizable | Resize::ViewHeightSizable);
            content.addSubview(&view);
            super::quick::install(&app, Retained::as_ptr(&panel).cast());
            PANEL.replace(Some(panel));
        })
        .map_err(|e| e.to_string())
}

pub(super) fn place(
    window: &WebviewWindow,
    x: f64,
    y: f64,
    frame: super::Frame,
) -> Result<(), String> {
    let primary = window
        .primary_monitor()
        .map_err(|e| e.to_string())?
        .ok_or("pet_monitor_unavailable")?;
    let top = primary.size().height as f64 / primary.scale_factor();
    window
        .run_on_main_thread(move || {
            PANEL.with_borrow(|current| {
                if let Some(panel) = current {
                    let origin = NSPoint::new(x, top - y - frame.height);
                    let size = NSSize::new(frame.width, frame.height);
                    panel.setFrame_display(NSRect::new(origin, size), true);
                    if !panel.isVisible() {
                        panel.orderFrontRegardless();
                    }
                }
            });
        })
        .map_err(|e| e.to_string())
}

// A cursor-only popup opens in the workbench's Space. Anchor to the displayed
// panel so the user can choose a chat before switching applications.
pub(super) fn popup(
    window: &WebviewWindow,
    menu: impl tauri::menu::ContextMenu + 'static,
    anchor: [f64; 2],
) -> Result<(), String> {
    window
        .run_on_main_thread(move || {
            // Release the panel borrow before entering AppKit's nested menu loop.
            let Some(view) = PANEL.with_borrow(|p| p.as_ref()?.contentView()) else {
                return;
            };
            // The menu adapter converts the top-left point for the panel's NSView.
            let point = tauri::LogicalPosition::new(anchor[0], anchor[1]);
            // SAFETY: the NSView is retained for the entire synchronous popup on
            // the main thread, just like Tauri's popup_menu_at for a regular window.
            unsafe {
                menu.inner_context().show_context_menu_for_nsview(
                    Retained::as_ptr(&view).cast(),
                    Some(point.into()),
                );
            }
        })
        .map_err(|e| e.to_string())
}

pub(super) fn detach() {
    super::quick::remove();
    if let Some(panel) = PANEL.take() {
        panel.orderOut(None);
        panel.setContentView(None);
    }
}
