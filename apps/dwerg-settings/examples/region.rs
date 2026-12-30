//! A zone picker at a fixed instant, without a desktop session, for the pictures in tests/desk.

#![allow(clippy::unwrap_used, reason = "a missing test fixture ends the example")]

#[path = "../src/region_surface.rs"]
mod surface;

use std::time::{Duration, SystemTime};

use dwerg_setup::Zones;
use dwerg_setup_ui::zone_map::{self, Map};
use nd::prelude::*;

struct Example {
    zones: Zones,
    name: String,
    search: Entity<TextFieldState>,
}

impl Render for Example {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let now = SystemTime::UNIX_EPOCH + Duration::from_secs(1_798_106_400);
        let width = window.viewport_size().width;
        let mut content = v_flex()
            .size_full()
            .p(px(18.))
            .gap(px(14.))
            .bg(cx.theme().surface.base)
            .child(zone_map::search(&self.search));
        let wanted = self.search.read(cx).text();
        if wanted.is_empty() {
            let city = self.zones.named(&self.name).unwrap();
            let offset = self.zones.offset(&city.name, now).unwrap();
            let map = Map::new(city, offset.standard);
            let image = nd_ui::NativeElement::new::<Map>("zone-image", map).w_full().h(px(width / 2. - 6.)).flex_none();
            content = content.child(image).child(zone_map::detail(&self.zones, &self.name, now, true, cx));
        } else {
            let list = zone_map::results(&self.zones, wanted, &[], "", |_, _, _, _| {}, cx);
            content = content.child(div().flex_1().min_h_0().child(list));
        }
        scaffold().toolbar(toolbar().title("Time Zone")).content(content)
    }
}

fn main() -> nd::Result<()> {
    Application::new(nd::manifest!()).run(|cx| {
        surface::register(cx);
        let name = std::env::args().nth(1).unwrap();
        let options = WindowOptions::main("main").title("Time Zone").size(size(px(960.), px(760.)));
        cx.open_window(options, |window, cx| {
            let search = cx.new(|cx| TextFieldState::new(window, cx));
            if name == "search" {
                search.update(cx, |field, cx| field.set_text("Spain", window, cx));
            }
            cx.new(|_| Example { zones: Zones::read().unwrap(), name, search })
        });
    })
}
