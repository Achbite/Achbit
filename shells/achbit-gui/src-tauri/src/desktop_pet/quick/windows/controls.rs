//! Native child controls and physical-pixel placement for the quick composer.
use super::{surface, Phase, Submission};
mod paint;
mod shadow;
use shadow::Shadow;
use std::{cell::Cell, ptr::null_mut};
use windows_sys::{
    w,
    Win32::{
        Foundation::{HWND, RECT},
        Graphics::Gdi::*,
        System::SystemServices::{SS_LEFT, SS_WHITERECT},
        UI::{
            Controls::{EM_GETLINECOUNT, EM_SCROLLCARET, EM_SETREADONLY},
            HiDpi::GetDpiForWindow,
            Input::KeyboardAndMouse::EnableWindow,
            WindowsAndMessaging::*,
        },
    },
};

pub(super) struct Controls {
    pub owner: HWND,
    pub popup: HWND,
    pub trigger: HWND,
    pub list: HWND,
    pub bell: HWND,
    pub card: HWND,
    pub editor: HWND,
    pub close: HWND,
    pub send: HWND,
    notice: HWND,
    font: Cell<HFONT>,
    dpi: Cell<u32>,
    shadow: Shadow,
}

impl Drop for Controls {
    fn drop(&mut self) {
        if !self.font.get().is_null() {
            unsafe {
                DeleteObject(self.font.get());
            }
        }
    }
}

fn localized(zh: bool, key: &str) -> Vec<u16> {
    let pack = crate::native_ui::language_pack(if zh { "zh-CN" } else { "en-US" });
    pack["messages"][key]
        .as_str()
        .expect("quick composer label")
        .encode_utf16()
        .chain([0])
        .collect()
}

