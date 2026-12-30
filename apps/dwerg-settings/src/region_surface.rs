//! NativeDesktop's custom widget bridge lives in the host, so the picker needs no backend crate.
use dwerg_setup_ui::zone_map::Map;
use nd::prelude::*;
use nd_backend_gpui::custom::{self, CustomCx, CustomWidget};

struct Draw;

pub fn register(cx: &mut App) {
    dwerg_setup_ui::bind_keys(cx);
    custom::register::<Map>(Draw);
}

impl CustomWidget for Draw {
    fn element(&self, cx: &CustomCx<'_>, _: &mut gpui::Window) -> gpui::AnyElement {
        use gpui::IntoElement as _;
        let Some(map) = cx.props().downcast_ref::<Map>() else { return gpui::Empty.into_any_element() };
        let theme = cx.theme();
        let (emit, wake) = (cx.emitter(), cx.waker());
        map.draw(theme.surface.raised, theme.text.primary, theme.accent, move |event, cx| {
            emit.emit(event);
            wake(cx);
        })
    }
}
