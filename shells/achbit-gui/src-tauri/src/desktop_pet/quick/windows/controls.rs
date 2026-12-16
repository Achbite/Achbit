//! Native child controls and physical-pixel placement for the quick composer.
use super::{Phase, Submission};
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
    pub editor: HWND,
    pub close: HWND,
    pub send: HWND,
    notice: HWND,
    font: Cell<HFONT>,
    dpi: Cell<u32>,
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

fn localized(zh: bool, chinese: &str, english: &str) -> Vec<u16> {
    (if zh { chinese } else { english })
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
        let button = || child(w!("BUTTON"), BS_FLAT as u32);
        let trigger = button();
        let editor = child(
            w!("EDIT"),
            (ES_MULTILINE | ES_AUTOVSCROLL | ES_WANTRETURN) as u32,
        );
        let close = button();
        let send = button();
        let notice = child(w!("STATIC"), SS_LEFT);
        if [trigger, editor, close, send, notice]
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
            editor,
            close,
            send,
            notice,
            font: Cell::default(),
            dpi: Cell::default(),
        })
    }

    pub unsafe fn text(&self) -> String {
        let mut text = vec![0; GetWindowTextLengthW(self.editor) as usize + 1];
        let len = GetWindowTextW(self.editor, text.as_mut_ptr(), text.len() as i32);
        String::from_utf16_lossy(&text[..len as usize]).replace("\r\n", "\n")
    }

    pub unsafe fn enable_send(&self, editable: bool) {
        EnableWindow(
            self.send,
            (editable && !self.text().trim().is_empty()).into(),
        );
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
        rect.left += 3;
        let mut hint = localized(zh, "开始新聊天", "Start a new chat");
        SetTextColor(dc, GetSysColor(COLOR_GRAYTEXT));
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
        submission: Submission,
        zh: bool,
        preparing: bool,
        composing: bool,
    ) {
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
                0,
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
                localized(zh, "查看对话", "View chat")
            } else if !self.text().trim().is_empty() {
                localized(zh, "继续写", "Resume")
            } else {
                localized(zh, "发消息", "Message")
            };
            SetWindowTextW(self.trigger, label.as_ptr());
        }
        SetWindowTextW(self.close, localized(zh, "收起", "Close").as_ptr());
        SetWindowTextW(self.send, localized(zh, "发送", "Send").as_ptr());
        let editable = !preparing && !submission.pending();
        EnableWindow(self.trigger, (!preparing).into());
        if (GetWindowLongW(self.editor, GWL_STYLE) & ES_READONLY != 0) == editable {
            SendMessageW(self.editor, EM_SETREADONLY, (!editable) as usize, 0);
        }
        self.enable_send(open && editable && !composing);
        let notice = match submission.phase {
            Phase::Unconfirmed => Some(localized(
                zh,
                "正在等待发送确认，可先收起。",
                "Waiting for confirmation. You can close this.",
            )),
            Phase::Rejected => Some(localized(
                zh,
                "未能发送，草稿已保留。",
                "Could not send. Your draft is here.",
            )),
            _ => None,
        };
        let width = px(if open { 352 } else { 106 }).min(area.right - area.left - px(14));
        let extra = if notice.is_some() { px(22) } else { 0 };
        let show = |h, yes| {
            ShowWindow(h, if yes { SW_SHOWNA } else { SW_HIDE });
        };
        show(self.trigger, !open);
        for child in [self.editor, self.close, self.send] {
            show(child, open);
        }
        show(self.notice, open && notice.is_some());
        let height = if open {
            let mut rect = RECT::default();
            GetClientRect(self.editor, &mut rect);
            let inner = (width - px(126)).max(1);
            if rect.right != inner {
                MoveWindow(self.editor, px(63), px(12), inner, px(24), 1);
            }
            let lines = SendMessageW(self.editor, EM_GETLINECOUNT, 0, 0).clamp(1, 5) as i32;
            let text = px(20 * lines + 4);
            MoveWindow(self.editor, px(63), px(12), inner, text, 1);
            MoveWindow(self.close, px(6), text - px(16), px(52), px(32), 1);
            MoveWindow(self.send, width - px(58), text - px(16), px(52), px(32), 1);
            if let Some(label) = notice {
                SetWindowTextW(self.notice, label.as_ptr());
                MoveWindow(self.notice, px(12), text + px(20), width - px(24), extra, 1);
            }
            SendMessageW(self.editor, EM_SCROLLCARET, 0, 0);
            text + px(24) + extra
        } else {
            MoveWindow(self.trigger, 0, 0, width, px(38), 1);
            px(38)
        };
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
            let shape = CreateRoundRectRgn(0, 0, width + 1, height + 1, px(24), px(24));
            if !shape.is_null() && SetWindowRgn(self.popup, shape, 1) == 0 {
                DeleteObject(shape);
            }
        }
        InvalidateRect(self.editor, null_mut(), 1);
    }
}
