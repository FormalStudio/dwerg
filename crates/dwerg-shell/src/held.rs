//! What the pointer does with the buttons of a view, each with a fill of its own that comes and goes.

use std::hash::Hash;

use dwerg_ui::gpui::{
    App, Context, Div, InteractiveElement, MouseButton, Stateful, StatefulInteractiveElement, Window,
};
use nd_adwaita::{Fades, fade::Held};

/// Has the fades of a view follow the pointer on an element.
pub fn follow<V: 'static, K: Copy + Eq + Hash + 'static>(
    element: Stateful<Div>,
    key: K,
    fades: fn(&mut V) -> &mut Fades<K>,
    cx: &Context<V>,
) -> Stateful<Div> {
    let hover = cx.listener(move |view, hovered: &bool, _, cx| {
        fades(view).set_pointer(key, |held| held.hovered = *hovered);
        cx.notify();
    });
    element
        .on_hover(hover)
        .on_mouse_down(MouseButton::Left, press(key, true, fades, cx))
        .on_mouse_up(MouseButton::Left, press(key, false, fades, cx))
        .on_mouse_up_out(MouseButton::Left, press(key, false, fades, cx))
}

fn press<V: 'static, K: Copy + Eq + Hash + 'static, E: 'static>(
    key: K,
    pressed: bool,
    fades: fn(&mut V) -> &mut Fades<K>,
    cx: &Context<V>,
) -> impl Fn(&E, &mut Window, &mut App) + 'static {
    cx.listener(move |view, _, _, cx| {
        if fades(view).pointer(key).pressed != pressed {
            fades(view).set_pointer(key, |held| held.pressed = pressed);
            cx.notify();
        }
    })
}

/// What the pointer does with a button now. Beside one that it pressed it would do nothing.
pub fn held<K: Copy + Eq + Hash>(fades: &Fades<K>, key: K, window: &Window) -> Held {
    // GPUI takes the pointer for where it was last, also when it has left the window.
    match fades.pointer(key) {
        held if held.hovered && window.is_window_hovered() => held,
        _ => Held::default(),
    }
}
