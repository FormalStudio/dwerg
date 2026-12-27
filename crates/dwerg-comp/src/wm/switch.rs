//! Going from app to app or from window to window while a modifier is held. The compositor reads the keys and changes the
//! window by itself; the shell only shows what is selected.

use std::time::Duration;

use dwerg_layout::{Command, Rect, Spot, WindowId};
use dwerg_protocol::server::{dwerg_desktop_v1::SwitcherMode, dwerg_surface_v1::Reason};
use dwerg_scene::{Content, Node, NodeId};
use dwerg_settings::{
    Action, Reach, Through,
    keys::{Cycle, Modifiers},
};
use smithay::reexports::wayland_server::{Resource, backend::ClientId};

use super::{held::Held, offer::Room};
use crate::{State, TimerId, accent};

/// The surface of the shell that shows the windows.
pub(super) const NAME: &str = "switcher";

/// Codes of `linux/input-event-codes.h`.
pub(super) const ESCAPE: u32 = 1;
pub(super) const TAB: u32 = 15;
pub(super) const ENTER: u32 = 28;
const ABOVE_TAB: u32 = 41;
pub(super) const SPACE: u32 = 57;
const F4: u32 = 62;
pub(super) const KEYPAD_ENTER: u32 = 96;
const UP: u32 = 103;
pub(super) const LEFT: u32 = 105;
pub(super) const RIGHT: u32 = 106;
const DOWN: u32 = 108;

/// How long after its last key one that nothing is held for goes to its window.
const NOTHING_HELD: Duration = Duration::from_millis(1500);
/// The frame round the window that a switch without a popup is at.
const FRAME: f64 = 5.;

/// A switch that is not over.
pub(super) struct Switch {
    choice: Choice,
    /// Whether the shell shows it.
    popup: bool,
    pub held: Held,
    timer: Option<TimerId>,
    frame: Option<NodeId>,
    /// The selected window goes there, and it stays open until then.
    pub room: Option<Room>,
}

/// What a switch goes through and where it is.
#[derive(Debug, PartialEq)]
pub(super) struct Choice {
    through: Through,
    /// Those of an app together, or each by itself. The one used last is the first, of the groups as well as in each, and
    /// none is empty.
    groups: Vec<Vec<WindowId>>,
    group: usize,
    window: usize,
    /// Whether it goes through the windows of the group.
    inside: bool,
}

/// What the windows of an app have in common. One that says no id is known by its connection.
#[derive(PartialEq)]
enum Of {
    Id(String),
    Client(ClientId),
    Window(WindowId),
}

/// What a key does to a switch.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Step {
    Next {
        back: bool,
    },
    /// Another window of the same app.
    Window {
        back: bool,
    },
    /// The arrow keys, which stay among the windows once they are there.
    Beside {
        back: bool,
    },
    Into,
    OutOf,
    Go,
    Cancel,
    Close,
    Quit,
}

impl Switch {
    pub fn for_room(choice: Choice, room: Room) -> Self {
        let held = Held::by_nothing(room.output, room.on);
        Self { choice, popup: true, held, timer: None, frame: None, room: Some(room) }
    }
}

impl Step {
    fn of(which: Cycle, back: bool) -> Self {
        if which == Cycle::OfApp { Self::Window { back } } else { Self::Next { back } }
    }

    fn repeats(self) -> bool {
        matches!(self, Self::Next { .. } | Self::Window { .. } | Self::Beside { .. })
    }
}

fn turn(at: usize, count: usize, back: bool) -> usize {
    if back { at.checked_sub(1).unwrap_or(count - 1) } else { (at + 1) % count }
}

impl Choice {
    /// At the first group, which has the window in use if there is one.
    pub fn new(through: Through, groups: Vec<Vec<WindowId>>) -> Option<Self> {
        (!groups.is_empty()).then_some(Self { through, groups, group: 0, window: 0, inside: false })
    }

    fn selected(&self) -> WindowId {
        self.groups[self.group][self.window]
    }

