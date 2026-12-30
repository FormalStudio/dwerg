//! Links go to the original control, including its override and reset menu.

use nd::prelude::*;

use super::{View, prefs};

impl View {
    pub(super) fn accessibility_link(&self, key: &'static str, label: &'static str, cx: &Context<Self>) -> AnyElement {
        let view = cx.weak_entity();
        let go = move |window: &mut Window, cx: &mut App| {
            let _ = view.update(cx, |view, cx| view.go_to(key, window, cx));
        };
        let click = go.clone();
        let next = icon_button(format!("access-{key}"), Icon::symbolic("go-next-symbolic", Icon::ChevronRight))
            .tooltip(label)
            .tab_stop(true)
            .on_click(move |_, window, cx| click(window, cx));
        prefs::row(format!("access-{key}-row"), label).on_press(go).control(next).build(cx)
    }
}

impl View {
    /// Offers the methods of the running framework to the Layouts page.
    pub fn offer_engines(&mut self, engines: dwerg_services::engines::Engines, cx: &mut Context<Self>) {
        self.engines = engines;
        cx.notify();
    }
}
