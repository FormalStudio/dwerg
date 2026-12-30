//! What the user's file says of layouts, as the model takes it.

use dwerg_layout::{Command, Dwindle, Follow, Free, Layout, OutputId, Rules, Tiling};
use dwerg_settings::{Display, Monitor, Settings, TilingLayout, of_monitors};

use crate::{State, backend::OutputInfo};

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

/// Only what the settings say is another one.
fn rules(settings: &Settings, displays: Vec<(OutputId, &'static dyn Layout)>, now: &Rules) -> Rules {
    let said = &settings.tiling;
    let w = &settings.workspaces;
    let tiling = Tiling {
        vertical: [("free", w.free_direction), ("dwindle", w.dwindle_direction), ("scrolling", w.scrolling_direction)]
            .into_iter()
            .filter_map(|(name, direction)| (direction == dwerg_settings::WorkspaceDirection::Vertical).then_some(name))
            .collect(),
        layout: layout(said.layout),
        together: said.together,
        displays,
        workspaces: settings
            .workspaces
            .layout
            .iter()
            .filter_map(|one| Some((one.workspace?, layout(one.layout?))))
            .collect(),
        gap: said.gap,
        outer_gap: said.outer_gap,
        widths: said.widths.clone(),
        column_width: said.column_width,
        follow: match said.follow {
            dwerg_settings::Follow::Least => Follow::Least,
            dwerg_settings::Follow::Centre => Follow::Centre,
        },
    };
    Rules { tiling, dash: settings.dock.icon_size, ..now.clone() }
}

impl State {
    /// There are other settings.
    pub(crate) fn rules_changed(&mut self) {
        let of = self.said_of_displays().into_iter().filter_map(|(id, said)| Some((id, layout(said.layout?))));
        // The first one counts.
        let displays = self.strips.of_outputs.iter().map(|(id, layout)| (*id, *layout)).chain(of).collect();
        self.apply(Command::SetRules(rules(&self.settings, displays, self.desktop.layout().rules())));
    }

    /// What the user's file says of each display that is or was there, where it says anything.
    pub(crate) fn said_of_displays(&self) -> Vec<(OutputId, &Display)> {
        let (ids, monitors): (Vec<_>, Vec<_>) = self.strips.monitors.clone().into_iter().unzip();
        let said = &self.settings.display;
        ids.into_iter().zip(of_monitors(said, &monitors)).filter_map(|(id, at)| Some((id, said.get(at?)?))).collect()
    }

    /// These displays are about to be there. One that goes is still known: its windows may wait for it, laid out as they
    /// were.
    pub(crate) fn displays_come(&mut self, all: &[OutputInfo]) {
        let mut others = false;
        for OutputInfo { id, identity, .. } in all {
            let monitor = Monitor::from(identity.clone());
            others |= self.strips.monitors.insert(*id, monitor.clone()) != Some(monitor);
        }
        if others {
            self.look_up_displays();
        }
        if others && !self.settings.display.is_empty() {
            self.rules_changed();
        }
        if others && !self.settings.workspaces.pin.is_empty() {
            self.window_rules_changed();
        }
    }
}

#[cfg(test)]
mod tests {
    use dwerg_layout::{Count, Displays};

    use super::*;

    #[test]
    fn what_the_settings_do_not_say_stays() {
        let now = Rules { count: Count::Fixed(4), displays: Displays::Separate, ..Rules::default() };
        let next = rules(&Settings::default(), Vec::new(), &now);
        assert_eq!((next.count, next.displays), (now.count, now.displays));
    }
}
