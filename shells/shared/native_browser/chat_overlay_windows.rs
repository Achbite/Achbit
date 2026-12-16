//! Wry gives each child WebView2 its own borderless container. Subtract the
//! floating chat from that HWND, not the browser document or the main window.
use tauri::Manager;
use windows::Win32::Foundation::HWND as ControllerWindow;
use windows_sys::Win32::{
    Foundation::{HWND, POINT, RECT},
    Graphics::Gdi::{
        ClientToScreen, CombineRgn, CreateRectRgn, CreateRoundRectRgn, DeleteObject,
        ScreenToClient, SetWindowRgn, HRGN, RGN_DIFF,
    },
    UI::{
        HiDpi::GetDpiForWindow,
        WindowsAndMessaging::{GetClientRect, GetParent},
    },
};

pub(super) fn apply(view: &tauri::Webview, chat: Option<[f64; 5]>) -> Result<(), String> {
    // Like set_bounds, this is queued on the UI thread. Read the actual origin
    // there: a fixed viewport can have gutters and fractional DPI rounding.
    let page = view.clone();
    view.with_webview(move |platform| {
        let mut container = ControllerWindow::default();
        let result = unsafe {
            platform
                .controller()
                .ParentWindow(&mut container)
                .map_err(std::io::Error::other)
                .and_then(|()| set_mask(container.0, chat))
        };
        if let Err(error) = result {
            // Do not wait for the page lock on the UI thread during layout.
            tauri::async_runtime::spawn_blocking(move || {
                let _ = page.hide();
                super::navigation::failed(
                    page.app_handle(),
                    page.label(),
                    format!("Browser chat overlay: {error}"),
                );
            });
        }
    })
    .map_err(|error| error.to_string())
}

struct Region(HRGN);
impl Drop for Region {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                DeleteObject(self.0);
            }
        }
    }
}

unsafe fn set_mask(container: HWND, chat: Option<[f64; 5]>) -> std::io::Result<()> {
    let parent = GetParent(container);
    if parent.is_null() {
        return Err(std::io::Error::last_os_error());
    }
    let mut visible = Region(std::ptr::null_mut());
    if let Some(frame) = chat {
        let mut origin = POINT::default();
        let mut size = RECT::default();
        let dpi = GetDpiForWindow(container);
        if dpi == 0
            || GetClientRect(container, &mut size) == 0
            || ClientToScreen(container, &mut origin) == 0
            || ScreenToClient(parent, &mut origin) == 0
        {
            return Err(std::io::Error::last_os_error());
        }
        visible = difference(size, origin, dpi, frame)?;
    }
    if SetWindowRgn(container, visible.0, 1) == 0 {
        return Err(std::io::Error::last_os_error());
    }
    // Only a successful SetWindowRgn transfers ownership to the window.
    std::mem::forget(visible);
    Ok(())
}

unsafe fn difference(
    size: RECT,
    origin: POINT,
    dpi: u32,
    [x, y, w, h, r]: [f64; 5],
) -> std::io::Result<Region> {
    let px = |v: f64| (v * f64::from(dpi) / 96.).round() as i32;
    let left = px(x).saturating_sub(origin.x);
    let top = px(y).saturating_sub(origin.y);
    let right = px(x + w).saturating_sub(origin.x);
    let bottom = px(y + h).saturating_sub(origin.y);
    let diameter = px(2. * r);
    let page = Region(CreateRectRgn(0, 0, size.right, size.bottom));
    let cut = Region(if diameter < 2 {
        CreateRectRgn(left, top, right, bottom)
    } else {
        CreateRoundRectRgn(left, top, right, bottom, diameter, diameter)
    });
    if page.0.is_null() || cut.0.is_null() || CombineRgn(page.0, page.0, cut.0, RGN_DIFF) == 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(page)
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows_sys::Win32::Graphics::Gdi::PtInRegion;

    #[test]
    fn rounded_hit_test_uses_window_dpi_and_letterboxed_origin() {
        unsafe {
            let size = RECT {
                right: 600,
                bottom: 400,
                ..Default::default()
            };
            let origin = POINT { x: 150, y: 120 };
            let region = difference(size, origin, 144, [180., 100., 80., 40., 20.]).unwrap();
            assert_eq!(PtInRegion(region.0, 180, 60), 0);
            assert_ne!(PtInRegion(region.0, 120, 30), 0);
            assert_ne!(PtInRegion(region.0, 599, 399), 0);
            assert_eq!(PtInRegion(region.0, 600, 400), 0);
            let clipped = difference(size, origin, 144, [90., 70., 40., 40., 0.]).unwrap();
            assert_eq!(PtInRegion(clipped.0, 0, 0), 0);
            assert_ne!(PtInRegion(clipped.0, 45, 45), 0);
        }
    }
}
