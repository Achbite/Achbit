// The button and the submit action must agree, including while text is marked.
#[cfg_attr(target_os = "macos", no_mangle)]
pub extern "C" fn ac_quick_can_send(
    writing: bool,
    editable: bool,
    composing: bool,
    has_text: bool,
) -> bool {
    writing && editable && !composing && has_text
}

// Leaving the accessory ends hover, never an edit, a receipt or a pinned chat.
#[cfg_attr(target_os = "macos", no_mangle)]
pub extern "C" fn ac_quick_leave(inside: bool, writing: bool, receipt: bool) -> bool {
    !inside && !writing && !receipt
}

// Logical dimensions. Keep the toolbar and the editor centred on the same axis.
#[repr(C)]
pub struct Layout {
    pub width: f64,
    pub height: f64,
    pub bar_width: f64,
    pub bar_height: f64,
    pub card_top: f64,
    pub card_height: f64,
}

#[cfg_attr(target_os = "macos", no_mangle)]
pub extern "C" fn ac_quick_layout(
    available: f64,
    open: bool,
    text: f64,
    notice: bool,
    expanded: bool,
    toolbar: bool,
) -> Layout {
    let full = available.clamp(1., 332.);
    let card_height = if expanded { 56. } else { 0. };
    if !open && !toolbar {
        // No vacant toolbar hit area or shadow. Zero height means no popup.
        return Layout {
            width: if expanded { full } else { 0. },
            height: card_height,
            bar_width: 0.,
            bar_height: 0.,
            card_top: 0.,
            card_height,
        };
    }
    let bar_width = if open { full } else { full.min(120.) };
    let bar_height = if open {
        text.clamp(24., 104.) + 20. + if notice { 22. } else { 0. }
    } else {
        40.
    };
    let card_top = bar_height + 12.;
    Layout {
        width: if expanded { full } else { bar_width },
        height: if expanded {
            card_top + card_height
        } else {
            bar_height
        },
        bar_width,
        bar_height,
        card_top,
        card_height,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn leaving_only_clears_the_hover_layer() {
        assert!(!ac_quick_leave(true, false, false));
        assert!(!ac_quick_leave(false, true, false));
        assert!(!ac_quick_leave(false, false, true));
        assert!(ac_quick_leave(false, false, false));
        let pinned = ac_quick_layout(1024., false, 0., false, true, false);
        assert_eq!((pinned.width, pinned.height), (332., 56.));
        assert_eq!(
            (pinned.bar_width, pinned.bar_height, pinned.card_top),
            (0., 0., 0.)
        );
        let narrow = ac_quick_layout(240., false, 0., false, true, false);
        assert_eq!((narrow.width, narrow.height), (240., 56.));
        let hidden = ac_quick_layout(1024., false, 0., false, false, false);
        assert_eq!((hidden.width, hidden.height), (0., 0.));
        let hovering = ac_quick_layout(1024., false, 0., false, true, true);
        assert_eq!(
            (hovering.bar_width, hovering.bar_height, hovering.card_top),
            (120., 40., 52.)
        );
    }
}
