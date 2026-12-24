//! The keyboard's way through a row of items.

use dwerg_ui::gpui::{App, KeyDownEvent, Window};

/// Moves the focus with Tab and the arrow keys, which go round at the ends. Returns whether the key was one of them.
pub fn step(event: &KeyDownEvent, rtl: bool, window: &mut Window, cx: &mut App) -> bool {
    let back = match event.keystroke.key.as_str() {
        "tab" => event.keystroke.modifiers.shift,
        "right" => rtl,
        "left" => !rtl,
        _ => return false,
    };
    if back {
        window.focus_prev(cx)
    } else {
        window.focus_next(cx)
    }
    true
}
