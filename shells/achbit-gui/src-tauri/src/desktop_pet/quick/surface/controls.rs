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
) -> Layout {
    let full = available.clamp(1., 332.);
    let bar_width = if open { full } else { full.min(120.) };
    let bar_height = if open {
        text.clamp(24., 104.) + 20. + if notice { 22. } else { 0. }
    } else {
        40.
    };
    let card_top = bar_height + 12.;
    let card_height = if expanded { 56. } else { 0. };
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
