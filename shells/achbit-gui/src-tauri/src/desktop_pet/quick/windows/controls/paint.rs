//! Keep real buttons, edit, focus and accessible names. Only paint their faces.
use super::*;
use windows_sys::Win32::UI::Controls::{DRAWITEMSTRUCT, ODS_DISABLED, ODS_SELECTED};

const fn rgb(hex: u32) -> u32 {
    hex.swap_bytes() >> 8
}
const INK: u32 = rgb(0x20252b);
const SECONDARY: u32 = rgb(0x676e77);
const BLUE: u32 = rgb(0x0878ea);
const WHITE: u32 = 0xffffff;
pub(super) const HINT: u32 = rgb(0x9199a2);

unsafe fn fill(dc: HDC, rect: RECT, color: u32, diameter: i32) {
    let brush = CreateSolidBrush(color);
    let old = SelectObject(dc, brush);
    let pen = SelectObject(dc, GetStockObject(NULL_PEN));
    RoundRect(
        dc,
        rect.left,
        rect.top,
        rect.right + 1,
        rect.bottom + 1,
        diameter,
        diameter,
    );
    SelectObject(dc, pen);
    SelectObject(dc, old);
    DeleteObject(brush);
}

unsafe fn label(
    dc: HDC,
    mut rect: RECT,
    value: &str,
    height: i32,
    weight: i32,
    color: u32,
    centered: bool,
) {
    let face = if centered && !value.is_ascii() {
        w!("Segoe MDL2 Assets")
    } else if value.chars().any(|c| c > '\u{2e80}') {
        w!("Microsoft YaHei UI")
    } else {
        w!("Segoe UI")
    };
    let font = CreateFontW(
        -height,
        0,
        0,
        0,
        weight,
        0,
        0,
        0,
        DEFAULT_CHARSET as u32,
        0,
        0,
        ANTIALIASED_QUALITY as u32,
        0,
        face,
    );
    let old = SelectObject(dc, font);
    SetTextColor(dc, color);
    let text = value.encode_utf16().collect::<Vec<_>>();
    DrawTextW(
        dc,
        text.as_ptr(),
        text.len() as i32,
        &mut rect,
        DT_VCENTER
            | DT_SINGLELINE
            | DT_NOPREFIX
            | DT_END_ELLIPSIS
            | if centered { DT_CENTER } else { DT_LEFT },
    );
    SelectObject(dc, old);
    DeleteObject(font);
}

impl Controls {
    pub(in crate::desktop_pet::quick::windows) unsafe fn control_color(
        &self,
        dc: HDC,
        control: HWND,
    ) -> isize {
        SetTextColor(
            dc,
            if control == self.notice {
                SECONDARY
            } else {
                INK
            },
        );
        SetBkColor(dc, WHITE);
        GetStockObject(WHITE_BRUSH) as isize
    }

    pub(in crate::desktop_pet::quick::windows) unsafe fn draw_button(
        &self,
        item: &DRAWITEMSTRUCT,
        accepted: bool,
    ) {
        let dc = item.hDC;
        let rect = item.rcItem;
        // Keep text at its native resolution. Sample the smaller glyphs and
        // circular buttons at 4x to avoid stair steps at fractional DPI.
        let dpi = self.dpi.get().max(96) as i32;
        if item.hwndItem == self.card {
            self.paint(dc, rect, dpi, item, accepted);
            return;
        }
        let buffer = CreateCompatibleDC(dc);
        let large = RECT {
            right: rect.right * 4,
            bottom: rect.bottom * 4,
            ..Default::default()
        };
        let bitmap = CreateCompatibleBitmap(dc, large.right, large.bottom);
        if !bitmap.is_null() && !buffer.is_null() {
            let old = SelectObject(buffer, bitmap);
            self.paint(buffer, large, dpi * 4, item, accepted);
            let saved = SaveDC(dc);
            SetStretchBltMode(dc, HALFTONE);
            SetBrushOrgEx(dc, 0, 0, null_mut());
            StretchBlt(
                dc,
                0,
                0,
                rect.right,
                rect.bottom,
                buffer,
                0,
                0,
                large.right,
                large.bottom,
                SRCCOPY,
            );
            RestoreDC(dc, saved);
            SelectObject(buffer, old);
        } else {
            self.paint(dc, rect, dpi, item, accepted);
        }
        if !bitmap.is_null() {
            DeleteObject(bitmap);
        }
        if !buffer.is_null() {
            DeleteDC(buffer);
        }
    }

