//! What helps with other eyes and hands: zoom, a flash in place of a sound, and what a screen reader hears of the keys.
//! Sticky, slow and bounce keys are in [`input`](crate::input), before anything else hears of a key. Must never know how
//! any of it looks in the shell, which hears of it by events of the shell's protocol.

pub mod keys;
mod zoom;

use std::time::Duration;

use dwerg_anim::Time;
use dwerg_layout::{OutputId, Point, Rect};
use dwerg_protocol::server::{
    dwerg_desktop_v1::{DwergDesktopV1, FieldState, KeyFeedback as Kind, KeyFeedbackWay as Way},
    dwerg_input_method_v1::Purpose,
};
use dwerg_scene::{Color, Content, Node, NodeId};
use dwerg_settings::{KeyFeedback, Settings};
use smithay::reexports::wayland_server::Resource as _;

use crate::{State, TimerId, desktop::Layer, surface::root_of};

/// How long the displays light up.
const FLASH: Duration = Duration::from_millis(100);

/// The least time from one flash to the next. More than three in a second can set off a seizure.
const APART: Duration = Duration::from_millis(400);

/// How much of a flash is white.
const LIGHT: Color = Color { r: 1., g: 1., b: 1., a: 0.4 };

/// What the shell knows of the text field in use: the output its caret is on, how it came to have the focus, and what it is
/// for.
type Field = (Option<OutputId>, FieldState, Purpose);

#[derive(Default)]
pub(crate) struct A11y {
    zoom: zoom::Zoom,
    keys: keys::Watchers,
    /// What lights up now, and what ends that.
    flash: Option<(Vec<NodeId>, TimerId)>,
    flashed: Option<Time>,
    /// The last press was a finger's.
    by_touch: bool,
    /// A finger was put on the search entry of the overview, which has had the focus since.
    search_touched: bool,
    field: Option<Field>,
}

impl State {
    /// The settings are others.
    pub(crate) fn a11y_changed(&mut self, before: &Settings) {
        let (before, now) = (&before.accessibility, self.settings.accessibility.clone());
        if before.zoom != now.zoom || before.zoom_factor != now.zoom_factor || before.zoom_follow != now.zoom_follow {
            self.zoom_is_set(before.zoom != now.zoom);
        }
    }

    /// Something became of a key that the user has to know of. A key that counts at last is one at every press, which is no
    /// reason for a flash.
    pub(crate) fn key_feedback(&mut self, kind: Kind) {
        let way = match self.settings.accessibility.key_feedback {
            KeyFeedback::None => return,
            KeyFeedback::Sound => Way::Sound,
            KeyFeedback::Flash => Way::Flash,
        };
        if way == Way::Flash && kind != Kind::Accepted {
            self.flash();
        }
        self.shell_desktops().filter(|to| to.version() >= 11).for_each(|to| to.key_feedback(kind, way));
    }

    pub(crate) fn flash(&mut self) {
        let now = self.now();
        if self.a11y.flashed.is_some_and(|flashed| now - flashed < APART) {
            return;
        }
        self.flash_ends();
        let mut nodes = Vec::new();
        for output in self.outputs.ids() {
            let Some((rect, layer)) = self.outputs.rect(output).zip(self.desktop.layer(output, Layer::Osd)) else {
                continue;
            };
            let rect = Rect::new(0., 0., rect.width, rect.height);
            nodes.extend(self.scene.insert(layer, Node::new(rect, Content::Color(LIGHT.into()))));
        }
        let timer = self.after(FLASH, Self::flash_ends);
        (self.a11y.flash, self.a11y.flashed) = (Some((nodes, timer)), Some(now));
        self.redraw_all();
    }

    fn flash_ends(&mut self) {
        if let Some((nodes, timer)) = self.a11y.flash.take() {
            self.cancel(timer);
            nodes.into_iter().for_each(|node| self.scene.remove(node));
            self.redraw_all();
        }
    }

    /// The user's last press was a finger's at this place, or it was not a finger's.
    pub(crate) fn pressed_by_touch(&mut self, at: Option<Point>) {
        self.a11y.by_touch = at.is_some();
        let on = at.and_then(|at| self.under(self.below_finger(at))).map(|(surface, _)| root_of(&surface));
        // The keyboard is there for the entry.
        if !on.as_ref().is_some_and(|on| self.is_input_panel(on)) {
            self.a11y.search_touched = on.is_some_and(|on| self.is_search(&on));
        }
    }

    /// The focus went to another text field or to none, or an app says again that its field has it, which toolkits do when
    /// it is pressed.
    pub(crate) fn tell_field(&mut self, again: bool) {
        let (there, purpose) = self.field();
        // GPUI advertises every entry as normal, even the shell's masked entries.
        let purpose = if there && self.private_dialog_field() { Purpose::Password } else { purpose };
        // The entry of the overview has the focus whenever that opens, which is no wish to type.
        let searches = self.keyboard_focus().is_some_and(|focus| self.is_search(&focus));
        self.a11y.search_touched &= searches;
        let state = match (there, self.a11y.by_touch && (!searches || self.a11y.search_touched)) {
            (false, _) => FieldState::None,
            (true, false) => FieldState::Focused,
            (true, true) => FieldState::Touched,
        };
        let field = self.text_field().map(|field| match field.caret {
            Some(caret) => self.output_at(Point::new(caret.x, caret.y)),
            None => self.output_with_keys(),
        });
        // One that keeps the focus was not touched for that.
        let same = |known: &Field| known.1 != FieldState::None && state != FieldState::None && known.2 == purpose;
        if !again && self.a11y.field.as_ref().is_some_and(same) {
            return;
        }
        let now = (field.flatten(), state, purpose);
        if self.a11y.field != Some(now) || again && state == FieldState::Touched {
            self.a11y.field = Some(now);
            self.shell_desktops().for_each(|to| self.send_field(to));
        }
    }

    fn send_field(&self, to: &DwergDesktopV1) {
        if to.version() >= 11
            && let Some((output, state, purpose)) = self.a11y.field
        {
            to.text_field(state, output.map_or(0, OutputId::raw), purpose);
        }
    }

    /// All that a shell has to know that has just come. The zoom comes with each output.
    pub(crate) fn send_a11y(&self, to: &DwergDesktopV1) {
        self.send_field(to);
        self.send_sticky_keys(to);
    }
}
