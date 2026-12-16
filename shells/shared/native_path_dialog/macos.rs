use super::PathOptions;
use block2::RcBlock;
use dispatch2::DispatchQueue;
use objc2::{class, msg_send, rc::Retained};
use objc2_app_kit::{NSModalResponseCancel, NSModalResponseOK, NSOpenPanel, NSSavePanel, NSWindow};
use objc2_foundation::{NSArray, NSString, NSURL};
use std::{panic::AssertUnwindSafe, path::PathBuf};

type Selection = Result<Option<Vec<PathBuf>>, String>;

enum Request {
    Open(PathOptions),
    Save(String),
}

fn configured_panel(options: &PathOptions) -> Result<Retained<NSOpenPanel>, String> {
    // The system panel service can be unavailable. Handle nil before using typed setters.
    let panel: Option<Retained<NSOpenPanel>> = unsafe { msg_send![class!(NSOpenPanel), openPanel] };
    let panel = panel.ok_or("native_open_panel_unavailable")?;
    panel.setTitle(Some(&NSString::from_str(&options.title)));
    if !options.select_label.is_empty() {
        panel.setPrompt(Some(&NSString::from_str(&options.select_label)));
    }
    panel.setCanChooseFiles(options.kind.as_deref() != Some("directory"));
    panel.setCanChooseDirectories(options.kind.as_deref() != Some("file"));
    panel.setAllowsMultipleSelection(options.multiple);
    panel.setCanCreateDirectories(false);
    if let Some(path) = &options.default_path {
        panel.setDirectoryURL(Some(&NSURL::fileURLWithPath(&NSString::from_str(path))));
    }
    if !options.filters.is_empty() {
        let extensions: Vec<_> = options
            .filters
            .iter()
            .flat_map(|filter| &filter.extensions)
            .map(|extension| NSString::from_str(extension))
            .collect();
        #[allow(deprecated)]
        panel.setAllowedFileTypes(Some(&NSArray::from_retained_slice(&extensions)));
    }
    Ok(panel)
}

fn panel_call<T>(f: impl FnOnce() -> Result<T, String>) -> Result<T, String> {
    objc2::exception::catch(AssertUnwindSafe(f))
        .map_err(|exception| format!("native_dialog_exception: {exception:?}"))?
}

fn selection(panel: &NSSavePanel, open: Option<&NSOpenPanel>, response: isize) -> Selection {
    if response == NSModalResponseCancel {
        return Ok(None);
    }
    if response != NSModalResponseOK {
        return Err(format!("native_dialog_unexpected_response:{response}"));
    }
    let path = |url: &NSURL| {
        url.path()
            .map(|path| PathBuf::from(path.to_string()))
            .ok_or_else(|| "native_dialog_selected_path_missing".to_string())
    };
    match open {
        Some(open) => open
            .URLs()
            .iter()
            .map(|url| path(&url))
            .collect::<Result<Vec<_>, _>>()
            .map(Some),
        None => {
            let url = panel.URL().ok_or("native_dialog_selected_path_missing")?;
            Ok(Some(vec![path(&url)?]))
        }
    }
}

async fn present(window: tauri::Window, request: Request) -> Selection {
    let (reply, mut result) = tokio::sync::mpsc::channel(1);
    // A sheet may synchronously paint its parent during setup. Start it after
    // returning to AppKit, outside the window dispatcher's event-loop lock.
    DispatchQueue::main().exec_async(move || {
        let started = panel_call(|| {
            let raw = window.ns_window().map_err(|error| error.to_string())?;
            // Tauri owns the window and returns an autoreleased reference on the main thread.
            let parent =
                unsafe { raw.cast::<NSWindow>().as_ref() }.ok_or("native_dialog_parent_missing")?;
            if parent.attachedSheet().is_some() {
                return Err("native_dialog_already_open".into());
            }
            let (panel, open) = match request {
                Request::Open(options) => {
                    let open = configured_panel(&options)?;
                    (open.clone().into_super(), Some(open))
                }
                Request::Save(filename) => {
                    let panel: Option<Retained<NSSavePanel>> =
                        unsafe { msg_send![class!(NSSavePanel), savePanel] };
                    let panel = panel.ok_or("native_save_panel_unavailable")?;
                    panel.setNameFieldStringValue(&NSString::from_str(&filename));
                    panel.setCanCreateDirectories(true);
                    (panel, None)
                }
            };
            #[cfg(feature = "debug-control")]
            let observation = open.as_ref().and_then(|open| {
                debug_panel::opened(open)
                    .map_err(|err| {
                        eprintln!("[debug] native dialog observation unavailable: {err}");
                    })
                    .ok()
            });
            #[cfg(feature = "debug-control")]
            let callback_id = observation.clone();
            let sender = reply.clone();
            let shown = panel.clone();
            let handler = RcBlock::new(move |response: isize| {
                let result = panel_call(|| selection(&shown, open.as_deref(), response));
                #[cfg(feature = "debug-control")]
                if let Some(id) = &callback_id {
                    debug_panel::completed(id.clone(), &result);
                }
                let _ = sender.try_send(result);
            });
            let start = panel_call(|| {
                panel.beginSheetModalForWindow_completionHandler(parent, &handler);
                Ok(())
            });
            #[cfg(feature = "debug-control")]
            if let (Some(id), Err(error)) = (observation, &start) {
                debug_panel::completed(id, &Err(error.clone()));
            }
            start
        });
        if let Err(error) = started {
            let _ = reply.try_send(Err(error));
        }
    });
    result.recv().await.ok_or("native_dialog_disconnected")?
}

pub(super) async fn pick(window: tauri::Window, options: PathOptions) -> Selection {
    present(window, Request::Open(options)).await
}

pub async fn save_path(window: tauri::Window, filename: String) -> Result<Option<PathBuf>, String> {
    Ok(present(window, Request::Save(filename))
        .await?
        .and_then(|mut paths| paths.pop()))
}

#[cfg(feature = "debug-control")]
#[path = "debug_macos.rs"]
mod debug_panel;
#[cfg(feature = "debug-control")]
pub use debug_panel::capture as debug_capture;
#[cfg(feature = "debug-control")]
pub use debug_panel::command as debug_command;

#[cfg(feature = "debug-control")]
pub use debug_panel::accessibility_command as debug_accessibility_command;