    /// Whether a window is what is selected, and not all of an app.
    fn is_at_window(&self) -> bool {
        self.inside || self.through == Through::Windows
    }

    fn go(&mut self, step: Step) {
        let windows = self.groups[self.group].len();
        match step {
            Step::Beside { back } if self.inside => self.go(Step::Window { back }),
            Step::Window { back } if self.through == Through::Apps => {
                (self.window, self.inside) = (turn(self.window, windows, back), windows > 1);
            }
            Step::Next { back } | Step::Window { back } | Step::Beside { back } => {
                self.group = turn(self.group, self.groups.len(), back);
                (self.window, self.inside) = (0, false);
            }
            Step::Into => self.inside = windows > 1,
            Step::OutOf => (self.window, self.inside) = (0, false),
            _ => {}
        }
    }

    /// Selects a window. False when it is not among them.
    fn select(&mut self, window: WindowId) -> bool {
        let place = |windows: &Vec<WindowId>| windows.iter().position(|id| *id == window);
        let Some((group, at)) = self.groups.iter().enumerate().find_map(|(i, all)| Some((i, place(all)?))) else {
            return false;
        };
        self.inside = at > 0 || self.inside && group == self.group;
        (self.group, self.window) = (group, at);
        true
    }

    /// A window is gone. False when it was the last.
    fn lose(&mut self, window: WindowId) -> bool {
        let selected = self.selected();
        self.groups.iter_mut().for_each(|windows| windows.retain(|id| *id != window));
        let before = self.groups[..self.group].iter().filter(|windows| windows.is_empty()).count();
        self.group -= before;
        self.groups.retain(|windows| !windows.is_empty());
        let Some(last) = self.groups.len().checked_sub(1) else { return false };
        self.group = self.group.min(last);
        if !self.select(selected) {
            let windows = self.groups[self.group].len();
            self.window = self.window.min(windows - 1);
            self.inside &= windows > 1;
        }
        true
    }

    fn mode(&self) -> SwitcherMode {
        match self.through {
            Through::Windows => SwitcherMode::Windows,
            Through::Apps if self.inside => SwitcherMode::AppWindows,
            Through::Apps => SwitcherMode::Apps,
        }
    }
}

impl State {
    /// Begins to switch, or goes on with it.
    pub(crate) fn switch(&mut self, which: Cycle, back: bool) {
        let step = Step::of(which, back);
        if self.wm.switch.is_some() {
            return self.step_switch(step);
        }
        let Some(held) = self.begin_held() else { return };
        let settings = &self.settings.switcher;
        let (through, popup) = match which {
            Cycle::AltTab => (settings.alt_tab, true),
            Cycle::SuperTab => (settings.super_tab, true),
            Cycle::OfApp => (Through::Apps, true),
            _ => (Through::Windows, false),
        };
        let own = if through == Through::Apps { Reach::All } else { Reach::Current };
        let all = settings.workspace.unwrap_or(own) == Reach::All;
        let layout = self.desktop.layout();
        let focus = layout.focus().map(|id| self.head(id));
        let of_app = focus.map(|id| self.app_of(id));
        let takes = |id: WindowId| match which {
            // Of one that is minimized there is nothing to put a frame round.
            Cycle::Windows => layout.is_visible(id),
            Cycle::WindowsOfApp => layout.is_visible(id) && Some(self.app_of(id)) == of_app,
            _ => all || self.is_on_a_shown_workspace(id),
        };
        let Some(mut choice) = Choice::new(through, self.groups(through, takes)) else { return };
        // From an empty workspace the first key goes back to the window used last.
        if which == Cycle::OfApp || back || Some(choice.selected()) == focus {
            choice.go(step);
        }
        self.wm.switch = Some(Switch { choice, popup, held, timer: None, frame: None, room: None });
        // An app that hears nothing but the modifier would open its menu with it.
        self.refresh_focus();
        self.show_switch();
    }

