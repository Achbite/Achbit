//! Owned Win32 accessory. Hover never activates the workbench. Only the edit
//! control owns the draft; no extra webview or desktop-wide input monitor.
use super::submission::{Phase, Submission, WAIT};
use super::surface;
use controls::Controls;
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    time::Instant,
};
use windows_sys::Win32::{
    Foundation::{HWND, LPARAM, LRESULT, WPARAM},
    UI::{
        Controls::{EM_EMPTYUNDOBUFFER, EM_REPLACESEL, WM_MOUSELEAVE},
        Input::KeyboardAndMouse::*,
        Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass},
        WindowsAndMessaging::*,
    },
};

mod controls;

const LEAVE: usize = 1;
const RECEIPT_MS: u32 = 3200;

struct Panel {
    ui: Controls,
    submission: Cell<Submission>,
    submission_timer: Cell<usize>,
    writing: Cell<bool>,
    composing: Cell<bool>,
    inside_pet: Cell<bool>,
    inside_button: Cell<bool>,
    card_only: Cell<bool>,
}

thread_local! {
    static PANEL: RefCell<Option<Rc<Panel>>> = const { RefCell::new(None) };
    static CHINESE: Cell<bool> = const { Cell::new(true) };
    static PREPARING: Cell<bool> = const { Cell::new(false) };
    // Never reset this counter when a pet is replaced. Old replies may arrive later.
    static NEXT_REQUEST: Cell<u32> = const { Cell::new(0) };
}

// Win32 messages can reenter synchronously, including while resizing or
// switching focus. Never hold a borrow of the slot across a window operation.
fn panel() -> Option<Rc<Panel>> {
    // Destroying an owned window can reenter the subclass during thread exit.
    PANEL.try_with(|slot| slot.borrow().clone()).ok().flatten()
}

pub(in crate::desktop_pet) fn install(window: &tauri::WebviewWindow) -> Result<(), String> {
    use tauri::Manager;
    let owner = window.hwnd().map_err(|e| e.to_string())?.0;
    let _ = super::APP.set(window.app_handle().clone());
    attach(owner)
}

fn attach(owner: HWND) -> Result<(), String> {
    remove();
    unsafe {
        let ui = Controls::create(owner)?;
        for handle in [
            ui.popup, ui.editor, ui.trigger, ui.list, ui.bell, ui.card, ui.owner,
        ] {
            if SetWindowSubclass(handle, Some(event), 1, 0) == 0 {
                DestroyWindow(ui.popup);
                return Err("pet_quick_subclass_failed".into());
            }
        }
        PANEL.replace(Some(Rc::new(Panel {
            ui,
            submission: Cell::default(),
            submission_timer: Cell::default(),
            writing: Cell::default(),
            composing: Cell::default(),
            inside_pet: Cell::default(),
            inside_button: Cell::default(),
            card_only: Cell::default(),
        })));
    }
    Ok(())
}

pub(in crate::desktop_pet) fn remove() {
    surface::ac_quick_hide_card();
    super::ACCEPTED.take();
    if let Some(p) = PANEL.take() {
        unsafe {
            RemoveWindowSubclass(p.ui.owner, Some(event), 1);
            DestroyWindow(p.ui.popup);
        }
    }
}

pub(in crate::desktop_pet) fn refresh(zh: bool) {
    CHINESE.set(zh);
    if let Some(p) = panel() {
        if unsafe { IsWindowVisible(p.ui.popup) } != 0 {
            p.refresh();
        }
    }
}

pub(in crate::desktop_pet) fn hover(inside: bool) {
    let Some(p) = panel() else { return };
    p.inside_pet.set(inside);
    unsafe {
        if inside {
            KillTimer(p.ui.popup, LEAVE);
            if !p.writing.get()
                && (p.card_only.get() || IsWindowVisible(p.ui.popup) == 0)
                && GetKeyState(VK_LBUTTON as i32) >= 0
            {
                p.show_trigger();
            }
        } else {
            p.leave();
        }
    }
}

pub(super) unsafe fn claim(request: u32) -> bool {
    panel().is_some_and(|p| p.change(|s| s.claim(request, Instant::now())))
}

pub(super) unsafe fn reply(request: u32, accepted: bool) -> bool {
    panel().is_some_and(|p| p.finish(request, accepted))
}

pub(super) unsafe fn hold(manual: bool) -> bool {
    let p = panel();
    let guarded = p.as_ref().is_some_and(|p| {
        p.submission.get().needs_guard(
            manual,
            GetWindowTextLengthW(p.ui.editor) != 0,
            p.composing.get(),
            Instant::now(),
        )
    });
    if manual || !guarded {
        PREPARING.set(true);
        if let Some(p) = p {
            p.refresh();
        }
    }
    guarded
}

