//! What the user's file says of layouts, as the model takes it.

use dwerg_layout::{Command, Dwindle, Follow, Free, Layout, OutputId, Rules, Tiling};
use dwerg_settings::{Settings, TilingLayout};

use crate::State;

/// The layouts there are, in the order they are shown in.
pub(super) const LAYOUTS: [&dyn Layout; 3] = [&Free, &Dwindle, &dwerg_layout::Scrolling];

/// A layout by its name in the settings.
pub(super) fn named(name: &str) -> Option<&'static dyn Layout> {
    LAYOUTS.into_iter().find(|layout| layout.name() == name)
}

fn layout(name: TilingLayout) -> &'static dyn Layout {
    match name {
        TilingLayout::Free => &Free,
        TilingLayout::Dwindle => &Dwindle,
        TilingLayout::Scrolling => &dwerg_layout::Scrolling,
    }
}

fn rules(settings: &Settings, displays: Vec<(OutputId, &'static dyn Layout)>) -> Rules {
    let said = &settings.tiling;
    let tiling = Tiling {
        layout: layout(said.layout),
        displays,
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
        let displays = self.strips.of_outputs.iter().map(|(id, layout)| (*id, *layout)).collect();
        self.apply(Command::SetRules(rules(&self.settings, displays)));
    }
}