    /// The windows to switch between. A dialog is one with the window it belongs to.
    pub(super) fn groups(&self, through: Through, takes: impl Fn(WindowId) -> bool) -> Vec<Vec<WindowId>> {
        let mut groups: Vec<(Of, Vec<WindowId>)> = Vec::new();
        let all: Vec<_> = self.desktop.layout().windows().map(|window| self.head(window.id)).collect();
        for id in all.into_iter().rev() {
            if groups.iter().any(|(_, windows)| windows.contains(&id)) || !takes(id) {
                continue;
            }
            let app = self.app_of(id);
            match groups.iter_mut().find(|(other, _)| through == Through::Apps && *other == app) {
                Some((_, windows)) => windows.push(id),
                None => groups.push((app, vec![id])),
            }
        }
        groups.into_iter().map(|(_, windows)| windows).collect()
    }

    fn app_of(&self, id: WindowId) -> Of {
        let app = self.xdg.info(id).app_id;
        if !app.is_empty() {
            return Of::Id(app);
        }
        let client = self.xdg.surface(id).and_then(Resource::client);
        client.map_or(Of::Window(id), |client| Of::Client(client.id()))
    }

    /// The window that a dialog, or a dialog of that, belongs to.
    fn head(&self, mut id: WindowId) -> WindowId {
        let layout = self.desktop.layout();
        while let Some(parent) = layout.window(id).and_then(|window| layout.window(window.parent?)) {
            if !parent.standing.is_listed() {
                break;
            }
            id = parent.id;
        }
        id
    }

    fn is_on_a_shown_workspace(&self, id: WindowId) -> bool {
        let layout = self.desktop.layout();
        let active = self.window_output(id).and_then(|output| layout.active_workspace(output));
        layout.window(id).is_some_and(|window| Some(window.workspace) == active)
    }

    /// Whether keys go to a switch, and to nobody else.
    pub(crate) fn is_switching(&self) -> bool {
        self.wm.switch.is_some()
    }

    /// A key goes down. False when there is no switch it could be for.
    pub(super) fn key_switches(&mut self, key: u32) -> bool {
        let Some(switch) = &self.wm.switch else { return false };
        if switch.room.is_some() {
            return self.key_offers(key);
        }
        let kin: &[_] = if switch.popup {
            &[Cycle::AltTab, Cycle::SuperTab, Cycle::OfApp]
        } else {
            // Escape is a key of these.
            &[Cycle::Windows, Cycle::WindowsOfApp]
        };
        let shift = self.held_modifiers().shift;
        let bound = self.bound_action(key).and_then(|action| match action {
            Action::Switch { which, back } if kin.contains(&which) => Some(Step::of(which, back)),
            _ => None,
        });
        let step = bound.or_else(|| match key {
            ESCAPE => Some(Step::Cancel),
            TAB => Some(Step::Next { back: shift }),
            ABOVE_TAB => Some(Step::Window { back: shift }),
            LEFT | RIGHT => Some(self.beside(key)),
            DOWN => Some(Step::Into),
            UP => Some(Step::OutOf),
            SPACE | ENTER | KEYPAD_ENTER => Some(Step::Go),
            F4 => Some(Step::Close),
            _ => match self.letter(key) {
                Some('w') => Some(Step::Close),
                Some('q') => Some(Step::Quit),
                _ => None,
            },
        });
        let Some(step) = step else {
            // What holds the switch open is not held for a key like those of the volume.
            let without = Modifiers { shift, ..Modifiers::default() };
            if !self.key_is_bound(key) {
                self.key_is_bound_with(key, without);
            }
            return true;
        };
        self.do_step(key, step);
        true
    }

    /// The arrows go the way they point, also where the first one is at the right.
    pub(super) fn beside(&self, key: u32) -> Step {
        Step::Beside { back: (key == LEFT) != self.shell.is_rtl }
    }

    pub(super) fn do_step(&mut self, key: u32, step: Step) {
        self.step_switch(step);
        if step.repeats() {
            self.repeat_key(key, move |state| state.step_switch(step));
        }
    }