pub(super) unsafe fn resume() {
    PREPARING.set(false);
    if let Some(p) = panel() {
        p.refresh();
    }
}

impl Panel {
    fn change<T>(&self, action: impl FnOnce(&mut Submission) -> T) -> T {
        let mut s = self.submission.get();
        let result = action(&mut s);
        self.submission.set(s);
        result
    }

    fn refresh(&self) {
        unsafe {
            self.ui.layout(
                self.writing.get(),
                !self.card_only.get(),
                self.submission.get(),
                CHINESE.get(),
                PREPARING.get(),
            );
            self.sync_send();
        }
    }

    fn can_send(&self, text: &str) -> bool {
        surface::ac_quick_can_send(
            self.writing.get(),
            !PREPARING.get() && !self.submission.get().pending(),
            self.composing.get(),
            !text.trim().is_empty(),
        )
    }

    unsafe fn sync_send(&self) {
        EnableWindow(self.ui.send, self.can_send(&self.ui.text()).into());
    }

    fn accepted(&self) -> bool {
        self.submission.get().phase == Phase::Accepted
    }

    unsafe fn leave(&self) {
        SetTimer(self.ui.popup, LEAVE, 280, None);
    }

    // KillTimer does not retract an already queued WM_TIMER. Give each wait
    // and success receipt its own ID so a stale tick cannot expire a retry.
    unsafe fn start_submission_timer(&self, delay_ms: u32) -> bool {
        let id = self.submission_timer.get().wrapping_add(1).max(LEAVE + 1);
        self.submission_timer.set(id);
        SetTimer(self.ui.popup, id, delay_ms, None) != 0
    }

    unsafe fn hide_if_away(&self) {
        if surface::ac_quick_leave(
            self.inside_pet.get() || self.inside_button.get(),
            self.writing.get(),
            self.accepted(),
        ) {
            self.hide_toolbar();
        }
    }

    unsafe fn hide_toolbar(&self) {
        self.card_only.set(true);
        self.inside_button.set(false);
        self.refresh();
    }

    unsafe fn collapse(&self) {
        self.card_only.set(false);
        surface::ac_quick_hide_card();
        self.writing.set(false);
        // A cancelled composition may never deliver WM_IME_ENDCOMPOSITION.
        // Keep the editor's draft, but never carry its old IME guard into a new edit.
        self.composing.set(false);
        self.inside_button.set(false);
        KillTimer(self.ui.popup, LEAVE);
        ShowWindow(self.ui.popup, SW_HIDE);
    }

    unsafe fn show_trigger(&self) {
        self.card_only.set(false);
        self.writing.set(false);
        self.refresh();
        ShowWindow(self.ui.popup, SW_SHOWNOACTIVATE);
    }

    unsafe fn activate(&self) {
        if PREPARING.get() {
            return;
        }
        if self.accepted() {
            KillTimer(self.ui.popup, self.submission_timer.get());
            self.change(|s| s.phase = Phase::Editing);
            self.collapse();
            super::ac_quick_open(self.submission.get().request);
            return;
        }
        self.writing.set(true);
        self.inside_button.set(false);
        self.refresh();
        SetForegroundWindow(self.ui.popup);
        SetFocus(self.ui.editor);
    }

    unsafe fn send(&self) {
        let text = self.ui.text();
        if !self.can_send(&text) {
            return;
        }
        let request = NEXT_REQUEST.get().wrapping_add(1);
        NEXT_REQUEST.set(request);
        if !self.change(|s| s.offer(request, Instant::now())) {
            return;
        }
        self.refresh();
        if !self.start_submission_timer(WAIT.as_millis() as u32) || !super::submit(request, &text) {
            self.finish(request, false);
        }
    }

    unsafe fn finish(&self, request: u32, accepted: bool) -> bool {
        if !self.change(|s| s.finish(request, accepted)) {
            return false;
        }
        KillTimer(self.ui.popup, self.submission_timer.get());
        if accepted {
            self.collapse();
            SetWindowTextW(self.ui.editor, windows_sys::w!(""));
            SendMessageW(self.ui.editor, EM_EMPTYUNDOBUFFER, 0, 0);
            self.show_trigger();
            if !self.start_submission_timer(RECEIPT_MS) {
                self.end_receipt();
            }
        } else {
            self.refresh();
            if self.writing.get() {
                SetFocus(self.ui.editor);
            }
        }
        true
    }

