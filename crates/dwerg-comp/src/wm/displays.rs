//! Which displays are used, by the key that goes through the ways there are. What is chosen is in force until the settings
//! say something else of displays, or the session ends.

use std::time::Duration;

use dwerg_protocol::server::{dwerg_desktop_v1::Arrangement, dwerg_surface_v1::Reason};
use dwerg_settings::{Display, Use};

use super::held::Held;
use crate::{State, TimerId, backend::Offer};

/// The surface of the shell that shows them.
pub(crate) const NAME: &str = "displays";

const ESCAPE: u32 = 1;
const ENTER: u32 = 28;
const KEYPAD_ENTER: u32 = 96;
const UP: u32 = 103;
const LEFT: u32 = 105;
const RIGHT: u32 = 106;
const DOWN: u32 = 108;

/// All of them, in the order that the keys go through.
const WAYS: [Arrangement; 4] = [Arrangement::Mirror, Arrangement::Join, Arrangement::Others, Arrangement::Main];

/// A key that nothing is held with has no later moment, so what is selected is taken this long after the last press. As
/// GNOME has it.
const WAITS: Duration = Duration::from_millis(1500);

/// The user goes through the ways to use the displays.
#[derive(Debug)]
pub(crate) struct Choice {
    pub held: Held,
    /// The one that is selected, by its place in [`WAYS`].
    at: usize,
    ends: Option<TimerId>,
}

/// What there is to arrange: the monitors, what is said of each, and which of them is the main one.
struct Desk {
    said: Vec<Display>,
    main: usize,
    builtin: bool,
}

impl Desk {
    /// With less than two displays there is nothing to choose.
    fn new(offers: &[Offer], said: Vec<Display>) -> Option<Self> {
        let panel = offers.iter().position(|offer| offer.builtin);
        let main = panel.or_else(|| said.iter().position(|said| said.primary == Some(true))).unwrap_or_default();
        (said.len() > 1).then_some(Self { said, main, builtin: panel.is_some() })
    }

    /// How the displays are used now, unless it is none of the ways.
    fn way(&self) -> Option<Arrangement> {
        let of = |said: &Display| said.r#use.unwrap_or(Use::Extend);
        let is = |way: &Arrangement| self.arranged(*way).iter().map(of).eq(self.said.iter().map(of));
        WAYS.into_iter().find(is)
    }

    /// What is said of each display then. Only its use is another one.
    fn arranged(&self, way: Arrangement) -> Vec<Display> {
        // The primary one is what the others show, also when that is not the panel.
        let shown = self.said.iter().position(|said| said.primary == Some(true)).unwrap_or(self.main);
        let to = |at: usize| match way {
            Arrangement::Mirror if at != shown => Use::Mirror,
            Arrangement::Others if at == self.main => Use::Off,
            Arrangement::Main if at != self.main => Use::Off,
            _ => Use::Extend,
        };
        self.said.iter().enumerate().map(|(at, said)| Display { r#use: Some(to(at)), ..said.clone() }).collect()
    }
}

impl State {
    /// The displays there are to arrange. A panel behind its lid is none.
    fn desk(&self) -> Option<Desk> {
        let mut offers = self.offers();
        offers.retain(|(offer, _)| !(offer.builtin && self.lid.is_closed()));
        let said = self.records_for(&offers);
        Desk::new(&offers.into_iter().map(|(offer, _)| offer).collect::<Vec<_>>(), said)
    }

    /// The key that chooses was pressed, for the first time or once more.
    pub(crate) fn choose_displays(&mut self) {
        if self.wm.displays.is_none() {
            let Some(desk) = self.desk() else { return };
            let Some(held) = self.begin_held() else { return };
            // What is none of them comes before the first.
            let now = desk.way().and_then(|now| WAYS.iter().position(|way| *way == now));
            self.wm.displays = Some(Choice { held, at: now.unwrap_or(WAYS.len() - 1), ends: None });
        }
        self.select_displays(1);
    }

    fn select_displays(&mut self, by: usize) {
        let Some(desk) = self.desk() else {
            self.cancel_displays(Reason::Desktop);
            return;
        };
        let Some(choice) = &mut self.wm.displays else { return };
        choice.at = (choice.at + by) % WAYS.len();
        let (at, is_by_keys, before) = (choice.at, choice.held.is_by_keys(), choice.ends.take());
        before.into_iter().for_each(|timer| self.cancel(timer));
        if !is_by_keys {
            let ends = self.after(WAITS, Self::finish_displays);
            self.wm.displays.iter_mut().for_each(|choice| choice.ends = Some(ends));
        }
        let others = desk.said.len() as u32 - 1;
        for to in self.shell_models() {
            to.displays_selected(WAYS[at], desk.builtin.into(), others);
        }
        self.show_switcher(NAME);
    }

    /// Whether a key that goes down is for what is gone through.
    pub(crate) fn key_arranges(&mut self, key: u32) -> bool {
        let Some(choice) = &self.wm.displays else { return false };
        match key {
            UP | DOWN => {}
            ESCAPE => _ = self.cancel_displays(Reason::Key),
            // While something is held, that says when.
            ENTER | KEYPAD_ENTER if !choice.held.is_by_keys() => self.finish_displays(),
            LEFT | RIGHT if (key == RIGHT) == self.shell.is_rtl => self.select_displays(WAYS.len() - 1),
            LEFT | RIGHT => self.select_displays(1),
            _ => return false,
        }
        true
    }

    fn take_displays(&mut self, reason: Reason) -> Option<Choice> {
        let mut choice = self.wm.displays.take()?;
        choice.ends.take().into_iter().for_each(|timer| self.cancel(timer));
        self.hide_switcher(NAME, reason);
        Some(choice)
    }

    /// The displays are used in the way that is selected.
    pub(crate) fn finish_displays(&mut self) {
        if let Some(choice) = self.take_displays(Reason::Key) {
            self.use_displays(WAYS[choice.at]);
        }
    }

    /// The choice is over, and the displays stay as they are. False when there is none.
    pub(crate) fn cancel_displays(&mut self, reason: Reason) -> bool {
        self.take_displays(reason).is_some()
    }

    /// The shell has the user's choice.
    pub(crate) fn set_displays(&mut self, way: Arrangement) {
        self.cancel_displays(Reason::Desktop);
        self.use_displays(way);
    }

    fn use_displays(&mut self, way: Arrangement) {
        let Some(desk) = self.desk() else { return };
        self.try_displays(desk.arranged(way), false, move |_, result| {
            if let Err(why) = result {
                tracing::warn!(?way, %why, "the displays stay as they are");
            }
        });
    }
}