impl Controls {
    pub unsafe fn create(owner: HWND) -> Result<Self, String> {
        let popup = CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
            w!("STATIC"),
            w!("Achbit Pet Quick Chat"),
            WS_POPUP | WS_CLIPCHILDREN | SS_WHITERECT,
            0,
            0,
            100,
            38,
            owner,
            null_mut(),
            null_mut(),
            null_mut(),
        );
        if popup.is_null() {
            return Err(std::io::Error::last_os_error().to_string());
        }
        let child = |class, style| {
            CreateWindowExW(
                0,
                class,
                w!(""),
                WS_CHILD | style,
                0,
                0,
                1,
                1,
                popup,
                null_mut(),
                null_mut(),
                null_mut(),
            )
        };
        let button = || child(w!("BUTTON"), BS_OWNERDRAW as u32);
        let trigger = button();
        let list = button();
        let bell = button();
        let card = button();
        let editor = child(
            w!("EDIT"),
            (ES_MULTILINE | ES_AUTOVSCROLL | ES_WANTRETURN) as u32,
        );
        let close = button();
        let send = button();
        let notice = child(w!("STATIC"), SS_LEFT);
        if [trigger, list, bell, card, editor, close, send, notice]
            .iter()
            .any(|h| h.is_null())
        {
            let error = std::io::Error::last_os_error();
            DestroyWindow(popup);
            return Err(format!("pet_quick_controls: {error}"));
        }
        Ok(Self {
            owner,
            popup,
            trigger,
            list,
            bell,
            card,
            editor,
            close,
            send,
            notice,
            font: Cell::default(),
            dpi: Cell::default(),
            shadow: Shadow::new(owner),
        })
    }

    pub unsafe fn text(&self) -> String {
        let mut text = vec![0; GetWindowTextLengthW(self.editor) as usize + 1];
        let len = GetWindowTextW(self.editor, text.as_mut_ptr(), text.len() as i32);
        String::from_utf16_lossy(&text[..len as usize]).replace("\r\n", "\n")
    }

    pub unsafe fn placeholder(&self, zh: bool) {
        if GetWindowTextLengthW(self.editor) != 0 {
            return;
        }
        // Multiline EDIT does not implement EM_SETCUEBANNER. Never put a hint
        // into the buffer (even during the first IME composition).
        let dc = GetDC(self.editor);
        if dc.is_null() {
            return;
        }
        let old = SelectObject(dc, self.font.get());
        let mut rect = RECT::default();
        GetClientRect(self.editor, &mut rect);
        rect.left += 2;
        let mut hint = localized(zh, "native.pet.quick.newChat");
        SetTextColor(dc, paint::HINT);
        SetBkMode(dc, TRANSPARENT as i32);
        DrawTextW(
            dc,
            hint.as_mut_ptr(),
            -1,
            &mut rect,
            DT_LEFT | DT_SINGLELINE | DT_NOPREFIX,
        );
        SelectObject(dc, old);
        ReleaseDC(self.editor, dc);
    }

    pub unsafe fn layout(
        &self,
        open: bool,
        toolbar: bool,
        submission: Submission,
        zh: bool,
        preparing: bool,
    ) {
        let activity = surface::activity();
        let mut pet = RECT::default();
        let mut monitor = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if GetWindowRect(self.owner, &mut pet) == 0
            || GetMonitorInfoW(
                MonitorFromWindow(self.owner, MONITOR_DEFAULTTONEAREST),
                &mut monitor,
            ) == 0
        {
            return;
        }
        let area = monitor.rcWork;
        let dpi = GetDpiForWindow(self.owner).max(96);
        let px = |v: i32| (v * dpi as i32 + 48) / 96;
        if self.dpi.get() != dpi {
            let font = CreateFontW(
                -px(14),
                0,
                0,
                0,
                400,
                0,
                0,
                0,
                DEFAULT_CHARSET as u32,
                0,
                0,
                ANTIALIASED_QUALITY as u32,
                0,
                w!("Segoe UI"),
            );
            if !font.is_null() {
                for child in [
                    self.trigger,
                    self.editor,
                    self.send,
                    self.close,
                    self.notice,
                ] {
                    SendMessageW(child, WM_SETFONT, font as usize, 1);
                }
                let old = self.font.replace(font);
                if !old.is_null() {
                    DeleteObject(old);
                }
                self.dpi.set(dpi);
            }
        }
        if !open {
            let label = if submission.phase == Phase::Accepted {
                localized(zh, "native.pet.quick.view")
            } else if !self.text().trim().is_empty() {
                localized(zh, "native.pet.quick.resume")
            } else {
                localized(zh, "native.pet.quick.message")
            };
            SetWindowTextW(self.trigger, label.as_ptr());
            SetWindowTextW(
                self.list,
                localized(zh, "native.pet.quick.activities").as_ptr(),
            );
            let bell = if activity.expanded {
                "native.pet.quick.collapseActivity"
            } else {
                "native.pet.quick.showActivity"
            };
            SetWindowTextW(self.bell, localized(zh, bell).as_ptr());
        }
        let caption = if activity.expanded {
            format!("{} · {}", activity.title, activity.status)
        } else {
            String::new()
        };
        SetWindowTextW(
            self.card,
            caption
                .encode_utf16()
                .chain([0])
                .collect::<Vec<_>>()
                .as_ptr(),
        );
        SetWindowTextW(self.close, localized(zh, "native.pet.quick.close").as_ptr());
        SetWindowTextW(self.send, localized(zh, "native.pet.quick.send").as_ptr());
        let editable = !preparing && !submission.pending();
        EnableWindow(self.trigger, (!preparing).into());
        for button in [self.list, self.bell, self.card] {
            EnableWindow(button, (!preparing && !activity.badge.is_empty()).into());
        }
        if (GetWindowLongW(self.editor, GWL_STYLE) & ES_READONLY != 0) == editable {
            SendMessageW(self.editor, EM_SETREADONLY, (!editable) as usize, 0);
        }
        let notice = match submission.phase {
            Phase::Unconfirmed => Some(localized(zh, "native.pet.quick.pending")),
            Phase::Rejected => Some(localized(zh, "native.pet.quick.rejected")),
            _ => None,
        };
        let available = f64::from(area.right - area.left - px(14)) * 96. / f64::from(dpi);
        let layout = |text| {
            surface::ac_quick_layout(
                available,
                open,
                text,
                notice.is_some(),
                activity.expanded,
                toolbar,
            )
        };
        let initial = layout(24.);
        if initial.height == 0. {
            ShowWindow(self.popup, SW_HIDE);
            return;
        }
        let show = |h, yes| {
            ShowWindow(h, if yes { SW_SHOWNA } else { SW_HIDE });
        };
        for child in [self.trigger, self.list, self.bell] {
            show(child, !open && toolbar);
        }
        show(self.card, activity.expanded);
        for child in [self.editor, self.close, self.send] {
            show(child, open);
        }
        show(self.notice, open && notice.is_some());
        let text_height = if open {
            let mut rect = RECT::default();
            GetClientRect(self.editor, &mut rect);
            let inner = (px(initial.width as i32) - px(78)).max(1);
            if rect.right != inner {
                MoveWindow(self.editor, px(39), px(10), inner, px(24), 1);
            }
            let lines = SendMessageW(self.editor, EM_GETLINECOUNT, 0, 0).clamp(1, 5) as i32;
            20 * lines + 4
        } else {
            0
        };
        let metrics = if open {
            layout(f64::from(text_height))
        } else {
            initial
        };
        let width = px(metrics.width as i32);
        let height = px(metrics.height as i32);
        let bar_width = px(metrics.bar_width as i32);
        let bar_height = px(metrics.bar_height as i32);
        let bar_left = (width - bar_width) / 2;
        let card_top = px(metrics.card_top as i32);
        if open {
            let text = px(text_height);
            MoveWindow(
                self.editor,
                px(39),
                px(11),
                (width - px(78)).max(1),
                text,
                1,
            );
            MoveWindow(self.close, px(6), text - px(18), px(32), px(32), 1);
            MoveWindow(self.send, width - px(38), text - px(18), px(32), px(32), 1);
            if let Some(label) = notice {
                SetWindowTextW(self.notice, label.as_ptr());
                MoveWindow(
                    self.notice,
                    px(20),
                    text + px(18),
                    width - px(40),
                    px(20),
                    1,
                );
            }
            SendMessageW(self.editor, EM_SCROLLCARET, 0, 0);
        } else if toolbar {
            let cell = bar_width / 3;
            MoveWindow(self.trigger, bar_left, 0, cell, bar_height, 1);
            MoveWindow(self.list, bar_left + cell, 0, cell, bar_height, 1);
            MoveWindow(
                self.bell,
                bar_left + 2 * cell,
                0,
                bar_width - 2 * cell,
                bar_height,
                1,
            );
        }
        if activity.expanded {
            MoveWindow(self.card, 0, card_top, width, height - card_top, 1);
        }
        let x = ((pet.left + pet.right - width) / 2)
            .min(area.right - width - px(7))
            .max(area.left + px(7));
        let mut y = pet.bottom + px(7);
        if y + height > area.bottom - px(5) {
            y = pet.top - height - px(5);
        }
        y = y.min(area.bottom - height - px(4)).max(area.top + px(4));
        let mut rect = RECT::default();
        GetWindowRect(self.popup, &mut rect);
        if rect.left != x || rect.top != y || rect.right != x + width || rect.bottom != y + height {
            SetWindowPos(
                self.popup,
                HWND_TOPMOST,
                x,
                y,
                width,
                height,
                SWP_NOACTIVATE | SWP_NOOWNERZORDER,
            );
        }
        let shape_key = shadow::Shape {
            width,
            height,
            bar_width,
            bar_height,
            dpi,
            card_top,
            stacked: activity.expanded && activity.badge != "1",
        };
        if self.shadow.layout(self.popup, x, y, shape_key) {
            let corner = bar_height.min(px(44));
            let shape = if bar_height == 0 {
                CreateRectRgn(0, 0, 0, 0)
            } else {
                CreateRoundRectRgn(
                    bar_left,
                    0,
                    bar_left + bar_width + 1,
                    bar_height + 1,
                    corner,
                    corner,
                )
            };
            if !shape.is_null() && activity.expanded {
                let card = CreateRoundRectRgn(
                    0,
                    card_top,
                    width + 1,
                    height + 1,
                    height - card_top,
                    height - card_top,
                );
                if !card.is_null() {
                    CombineRgn(shape, shape, card, RGN_OR);
                    DeleteObject(card);
                }
            }
            if !shape.is_null() && SetWindowRgn(self.popup, shape, 1) == 0 {
                DeleteObject(shape);
            }
        }
        for h in [
            self.editor,
            self.trigger,
            self.bell,
            self.card,
            self.send,
            self.close,
            self.list,
        ] {
            if IsWindowVisible(h) != 0 {
                InvalidateRect(h, null_mut(), 0);
            }
        }
    }

    pub(in crate::desktop_pet::quick::windows) unsafe fn show_shadow(&self, shown: bool) {
        self.shadow.show(self.popup, shown);
    }
}
