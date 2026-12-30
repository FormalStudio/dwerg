//! An installer can build the views without any desktop session or shell.

#![allow(clippy::unwrap_used, reason = "a missing test fixture ends the test")]

use std::time::SystemTime;

use dwerg_setup::{LocaleName, Zones};
use dwerg_setup_ui::{language, layout_picker, zone_map};
use nd::{prelude::*, test::TestApp};

struct Installer {
    query: Entity<TextFieldState>,
    zones: Zones,
}

impl Render for Installer {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let locales = [LocaleName::of("es_ES.UTF-8"), LocaleName::of("en_GB.UTF-8")];
        let now = SystemTime::UNIX_EPOCH;
        let layouts = layout_picker::choices(&dwerg_setup::layouts(), &[], "Spanish");
        v_flex()
            .child(language::list(&locales, &self.query, &locales[0].name, |_, _, _| {}, cx))
            .child(language::examples(&locales[0].name, now, cx))
            .child(layout_picker::list(layouts, None, |_, _, _| {}))
            .child(zone_map::search(&self.query))
            .child(zone_map::results(&self.zones, "Spain", &[], "", |_, _, _, _| {}, cx))
            .child(zone_map::detail(&self.zones, "Europe/Madrid", now, true, cx))
    }
}

#[nd::test]
fn installer_sees_names_and_examples(cx: &mut TestApp) {
    let window = cx.open_window_with(WindowOptions::main("installer"), |window, cx| {
        let query = cx.new(|cx| TextFieldState::new(window, cx));
        cx.new(|_| Installer { query, zones: Zones::read().unwrap() })
    });
    cx.run_until_idle();
    for id in ["locale-search", "locales", "formats-preview", "layouts", "city-search", "cities"] {
        assert!(cx.node_with_id(window.id(), id).is_some(), "{id}");
    }
    let spanish = LocaleName::of("es_ES.UTF-8");
    assert!(spanish.matches("espanol"));
    let samples = spanish.examples(SystemTime::UNIX_EPOCH);
    assert_eq!(samples[2], "12.345,67");
    assert!(samples[3].ends_with('€'));
    assert!(LocaleName::of("en_US.UTF-8").examples(SystemTime::UNIX_EPOCH)[3].starts_with('$'));
}
