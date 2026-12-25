//! What the user's file says of layouts, as the model takes it.

use dwerg_layout::{Command, Dwindle, Follow, Free, Layout, Rules, Tiling};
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
    let said = &settings.tiling;
    let tiling = Tiling {
        layout: layout(said.layout),
        gap: said.gap,
        outer_gap: said.outer_gap,
        widths: said.widths.clone(),
        column_width: said.column_width,
        follow: match said.follow {
            dwerg_settings::Follow::Least => Follow::Least,
            dwerg_settings::Follow::Centre => Follow::Centre,
        },
        ..Tiling::default()
    };
    Rules { tiling, ..Rules::default() }
}

impl State {
    /// There are other settings.
    pub(crate) fn rules_changed(&mut self) {
        self.apply(Command::SetRules(rules(&self.settings)));
    }
}
