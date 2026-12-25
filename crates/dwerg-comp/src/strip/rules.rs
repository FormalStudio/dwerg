//! What the user's file says of layouts, as the model takes it.

use dwerg_layout::{Command, Dwindle, Free, Layout, Rules, Tiling};
use dwerg_settings::{Settings, TilingLayout};

use crate::State;

fn layout(name: TilingLayout) -> &'static dyn Layout {
    match name {
        TilingLayout::Free => &Free,
        TilingLayout::Dwindle => &Dwindle,
        TilingLayout::Scrolling => &dwerg_layout::Scrolling,
    }
}

fn rules(settings: &Settings) -> Rules {
    let tiling = Tiling { layout: layout(settings.tiling.layout), ..Tiling::default() };
    Rules { tiling, ..Rules::default() }
}

impl State {
    /// There are other settings.
    pub(crate) fn rules_changed(&mut self) {
        self.apply(Command::SetRules(rules(&self.settings)));
    }
}
