//! The editable popup needs ordinary child windows. A non-activating,
//! click-through bitmap behind it supplies the same soft edge as NSPanel.
use super::*;
use windows_sys::Win32::Foundation::{POINT, SIZE};

#[derive(Clone, Copy, PartialEq)]
pub(super) struct Shape {
    pub width: i32,
    pub height: i32,
    pub bar_width: i32,
    pub bar_height: i32,
    pub card_top: i32,
    pub stacked: bool,
    pub dpi: u32,
}

pub(super) struct Shadow {
    hwnd: HWND,
    last: Cell<Option<Shape>>,
}

impl Drop for Shadow {
    fn drop(&mut self) {
        if !self.hwnd.is_null() {
            unsafe {
                DestroyWindow(self.hwnd);
            }
        }
    }
}

impl Shadow {
    pub(super) unsafe fn new(owner: HWND) -> Self {
        let hwnd = CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TRANSPARENT | WS_EX_LAYERED | WS_EX_TOPMOST,
            w!("STATIC"),
            w!(""),
            WS_POPUP,
            0,
            0,
            0,
            0,
            owner,
            null_mut(),
            null_mut(),
            null_mut(),
        );
        Self {
            hwnd,
            last: Cell::default(),
        }
    }

    pub(super) unsafe fn show(&self, popup: HWND, shown: bool) {
        if self.hwnd.is_null() {
            return;
        }
        SetWindowPos(
            self.hwnd,
            popup,
            0,
            0,
            0,
            0,
            SWP_NOACTIVATE
                | SWP_NOMOVE
                | SWP_NOSIZE
                | SWP_NOOWNERZORDER
                | if shown {
                    SWP_SHOWWINDOW
                } else {
                    SWP_HIDEWINDOW
                },
        );
    }

    pub(super) unsafe fn layout(&self, popup: HWND, x: i32, y: i32, shape: Shape) -> bool {
        let changed = self.last.replace(Some(shape)) != Some(shape);
        if !self.hwnd.is_null() {
            let pad = (shape.dpi / 4) as i32;
            if changed {
                self.render(shape, pad);
            }
            SetWindowPos(
                self.hwnd,
                popup,
                x - pad,
                y - pad,
                0,
                0,
                SWP_NOACTIVATE | SWP_NOSIZE | SWP_NOOWNERZORDER,
            );
        }
        changed
    }

    unsafe fn render(&self, shape: Shape, pad: i32) {
        let width = shape.width + 2 * pad;
        let height = shape.height + 2 * pad;
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as _,
                biWidth: width,
                biHeight: -height,
                biPlanes: 1,
                biBitCount: 32,
                ..Default::default()
            },
            ..Default::default()
        };
        let dc = CreateCompatibleDC(null_mut());
        if dc.is_null() {
            return;
        }
        let mut bytes = null_mut();
        let bitmap = CreateDIBSection(dc, &info, DIB_RGB_COLORS, &mut bytes, null_mut(), 0);
        if !bitmap.is_null() {
            let pixels =
                std::slice::from_raw_parts_mut(bytes.cast::<u32>(), (width * height) as usize);
            shape.paint(pixels, width, pad);
            let previous = SelectObject(dc, bitmap);
            let blend = BLENDFUNCTION {
                BlendOp: AC_SRC_OVER as u8,
                BlendFlags: 0,
                SourceConstantAlpha: 255,
                AlphaFormat: AC_SRC_ALPHA as u8,
            };
            UpdateLayeredWindow(
                self.hwnd,
                null_mut(),
                null_mut(),
                &SIZE {
                    cx: width,
                    cy: height,
                },
                dc,
                &POINT::default(),
                0,
                &blend,
                ULW_ALPHA,
            );
            SelectObject(dc, previous);
            DeleteObject(bitmap);
        }
        DeleteDC(dc);
    }
}

impl Shape {
    fn paint(self, pixels: &mut [u32], stride: i32, pad: i32) {
        let scale = self.dpi as f32 / 96.;
        let bar = self.bar_height as f32 / scale;
        let card = (self.height - self.card_top) as f32 / scale;
        let card_y = self.card_top as f32 / scale + card / 2.;
        let width = self.width as f32 / scale;
        for (i, pixel) in pixels.iter_mut().enumerate() {
            let x = ((i as i32 % stride - pad) as f32 + 0.5) / scale - width / 2.;
            let y = ((i as i32 / stride - pad) as f32 + 0.5) / scale;
            // Signed distance to the nearest rounded edge in logical points.
            let distance = |w: f32, h: f32, dy: f32, radius: f32| {
                let dx = x.abs() - w / 2. + radius;
                let dy = dy.abs() - h / 2. + radius;
                (dx.max(0.).powi(2) + dy.max(0.).powi(2)).sqrt() + dx.max(dy).min(0.) - radius
            };
            let mut d = f32::INFINITY;
            if bar > 0. {
                d = distance(
                    self.bar_width as f32 / scale,
                    bar,
                    y - bar / 2.,
                    (bar / 2.).min(22.),
                );
            }
            if card > 0. {
                d = d.min(distance(width, card, y - card_y, card / 2.));
            }
            let shadow = |edge: f32| 48. * (1. - edge.max(0.) / 16.).clamp(0., 1.).powi(3);
            let mut alpha = shadow(d);
            let mut color = 0.;
            if self.stacked && y > card_y {
                let behind = distance(width - 22., card, y - card_y - 8., card / 2.);
                let opacity = (0.5 - behind * scale).clamp(0., 1.);
                alpha += shadow(behind) + opacity * (255. - alpha);
                color = opacity * (255. - shadow(d));
            }
            let face = (0.5 - d * scale).clamp(0., 1.);
            let a = (alpha + face * (255. - alpha)) as u32;
            let rgb = (color + face * (255. - color)) as u32;
            *pixel = a.min(255) << 24 | rgb * 0x010101;
        }
    }
}