    fn step_switch(&mut self, step: Step) {
        let Some(switch) = &mut self.wm.switch else { return };
        match step {
            Step::Cancel => {
                self.cancel_switch(Reason::Key);
                return;
            }
            Step::Go => return self.finish_switch(),
            Step::Close if !switch.choice.is_at_window() => return,
            Step::Close => {
                let selected = switch.choice.selected();
                self.close_window(selected);
            }
            Step::Quit => {
                let windows = switch.choice.groups[switch.choice.group].clone();
                windows.into_iter().for_each(|window| self.close_window(window));
            }
            _ => switch.choice.go(step),
        }
        self.show_switch();
    }

    /// Shows where a switch is now.
    pub(super) fn show_switch(&mut self) {
        let Some(switch) = &mut self.wm.switch else { return };
        let (before, wait) = (switch.timer.take(), !switch.held.is_by_keys() && switch.room.is_none());
        if let Some(timer) = before {
            self.cancel(timer);
        }
        if wait {
            let timer = self.after(NOTHING_HELD, Self::let_go_of_held);
            self.wm.switch.iter_mut().for_each(|switch| switch.timer = Some(timer));
        }
        let Some(Switch { choice, popup, .. }) = &self.wm.switch else { return };
        if *popup {
            let windows = choice.groups.iter().flatten().flat_map(|id| id.raw().to_ne_bytes()).collect::<Vec<_>>();
            let counts = choice.groups.iter().flat_map(|group| (group.len() as u32).to_ne_bytes()).collect::<Vec<_>>();
            for to in self.shell_desktops() {
                to.switcher(choice.selected().raw(), windows.clone(), counts.clone(), choice.mode());
            }
            self.show_switcher(NAME);
        } else {
            self.frame_switch();
        }
    }

    /// Shows the selected window over all others, with a frame.
    fn frame_switch(&mut self) {
        self.drop_switch_frame();
        let Some(id) = self.wm.switch.as_ref().map(|switch| switch.choice.selected()) else { return };
        let layout = self.desktop.layout();
        let output = self.window_output(id).and_then(|output| Some((self.outputs.rect(output)?, output)));
        let Some((window, (output, on))) = layout.window(id).zip(output) else { return };
        let Some(space) = layout.active_workspace(on).and_then(|on| self.desktop.windows_of(on)) else { return };
        let Some(node) = self.window_node(id) else { return };
        let rect = Rect { x: window.rect.x - output.x, y: window.rect.y - output.y, ..window.rect };
        let snap = self.scene.node(node).map(|node| node.snap).unwrap_or_default();
        let hairline = Some((accent::of(&self.settings.appearance), FRAME));
        let frame = self.scene.insert(space, Node { hairline, snap, ..Node::new(rect, Content::Same(node)) });
        self.wm.switch.iter_mut().for_each(|switch| switch.frame = frame);
        self.redraw_all();
    }

    fn drop_switch_frame(&mut self) {
        if let Some(frame) = self.wm.switch.as_mut().and_then(|switch| switch.frame.take()) {
            self.scene.remove(frame);
            self.redraw_all();
        }
    }

    /// The windows were stacked again, or have other places.
    pub(crate) fn follow_switch(&mut self) {
        self.follow_offer();
        if self.wm.switch.as_ref().is_some_and(|switch| switch.frame.is_some()) {
            self.frame_switch();
        }
    }

    /// A switch is over, also for a key that is still down.
    fn take_switch(&mut self) -> Option<Switch> {
        self.drop_switch_frame();
        let switch = self.wm.switch.take()?;
        if let Some(timer) = switch.timer {
            self.cancel(timer);
        }
        self.stop_key();
        Some(switch)
    }

    /// Goes to the selected window, and in it to the dialog that was used last.
    pub(super) fn finish_switch(&mut self) {
        let Some(switch) = self.take_switch() else { return };
        let selected = switch.choice.selected();
        if let Some(Room { on, tile, .. }) = switch.room {
            self.apply(Command::Put { window: selected, on, spot: Spot::Edge(tile) });
        }
        let family = self.desktop.layout().windows().filter(|window| self.head(window.id) == selected);
        let last = family.last().map_or(selected, |window| window.id);
        self.apply(Command::ActivateWindow(last));
        self.hide_switcher(NAME, Reason::Key);
        if switch.room.is_some() {
            self.offer_room(selected);
        }
    }

