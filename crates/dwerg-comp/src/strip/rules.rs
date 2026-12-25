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

/// Only what the settings say is another one.
fn rules(settings: &Settings, now: &Rules) -> Rules {
    let said = &settings.tiling;
    let tiling = Tiling {
        layout: layout(said.layout),
        together: said.together,
        gap: said.gap,
        outer_gap: said.outer_gap,
        widths: said.widths.clone(),
        column_width: said.column_width,
        follow: match said.follow {
            dwerg_settings::Follow::Least => Follow::Least,
            dwerg_settings::Follow::Centre => Follow::Centre,
        },
        ..now.tiling.clone()
    };
    Rules { tiling, ..now.clone() }
}

impl State {
    /// There are other settings.
    pub(crate) fn rules_changed(&mut self) {
        self.apply(Command::SetRules(rules(&self.settings, self.desktop.layout().rules())));
    }
}

#[cfg(test)]
mod tests {
    use dwerg_layout::{Count, Displays};

    use super::*;

    #[test]
    fn what_the_settings_do_not_say_stays() {
        let tiling = Tiling { workspaces: vec![(2, &Dwindle)], gap: 9., ..Tiling::default() };
        let now = Rules { count: Count::Fixed(4), displays: Displays::Separate, tiling, ..Rules::default() };
        let next = rules(&Settings::default(), &now);
        assert_eq!((next.tiling.gap, &next.tiling.workspaces), (0., &now.tiling.workspaces));
        assert_eq!((next.count, next.displays), (now.count, now.displays));
    }
}