    unsafe fn end_receipt(&self) {
        self.change(|s| s.phase = Phase::Editing);
        super::ACCEPTED.take();
        self.refresh();
        self.hide_if_away();
    }

    unsafe fn timer(&self, timer: usize) {
        if timer == LEAVE {
            KillTimer(self.ui.popup, LEAVE);
            self.hide_if_away();
        } else if timer == self.submission_timer.get() {
            KillTimer(self.ui.popup, timer);
            if self.accepted() {
                self.end_receipt();
            } else if self.submission.get().pending() {
                self.change(Submission::timeout);
                self.refresh();
            }
        }
    }
}

unsafe extern "system" fn event(
    hwnd: HWND,
    msg: u32,
    w: WPARAM,
    l: LPARAM,
    _: usize,
    _: usize,
) -> LRESULT {
    let Some(p) = panel() else {
        return DefSubclassProc(hwnd, msg, w, l);
    };
    let ui = &p.ui;
    if hwnd == ui.owner {
        // Pressing the trigger can reorder the owner before BN_CLICKED. Only a
        // geometry change moves the anchor or invalidates the hover position.
        if matches!(msg, WM_MOVE | WM_SIZE) && IsWindowVisible(ui.popup) != 0 {
            if p.writing.get() || p.accepted() {
                p.refresh();
            } else {
                p.hide_toolbar();
            }
        }
        if msg == WM_NCDESTROY {
            PANEL.take();
            super::ACCEPTED.take();
        }
    } else if [ui.trigger, ui.list, ui.bell, ui.card].contains(&hwnd) {
        match msg {
            WM_MOUSEMOVE if !p.inside_button.replace(true) => {
                let mut track = TRACKMOUSEEVENT {
                    cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                    dwFlags: TME_LEAVE,
                    hwndTrack: hwnd,
                    dwHoverTime: 0,
                };
                TrackMouseEvent(&mut track);
            }
            WM_MOUSELEAVE => {
                p.inside_button.set(false);
                p.leave();
            }
            _ => (),
        }
    } else if hwnd == ui.editor {
        match msg {
            WM_SETTEXT
            | WM_SETFOCUS
            | WM_KILLFOCUS
            | WM_IME_STARTCOMPOSITION
            | WM_IME_ENDCOMPOSITION => {
                if msg == WM_KILLFOCUS || msg == WM_IME_ENDCOMPOSITION {
                    p.composing.set(false);
                } else if msg == WM_IME_STARTCOMPOSITION && p.writing.get() && GetFocus() == hwnd {
                    p.composing.set(true);
                }
                if matches!(msg, WM_IME_STARTCOMPOSITION | WM_IME_ENDCOMPOSITION) {
                    p.change(|s| s.edited(Instant::now()));
                }
                // Read the final buffer after EDIT processes the message. Multiline
                // WM_SETTEXT and IME cancellation need not emit EN_CHANGE.
                let result = DefSubclassProc(hwnd, msg, w, l);
                p.sync_send();
                return result;
            }
            WM_KEYDOWN | WM_SYSKEYDOWN if !p.composing.get() && w == VK_ESCAPE as usize => {
                p.collapse();
                return 0;
            }
            WM_KEYDOWN | WM_SYSKEYDOWN if !p.composing.get() && w == VK_RETURN as usize => {
                // EM_REPLACESEL is a programmatic edit, not ordinary typing.
                if PREPARING.get() || p.submission.get().pending() {
                    return 0;
                }
                if GetKeyState(VK_SHIFT as i32) < 0 || GetKeyState(VK_MENU as i32) < 0 {
                    SendMessageW(hwnd, EM_REPLACESEL, 1, windows_sys::w!("\r\n") as isize);
                } else if l & (1 << 30) == 0 {
                    p.send();
                }
                return 0;
            }
            WM_CHAR | WM_SYSCHAR if !p.composing.get() && matches!(w, 10 | 13 | 27) => return 0,
            WM_PAINT => {
                let result = DefSubclassProc(hwnd, msg, w, l);
                if !p.composing.get() {
                    ui.placeholder(CHINESE.get());
                }
                return result;
            }
            _ => (),
        }
    } else if hwnd == ui.popup {
        match msg {
            WM_DRAWITEM if l != 0 => {
                ui.draw_button(&*(l as *const _), p.accepted());
                return 1;
            }
            WM_CTLCOLOREDIT | WM_CTLCOLORSTATIC => return ui.control_color(w as _, l as HWND),
            WM_SHOWWINDOW => ui.show_shadow(w != 0),
            WM_MOUSEACTIVATE if !p.writing.get() => return MA_NOACTIVATE as isize,
            WM_ACTIVATE if w & 0xffff == WA_INACTIVE as usize && p.writing.get() => p.collapse(),
            WM_CLOSE => {
                p.collapse();
                return 0;
            }
            WM_TIMER => {
                p.timer(w);
                return 0;
            }
            WM_COMMAND => {
                let control = l as HWND;
                let code = (w >> 16) as u32;
                if control == ui.editor && code == EN_CHANGE && !p.accepted() {
                    p.change(|s| s.edited(Instant::now()));
                    p.refresh();
                    super::ac_quick_stroke();
                } else if code == BN_CLICKED {
                    if control == ui.trigger {
                        p.activate();
                    } else if control == ui.list {
                        p.collapse();
                        surface::ac_quick_list();
                    } else if control == ui.bell {
                        surface::ac_quick_toggle();
                        p.refresh();
                    } else if control == ui.card {
                        surface::ac_quick_open_card();
                        p.collapse();
                    } else if control == ui.close {
                        p.collapse();
                    } else if control == ui.send {
                        p.send();
                    }
                }
                return 0;
            }
            _ => (),
        }
    }
    DefSubclassProc(hwnd, msg, w, l)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ptr::null_mut;
    use windows_sys::{w, Win32::Foundation::RECT};

    unsafe fn test_pet() -> HWND {
        let owner = CreateWindowExW(
            WS_EX_NOACTIVATE | WS_EX_TOPMOST,
            w!("STATIC"),
            w!("test"),
            WS_POPUP,
            0,
            0,
            80,
            80,
            null_mut(),
            null_mut(),
            null_mut(),
            null_mut(),
        );
        assert!(!owner.is_null());
        attach(owner).unwrap();
        owner
    }

    #[test]
    fn trigger_click_keeps_the_editor_visible_across_owner_reordering() {
        unsafe {
            let owner = test_pet();
            ShowWindow(owner, SW_SHOWNOACTIVATE);
            let p = panel().unwrap();
            p.show_trigger();
            let ui = &p.ui;
            assert_ne!(IsWindowVisible(ui.trigger), 0);
            SendMessageW(ui.trigger, WM_LBUTTONDOWN, 1, 0x000a000a);
            // Activating the button can reorder the owned windows before BN_CLICKED.
            assert_ne!(
                SetWindowPos(
                    owner,
                    HWND_NOTOPMOST,
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
                ),
                0
            );
            assert_ne!(IsWindowVisible(ui.trigger), 0);
            SendMessageW(ui.trigger, WM_LBUTTONUP, 0, 0x000a000a);
            assert_ne!(IsWindowVisible(ui.editor), 0);
            assert_eq!(GetFocus(), ui.editor);
            assert_eq!(IsWindowVisible(ui.trigger), 0);

            SetWindowTextW(ui.editor, w!("草稿"));
            SendMessageW(ui.close, BM_CLICK, 0, 0);
            assert_eq!(IsWindowVisible(ui.popup), 0);
            p.show_trigger();
            SendMessageW(ui.trigger, BM_CLICK, 0, 0);
            assert_ne!(IsWindowVisible(ui.editor), 0);
            assert_eq!(ui.text(), "草稿");
            SendMessageW(ui.editor, WM_KEYDOWN, VK_ESCAPE as usize, 0);
            p.show_trigger();
            MoveWindow(owner, 20, 20, 80, 80, 1);
            assert_eq!(IsWindowVisible(ui.popup), 0);
            remove();
            DestroyWindow(owner);
        }
    }

    #[test]
    fn leaving_keeps_only_the_opted_in_chat_until_fold_or_replacement() {
        unsafe {
            let owner = test_pet();
            ShowWindow(owner, SW_SHOWNOACTIVATE);
            let p = panel().unwrap();
            let ui = &p.ui;
            let update = |id: &str, status: &str| {
                surface::update(&[crate::desktop_pet::ActiveSession {
                    id: id.into(),
                    label: "Review".into(),
                    heading: Some(status.into()),
                    card_title: None,
                }]);
                refresh(false);
            };
            update("one", "Running");
            p.show_trigger();
            SendMessageW(ui.bell, BM_CLICK, 0, 0);
            hover(false);
            p.timer(LEAVE);
            assert_eq!(IsWindowVisible(ui.bell), 0);
            assert_ne!(IsWindowVisible(ui.card), 0);
            let mut popup = RECT::default();
            let mut card = RECT::default();
            GetWindowRect(ui.popup, &mut popup);
            GetWindowRect(ui.card, &mut card);
            assert_eq!((popup.top, popup.bottom), (card.top, card.bottom));
            MoveWindow(owner, 50, 50, 80, 80, 1);
            update("one", "Waiting");
            assert_ne!(IsWindowVisible(ui.card), 0);
            assert_eq!(IsWindowVisible(ui.trigger), 0);
            hover(true);
            assert_ne!(IsWindowVisible(ui.bell), 0);
            SendMessageW(ui.bell, BM_CLICK, 0, 0);
            assert_eq!(IsWindowVisible(ui.card), 0);
            SendMessageW(ui.bell, BM_CLICK, 0, 0);
            hover(false);
            p.timer(LEAVE);
            update("two", "Running");
            assert_eq!(IsWindowVisible(ui.popup), 0);
            assert!(!surface::activity().expanded);
            surface::update(&[]);
            remove();
            DestroyWindow(owner);
        }
    }

    #[test]
    fn activity_and_editor_share_the_popup_without_changing_the_draft() {
        unsafe {
            let owner = test_pet();
            ShowWindow(owner, SW_SHOWNOACTIVATE);
            let p = panel().unwrap();
            let ui = &p.ui;
            let click = |h| {
                SendMessageW(h, BM_CLICK, 0, 0);
            };
            let ready = || IsWindowEnabled(ui.send) != 0;
            surface::update(&[crate::desktop_pet::ActiveSession {
                id: "sample".into(),
                label: "Review the plan".into(),
                heading: Some("Running".into()),
                card_title: Some("Review the plan".into()),
            }]);
            p.show_trigger();
            assert_eq!(IsWindowVisible(ui.card), 0);
            assert_ne!(IsWindowEnabled(ui.list), 0);
            click(ui.bell);
            assert_ne!(IsWindowVisible(ui.card), 0);
            click(ui.trigger);
            assert_eq!(GetFocus(), ui.editor);
            assert_ne!(IsWindowVisible(ui.card), 0);
            assert!(!ready());
            SendMessageW(ui.editor, WM_CHAR, '好' as usize, 0);
            assert_eq!(ui.text(), "好");
            assert!(ready());
            SendMessageW(ui.editor, WM_IME_STARTCOMPOSITION, 0, 0);
            assert!(!ready());
            SendMessageW(ui.editor, WM_IME_ENDCOMPOSITION, 0, 0);
            assert!(ready());
            surface::update(&[]);
            p.refresh();
            assert_eq!(IsWindowVisible(ui.card), 0);
            assert_eq!(GetFocus(), ui.editor);
            assert_eq!(ui.text(), "好");
            click(ui.close);
            p.show_trigger();
            assert_eq!(IsWindowEnabled(ui.bell), 0);
            click(ui.trigger);
            assert!(ready());
            SendMessageW(ui.editor, WM_CHAR, VK_BACK as usize, 0);
            assert_eq!(ui.text(), "");
            assert!(!ready());
            SendMessageW(ui.editor, WM_CHAR, '新' as usize, 0);
            assert!(ready());
            SetWindowTextW(ui.editor, w!(""));
            assert!(!ready());
            remove();
            DestroyWindow(owner);
        }
    }

    #[test]
    fn actual_editor_freezes_only_during_update_and_keeps_collapsed_drafts() {
        unsafe {
            let owner = test_pet();
            let p = panel().unwrap();
            let edit = p.ui.editor;
            let read_only = || GetWindowLongW(edit, GWL_STYLE) & ES_READONLY != 0;
            assert!(!hold(false));
            assert!(read_only());
            resume();
            assert!(!read_only());
            SetWindowTextW(edit, w!("中文草稿"));
            p.collapse();
            assert!(hold(false));
            assert!(!read_only());
            assert!(hold(true));
            assert!(read_only());
            assert_eq!(IsWindowEnabled(p.ui.trigger), 0);
            resume();
            assert!(!read_only());
            assert_eq!(p.ui.text(), "中文草稿");
            assert!(p.change(|s| s.offer(11, Instant::now())));
            assert!(p.start_submission_timer(15000));
            let stale = p.submission_timer.get();
            assert!(reply(11, false));
            assert!(p.change(|s| s.offer(12, Instant::now())));
            assert!(p.start_submission_timer(15000));
            p.timer(stale);
            assert!(claim(12));
            p.timer(p.submission_timer.get());
            assert_eq!(p.submission.get().phase, Phase::Unconfirmed);
            assert!(read_only());
            assert!(reply(12, false));
            assert!(!read_only());
            assert_eq!(p.ui.text(), "中文草稿");
            remove();
            assert!(!claim(12) && !reply(12, true));
            assert_eq!(IsWindow(edit), 0);
            DestroyWindow(owner);
        }
    }
}