    /// Ends a switch where it began. False when there is none.
    pub(super) fn cancel_switch(&mut self, reason: Reason) -> bool {
        if self.take_switch().is_none() {
            return false;
        }
        self.hide_switcher(NAME, reason);
        self.refresh_focus();
        true
    }

    /// The pointer is at a window in the switcher.
    pub(crate) fn select_in_switch(&mut self, window: WindowId) {
        if self.wm.switch.as_mut().is_some_and(|switch| switch.popup && switch.choice.select(window)) {
            self.show_switch();
        }
    }

    /// A click on a window in the switcher. False when that is not what it was.
    pub(crate) fn switch_goes_to(&mut self, window: WindowId) -> bool {
        let is_there = self.wm.switch.as_mut().is_some_and(|switch| switch.choice.select(window));
        if is_there {
            self.finish_switch();
        }
        is_there
    }

    /// A window is gone.
    pub(super) fn switch_loses(&mut self, window: WindowId) {
        let Some(switch) = &mut self.wm.switch else { return };
        if !switch.choice.lose(window) {
            self.cancel_switch(Reason::Desktop);
        } else {
            self.show_switch();
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "a test ends at the first thing that is wrong")]
mod tests {
    use super::*;

    fn id(number: u32) -> WindowId {
        WindowId::new(number).unwrap()
    }

    fn choice(through: Through, groups: &[&[u32]]) -> Choice {
        let groups = groups.iter().map(|windows| windows.iter().map(|number| id(*number)).collect()).collect();
        Choice::new(through, groups).unwrap()
    }

    /// Where it is after each of these.
    fn walk(choice: &mut Choice, steps: &[Step]) -> Vec<(u32, bool)> {
        let at = |step: &Step| {
            choice.go(*step);
            (choice.selected().raw(), choice.inside)
        };
        steps.iter().map(at).collect()
    }

    const NEXT: Step = Step::Next { back: false };
    const BACK: Step = Step::Next { back: true };
    const WINDOW: Step = Step::Window { back: false };
    const RIGHT: Step = Step::Beside { back: false };

    #[test]
    fn it_goes_round_the_apps_and_the_windows_of_one() {
        let mut apps = choice(Through::Apps, &[&[1, 2, 3], &[4], &[5, 6]]);
        assert_eq!(walk(&mut apps, &[NEXT, NEXT, NEXT, BACK]), [(4, false), (5, false), (1, false), (5, false)]);
        assert_eq!(walk(&mut apps, &[WINDOW, WINDOW, WINDOW]), [(6, true), (5, true), (6, true)]);
        assert_eq!(walk(&mut apps, &[NEXT, Step::Window { back: true }]), [(1, false), (3, true)]);
        assert_eq!(
            walk(&mut apps, &[RIGHT, RIGHT, Step::OutOf, RIGHT]),
            [(1, true), (2, true), (1, false), (4, false)]
        );
        assert_eq!(walk(&mut apps, &[Step::Into, WINDOW]), [(4, false), (4, false)], "it has one window");
        let mut windows = choice(Through::Windows, &[&[1], &[2], &[3]]);
        assert_eq!(walk(&mut windows, &[WINDOW, NEXT, Step::Into]), [(2, false), (3, false), (3, false)]);
    }

    #[test]
    fn it_stays_where_it_is_when_a_window_goes() {
        let mut apps = choice(Through::Apps, &[&[1], &[2, 3], &[4]]);
        walk(&mut apps, &[NEXT, WINDOW]);
        assert!(apps.lose(id(1)));
        assert_eq!((apps.selected(), apps.group, apps.inside), (id(3), 0, true));
        assert!(apps.lose(id(3)));
        assert_eq!((apps.selected(), apps.inside), (id(2), false), "the other one of the app");
        assert!(apps.lose(id(2)));
        assert_eq!(apps.selected(), id(4), "the app that was the next one");
        assert!(!apps.lose(id(4)));
    }
}