    unsafe fn paint(&self, dc: HDC, rect: RECT, dpi: i32, item: &DRAWITEMSTRUCT, accepted: bool) {
        let control = item.hwndItem;
        let px = |v: i32| (v * dpi + 48) / 96;
        let disabled = item.itemState & ODS_DISABLED != 0;
        let pressed = item.itemState & ODS_SELECTED != 0;
        let tint = if disabled {
            HINT
        } else if pressed {
            BLUE
        } else {
            INK
        };
        let save = SaveDC(dc);
        FillRect(dc, &rect, GetStockObject(WHITE_BRUSH));
        SetBkMode(dc, TRANSPARENT as i32);
        let mid_x = rect.right / 2;
        let mid_y = rect.bottom / 2;
        let activity = surface::activity();
        if control == self.card && activity.expanded {
            let line = |y| RECT {
                left: px(17),
                right: rect.right - px(17),
                top: y,
                bottom: y + px(18),
            };
            label(
                dc,
                line(mid_y - px(18)),
                &activity.title,
                px(14),
                650,
                tint,
                false,
            );
            label(
                dc,
                line(mid_y),
                &activity.status,
                px(13),
                400,
                SECONDARY,
                false,
            );
        } else if control == self.send || control == self.close {
            let send = control == self.send;
            let background = match (send, disabled, pressed) {
                (true, true, _) => rgb(0x9bc4f5),
                (true, _, true) => rgb(0x005dc3),
                (true, _, _) => BLUE,
                (false, _, true) => rgb(0xe0e4e9),
                _ => rgb(0xf1f3f5),
            };
            let r = px(12);
            fill(
                dc,
                RECT {
                    left: mid_x - r,
                    top: mid_y - r,
                    right: mid_x + r,
                    bottom: mid_y + r,
                },
                background,
                2 * r,
            );
            label(
                dc,
                rect,
                if send { "\u{e74a}" } else { "\u{e711}" },
                px(if send { 12 } else { 10 }),
                700,
                if send { WHITE } else { SECONDARY },
                true,
            );
        } else if control == self.trigger {
            let action = if accepted { "\u{e8a7}" } else { "\u{e70f}" };
            label(dc, rect, action, px(15), 700, tint, true);
        } else if control == self.list {
            for x in [0, rect.right - px(1)] {
                fill(
                    dc,
                    RECT {
                        left: x,
                        right: x + px(1),
                        top: px(10),
                        bottom: rect.bottom - px(10),
                    },
                    rgb(0xe6e8eb),
                    0,
                );
            }
            for (x, h) in [(-6, 2), (-3, 6), (0, 3), (3, 4), (6, 2)] {
                let left = mid_x + px(x) - (px(3) / 4);
                fill(
                    dc,
                    RECT {
                        left,
                        right: left + px(3) / 2,
                        top: mid_y - px(h),
                        bottom: mid_y + px(h),
                    },
                    tint,
                    px(2),
                );
            }
        } else if control == self.bell {
            if activity.expanded {
                label(dc, rect, "\u{e70d}", px(12), 700, tint, true);
            } else {
                label(dc, rect, "\u{ea8f}", px(15), 700, tint, true);
                if !activity.badge.is_empty() {
                    let right = rect.right - px(4);
                    let width = px(8 + activity.badge.len() as i32 * 5);
                    let mut dot = RECT {
                        left: right - width,
                        top: px(5),
                        right,
                        bottom: px(18),
                    };
                    let mut rim = dot;
                    InflateRect(&mut rim, px(1), px(1));
                    fill(dc, rim, WHITE, px(15));
                    fill(dc, dot, BLUE, px(13));
                    dot.bottom -= 1;
                    label(dc, dot, &activity.badge, px(9), 650, WHITE, true);
                }
            }
        }
        RestoreDC(dc, save);
    }
}
