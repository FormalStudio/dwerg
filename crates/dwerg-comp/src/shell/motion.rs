//! How the shell's surfaces come and go: what opens them, what an opening waits for, and how it moves. The measures are
//! GNOME's (`docs/research/gnome`).

use std::time::Duration;

use dwerg_anim::{Curve, Motion, Style, Time};
use dwerg_layout::{OutputId, Point, Rect, WindowId, WorkspaceId};
use dwerg_protocol::server::{
    dwerg_desktop_v1::WindowAction,
    dwerg_shell_v1::Role,
    dwerg_surface_v1::{self, DwergSurfaceV1, Placement, Reason},
};
use dwerg_scene::{Color, Content, Node, NodeId, Value};
use dwerg_settings::Appears;
use smithay::{
    reexports::wayland_server::{Resource, protocol::wl_surface::WlSurface},
    utils::SERIAL_COUNTER,
};

use super::{
    RoleSurface, marks, opens,
    place::{self, Spot},
};
use crate::{
    State, TimerId,
    desktop::{Hand, Layer},
    strip::choice,
    wm::displays,
};

/// How long the OSD of a key waits for the picture that answers it.
const OSD_WAITS: Duration = Duration::from_millis(100);
/// How long after its key the switcher appears at the soonest.
const SWITCHER_WAITS: Duration = Duration::from_millis(150);
/// How long the shell can take to make a surface that a key asked for.
const WANTED_FOR: Duration = Duration::from_secs(1);

/// A surface is to open, and something is not there yet: its first picture, the answer to an update, or the time.
pub(super) struct Opening {
    reason: Reason,
    timer: Option<TimerId>,
}

/// The name of the popup that is the menu of a window.
const WINDOW_MENU: &str = "window-menu";
/// The name of the popup that is the menu of the desktop.
const DESKTOP_MENU: &str = "desktop-menu";

/// A name a key asked for before there was a surface of it.
#[derive(Clone)]
pub(super) struct Wanted {
    pub name: String,
    pub reason: Reason,
    since: Time,
    /// Where on the desktop it is to open, when it opens at a point.
    at: Option<Point>,
}

/// What a surface looks like before it opens and after it closed, and how it gets from there.
struct Entrance {
    fade: Style,
    travel: Style,
    /// Of its size.
    scale: f64,
    /// How far up it is.
    up: f64,
    /// The point it grows from, as a share of its rectangle.
    origin: Point,
}

impl Entrance {
    fn of(s: &RoleSurface, rect: Rect, opening: bool) -> Self {
        let style = |ms| Style::new(ms, Curve::EaseOutQuad);
        let plain = |ms| Self { fade: style(ms), travel: style(ms), scale: 1., up: 0., origin: Point::new(0.5, 0.5) };
        let share = |x: f64| ((x - rect.x) / rect.width.max(1.)).clamp(0., 1.);
        match (s.role, s.spot) {
            (Role::Popup, _) if s.name == "game" => plain(0),
            (Role::Osd, _) if s.is_input() => plain(0),
            (Role::Osd, _) if s.is_moment() => Self { scale: 0.96, origin: Point::new(0.5, 1.), ..plain(0) },
            (Role::Popup, _) if s.placement == Placement::Caret => plain(0),
            (Role::Popup, Some(Spot::Under(anchor))) => {
                // Over a bar at the bottom it comes up out of that.
                let (up, y) = if anchor.y > rect.y { (-6., 1.) } else { (6., 0.) };
                Self { scale: 0.96, up, origin: Point::new(share(anchor.x + anchor.width / 2.), y), ..plain(150) }
            }
            // A key opens it as well, and under a still pointer its rows may not move.
            (Role::Popup, Some(Spot::At(_))) => plain(150),
            (Role::Popup, _) => Self { scale: 0.96, ..plain(150) },
            (Role::Banner, _) => {
                let travel = Style::new(200, Curve::EaseOutBack);
                Self { travel, scale: 0.9, up: place::out_of_sight(rect, s.spot), ..plain(200) }
            }
            (Role::Switcher, _) if opening => plain(0),
            (Role::WindowDialog, _) if opening => {
                Self { travel: Style::new(150, Curve::EaseOutBack), scale: 0.8, ..plain(150) }
            }
            _ => plain(100),
        }
    }
}

/// The two pictures of a menu changing into another share one moving outline. Sample the
/// current outline on interruption, including when a button is crossed during the first opening.
#[derive(Clone, Copy)]
struct Transfer {
    from: Rect,
    to: Rect,
}

impl Transfer {
    fn between(old: &Node, new: &Node, now: Time) -> Option<Self> {
        let at = |v: &Value| match v {
            Value::Own(motion) => motion.sample(now).value,
            _ => v.at_rest(),
        };
        let t = &old.transform;
        let r = old.rect.at_rest();
        let width = r.width * at(&t.scale) * at(&t.stretch.0);
        let height = r.height * at(&t.scale) * at(&t.stretch.1);
        let x = r.x + at(&t.x) + t.origin.x * (r.width - width);
        let y = r.y + at(&t.y) + t.origin.y * (r.height - height);
        let to = new.rect.at_rest();
        (width > 0. && height > 0. && to.width > 0. && to.height > 0.)
            .then_some(Self { from: Rect::new(x, y, width, height), to })
    }

    fn animate(self, node: &mut Node, now: Time, open: bool) -> Time {
        let style = Style::new(150, Curve::EaseOutQuad);
        let travel = |from, to| {
            let mut motion = Motion::at(from);
            motion.to(now, to, style);
            Value::Own(motion)
        };
        let r = node.rect.at_rest();
        let Self { from, to } = self;
        let t = &mut node.transform;
        t.origin = Point::default();
        t.scale = 1.0.into();
        t.x = travel(from.x - r.x, to.x - r.x);
        t.y = travel(from.y - r.y, to.y - r.y);
        t.stretch =
            (travel(from.width / r.width, to.width / r.width), travel(from.height / r.height, to.height / r.height));
        let opacity = match &node.opacity {
            Value::Own(motion) if node.visible => motion.sample(now).value,
            _ => 0.,
        };
        node.opacity = travel(opacity, open.into());
        node.visible = true;
        now + style.duration
    }
}

/// The first moment from `now` on at which something that comes to rest is at rest.
pub(crate) fn rests_at(now: Time, rests: impl Fn(Time) -> bool) -> Time {
    let after = |ms: u64| now + Duration::from_millis(ms);
    let (mut moving, mut resting) = (0_u64, 1_u64);
    if rests(now) {
        return now;
    }
    // A track of the shell can take as many milliseconds as fit into 32 bits, and a spring somewhat longer.
    while resting < 1 << 34 && !rests(after(resting)) {
        (moving, resting) = (resting, 2 * resting);
    }
    while resting - moving > 1 {
        let middle = moving.midpoint(resting);
        if rests(after(middle)) { resting = middle } else { moving = middle }
    }
    after(resting)
}

impl State {
    /// The output a surface opens on: after a key the focused window's, else the pointer's.
    pub(crate) fn output_for(&self, reason: Reason) -> Option<OutputId> {
        let focused = self.desktop.layout().focus().filter(|_| reason == Reason::Key);
        focused.and_then(|window| self.window_output(window)).or_else(|| self.output_in_use())
    }

    /// The output that keys for windows and workspaces are for, which need not have a window. The pointer may be on
    /// another one.
    pub(crate) fn output_with_keys(&self) -> Option<OutputId> {
        let layout = self.desktop.layout();
        let focused = layout.focus().and_then(|window| self.window_output(window));
        focused.or_else(|| layout.output_in_use()).or_else(|| self.output_in_use())
    }

    /// The layouts are shown where they are chosen for, and the windows in the room that they are offered for or where the
    /// settings say.
    pub(super) fn output_of_switcher(&self, i: usize) -> Option<OutputId> {
        if self.shell.surfaces[i].name == choice::NAME {
            return self.strips.choice.as_ref().map(|choice| choice.held.output).or_else(|| self.output_in_use());
        }
        if self.shell.surfaces[i].name == displays::NAME {
            return self.output_with_keys();
        }
        if let Some(room) = self.offered_room() {
            return self.output_at(room.center());
        }
        match self.settings.switcher.display {
            Appears::Primary => self.desktop.layout().primary_output(),
            Appears::Pointer => self.output_in_use(),
        }
    }

    /// The output a popup at the caret opens on, which is where the caret is, however it was asked for.
    fn output_of_caret(&self, i: usize) -> Option<OutputId> {
        let s = &self.shell.surfaces[i];
        let window = self.desktop.layout().focus().filter(|_| s.placement == Placement::Caret);
        window.and_then(|window| self.window_output(window))
    }

    /// What the dialogs of a name are drawn with, also while they close.
    pub(crate) fn dialog_nodes(&self, name: &str) -> Vec<NodeId> {
        self.shell.surfaces.iter().filter(|s| s.role == Role::Dialog && s.name == name).filter_map(|s| s.node).collect()
    }

    /// Opens or closes a surface now, or opens it with its first picture when it has none yet.
    pub(super) fn set_open(&mut self, i: usize, open: bool, reason: Reason) {
        self.open_with_transfer(i, open, reason, None);
    }

    fn open_with_transfer(&mut self, i: usize, open: bool, reason: Reason, transfer: Option<Transfer>) {
        self.forget_opening(i);
        let s = &mut self.shell.surfaces[i];
        if s.open == open || !opens(s.role) {
            return;
        }
        // Under a lock or a dialog it would have the keys of what is over it.
        if open && matches!(s.role, Role::Popup | Role::Switcher) && self.is_modal() {
            return;
        }
        // It was drawn before the shell heard of the lock.
        let s = &self.shell.surfaces[i];
        if open && s.role == Role::Osd && (s.update.is_some() || s.is_moment() || s.is_input()) && self.is_locked() {
            return;
        }
        let s = &mut self.shell.surfaces[i];
        if open && s.node.is_none() {
            s.opening = Some(Opening { reason, timer: None });
            return;
        }
        let transfer = if open { self.prepare(i, reason) } else { transfer };
        let is_locked = self.is_locked();
        let s = &mut self.shell.surfaces[i];
        s.open = open;
        s.over_lock |= open && is_locked && s.role == Role::Osd;
        let object = s.object.clone();
        if open {
            if self.shell.surfaces[i].name == "game" {
                self.game_opened(self.shell.surfaces[i].on);
            }
            #[cfg(feature = "test-control")]
            self.note_picture(i);
            self.start_typing(i);
            let s = &self.shell.surfaces[i];
            if s.role == Role::Popup {
                for desktop in self.shell_models().iter().filter(|d| d.version() >= 8) {
                    desktop.popup_on(s.on.raw());
                }
            }
            object.opened(reason);
            self.tell_visibility(i, true);
        } else {
            object.closed(reason);
            if self.shell.surfaces[i].name == "game" {
                self.game_closed();
            }
            let s = &self.shell.surfaces[i];
            if s.role == Role::Switcher && self.held_open() == Some(&*s.name) {
                self.end_held(reason);
            }
            let root = self.shell.surfaces[i].surface.clone();
            self.dismiss_popups_of(&root);
            self.stop_typing(i);
        }
        let rests = self.start_motion(i, open, transfer);
        if self.shell.surfaces[i].role == Role::Dialog {
            if open {
                self.empty_hands();
                // Lifted over the dialog, the button would close the overview below it.
                self.overview_press_cancelled(|hand| hand != Hand::Touchpad);
                self.forget_picker();
            }
            self.dim();
        }
        if let Some(window) = self.shell.surfaces[i].window() {
            self.darken(window, 150);
        }
        if rests <= self.now() {
            self.settle(&object);
        } else {
            let timer = self.at(rests, move |state| state.settle(&object));
            self.shell.surfaces[i].motion = Some(timer);
        }
        self.refresh_focus();
        self.redraw_all();
    }

    /// Makes room for a surface that opens, and finds its place.
    fn prepare(&mut self, i: usize, reason: Reason) -> Option<Transfer> {
        let role = self.shell.surfaces[i].role;
        let of_point = self.shell.surfaces[i].at.and_then(|at| self.output_at(at));
        let to = match role {
            Role::Popup if self.shell.surfaces[i].name == "game" => {
                self.game_in_front().and_then(|id| self.window_output(id))
            }
            Role::Switcher => self.output_of_switcher(i),
            Role::WindowDialog => self.output_of_dialog(i),
            _ => self.shell.surfaces[i]
                .caller()
                .filter(|id| self.desktop.layout().is_visible(*id))
                .and_then(|id| self.window_output(id))
                .or(of_point)
                .or_else(|| self.output_of_caret(i))
                .or_else(|| Some(self.output_with_bar(i, self.output_for(reason)?))),
        };
        let s = &self.shell.surfaces[i];
        if let Some(output) = to.filter(|output| s.fixed.is_none() && s.on != *output) {
            // What is left of a motion on the other output is not carried over.
            if let Some(timer) = self.shell.surfaces[i].motion.take() {
                self.cancel(timer);
            }
            self.move_to(i, output);
        }
        self.shell.surfaces[i].spot = self.spot(i);
        self.place_again(i);
        if !matches!(role, Role::Popup | Role::Dialog) {
            return None;
        }
        let why = if role == Role::Popup { Reason::Replaced } else { Reason::Desktop };
        self.replace_popup(Some(i), why)
    }

    fn menu_transfer(&self, old: usize, new: usize) -> Option<Transfer> {
        let (old, new) = (&self.shell.surfaces[old], &self.shell.surfaces[new]);
        let under = |s: &RoleSurface| s.role == Role::Popup && matches!(s.spot, Some(Spot::Under(_)));
        if self.settings.motion.reduced || old.on != new.on || !under(old) || !under(new) {
            return None;
        }
        Transfer::between(self.scene.node(old.node?)?, self.scene.node(new.node?)?, self.now())
    }

    /// Closes the popup that is open or about to open, and leaves out one.
    pub(super) fn close_popups(&mut self, but: Option<usize>, reason: Reason) {
        self.replace_popup(but, reason);
    }

    fn replace_popup(&mut self, but: Option<usize>, reason: Reason) -> Option<Transfer> {
        let mut transfer = None;
        for i in (0..self.shell.surfaces.len()).filter(|i| Some(*i) != but) {
            let previous = &self.shell.surfaces[i];
            if previous.role == Role::Popup {
                let change = but.filter(|_| previous.open).and_then(|next| self.menu_transfer(i, next));
                transfer = transfer.or(change.map(|motion| (i, motion)));
                self.open_with_transfer(i, false, reason, change);
            }
        }
        // The first menu may still be fading out when a third is reached. Keep
        // every outgoing picture on the same outline without sending Closed twice.
        if let (Some(next), Some((source, change))) = (but, transfer) {
            for i in 0..self.shell.surfaces.len() {
                let s = &self.shell.surfaces[i];
                if i == source || i == next || s.open || s.motion.is_none() || self.menu_transfer(i, next).is_none() {
                    continue;
                }
                let Some(node) = s.node.and_then(|id| self.scene.node(id)) else { continue };
                if !node.visible || node.transform.origin != Point::default() {
                    continue;
                }
                let object = s.object.clone();
                let end = self.start_motion(i, false, Some(change));
                let timer = self.at(end, move |state| state.settle(&object));
                self.shell.surfaces[i].motion = Some(timer);
            }
        }
        transfer.map(|(_, motion)| motion)
    }

    /// Sets the values of a surface moving in or out, and says when they are there.
    fn start_motion(&mut self, i: usize, open: bool, transfer: Option<Transfer>) -> Time {
        let now = self.now();
        let s = &mut self.shell.surfaces[i];
        let before = s.motion.take();
        let Some(id) = s.node else { return now };
        let rect = self.scene.node(id).map(|node| node.rect.at_rest()).unwrap_or_default();
        let anchored = s.role == Role::Popup && matches!(s.spot, Some(Spot::Under(_)));
        let Entrance { fade, travel, scale, up, origin } = Entrance::of(s, rect, open);
        let still = self.settings.motion.reduced;
        let moment = s.is_moment();
        let (scale, up) = if still { (1., 0.) } else { (scale, up) };
        if let Some(timer) = before {
            self.cancel(timer);
        }
        if open {
            self.scene.restack(id, None);
        }
        let Some(node) = self.scene.node_mut(id) else { return now };
        if let Some(transfer) = transfer {
            return transfer.animate(node, now, open);
        }
        // Escape or a new click can interrupt a transfer with no replacement. Keep the
        // sampled outline, but finish at this menu's own size, including a same-edge resize.
        if anchored
            && !still
            && before.is_some()
            && node.transform.origin == Point::default()
            && let Some(remaining) = Transfer::between(node, node, now)
        {
            return remaining.animate(node, now, open);
        }
        if anchored {
            node.transform.x = 0.0.into();
            node.transform.stretch = (1.0.into(), 1.0.into());
        }
        node.visible = true;
        node.transform.origin = origin;
        let ends = [(0., 1.), (scale, 1.), (-up, 0.)];
        let values = [&mut node.opacity, &mut node.transform.scale, &mut node.transform.y];
        let mut motions = [Motion::default(); 3];
        for (k, (value, (closed, opened))) in values.into_iter().zip(ends).enumerate() {
            let (from, to) = if open { (closed, opened) } else { (opened, closed) };
            let mut motion = match value {
                Value::Own(motion) if before.is_some() => *motion,
                _ => Motion::at(from),
            };
            if moment && !still {
                motion.pull(now, to, if open { dwerg_anim::Spring::OPEN } else { dwerg_anim::Spring::CLOSE });
            } else {
                motion.to(now, to, if k == 0 { fade } else { travel });
            }
            *value = Value::Own(motion);
            motions[k] = motion;
        }
        rests_at(now, |time| motions.iter().all(|motion| motion.is_settled(time)))
    }

    /// The motion of a surface is over.
    pub(super) fn settle(&mut self, object: &DwergSurfaceV1) {
        let Some(i) = self.shell.surfaces.iter().position(|s| s.object == *object) else { return };
        let s = &mut self.shell.surfaces[i];
        s.motion = None;
        if s.open {
            s.object.settled(dwerg_surface_v1::State::Open);
            self.tell_position(i);
            return self.refresh_pointer();
        }
        s.spot = None;
        s.object.settled(dwerg_surface_v1::State::Closed);
        if let Some(node) = s.node.and_then(|node| self.scene.node_mut(node)) {
            node.visible = false;
            if s.role == Role::Popup {
                node.transform.x = 0.0.into();
                node.transform.stretch = (1.0.into(), 1.0.into());
            }
        }
        self.tell_visibility(i, false);
        self.follow(i);
        self.redraw_all();
    }

    /// Darkens every output behind an open dialog.
    pub(crate) fn dim(&mut self) {
        let dialogs =
            self.shell.surfaces.iter().filter(|s| s.role == Role::Dialog && s.open && !marks(s, &self.outputs));
        let to = if dialogs.count() > 0 { 0.5 } else { 0. };
        let (now, style) = (self.now(), Style::new(100, Curve::EaseOutQuad));
        for output in self.outputs.ids() {
            let (Some(layer), Some(size)) = (self.desktop.layer(output, Layer::Dialog), self.outputs.rect(output))
            else {
                continue;
            };
            let known = self.shell.dims.get(&output).copied();
            if known.is_none() && to == 0. {
                continue;
            }
            let id = known.or_else(|| {
                let black = Content::Color(Color { a: 1., ..Color::default() }.into());
                let rect = Rect::new(0., 0., size.width, size.height);
                let id = self.scene.insert(layer, Node { opacity: 0.0.into(), ..Node::new(rect, black) })?;
                self.shell.dims.insert(output, id);
                Some(id)
            });
            let Some(id) = id else { continue };
            let on = |s: &&RoleSurface| s.role == Role::Dialog && s.on == output;
            let dialog = self.shell.surfaces.iter().filter(on).find_map(|s| s.node);
            self.scene.restack(id, dialog);
            if let Some(Value::Own(opacity)) = self.scene.node_mut(id).map(|node| &mut node.opacity) {
                opacity.to(now, to, style);
            }
        }
    }

    /// Opens or closes the surface of a name, as its key does.
    pub fn toggle_surface(&mut self, name: &str, reason: Reason) {
        if name == "game" && !self.game_panel.active() && self.game_in_front().is_none() {
            return;
        }
        if [choice::NAME, displays::NAME].contains(&name) && self.held_open() != Some(name) {
            // No key is held that would close it.
            return;
        }
        self.shell_was_used();
        let Some(output) = self.output_for(reason) else { return };
        // One that goes with the output in use stays where it was opened, and its key closes it from everywhere.
        let there = |s: &RoleSurface| s.fixed.is_none_or(|fixed| fixed == output);
        let found = self.shell.surfaces.iter().position(|s| opens(s.role) && s.name == name && there(s));
        let Some(i) = found else {
            self.shell.wanted = Some(Wanted { name: name.to_owned(), reason, since: self.now(), at: None });
            return self.shell.desktops.iter().for_each(|d| d.wanted(name.to_owned(), output.raw()));
        };
        let s = &self.shell.surfaces[i];
        let open = !s.open && s.opening.is_none();
        match s.role {
            Role::Osd => self.show_osd(name),
            Role::Switcher if open => self.show_switcher(name),
            _ => self.set_open(i, open, reason),
        }
    }

    /// Opens a surface that has just been made with its first picture, when a key asked for it a moment ago.
    pub(super) fn open_if_wanted(&mut self, i: usize) {
        let now = self.now();
        let s = &mut self.shell.surfaces[i];
        let wanted = self.shell.wanted.take_if(|wanted| opens(s.role) && wanted.name == s.name);
        if let Some(wanted) = wanted.filter(|wanted| now - wanted.since < WANTED_FOR) {
            let left = SWITCHER_WAITS.saturating_sub(now - wanted.since);
            if s.role == Role::Switcher && !left.is_zero() {
                return self.open_later(i, left);
            }
            s.opening = Some(Opening { reason: wanted.reason, timer: None });
            s.at = wanted.at;
            s.wanted = Some(wanted);
        }
    }

    /// The shell takes back a surface. When nobody closed that, it makes another one of the same name for a later call, which
    /// opens in its place.
    pub(super) fn want_again(&mut self, i: usize) {
        let s = &mut self.shell.surfaces[i];
        let wanted = s.wanted.take().filter(|_| s.open || s.opening.is_some());
        if self.shell.wanted.is_none() {
            self.shell.wanted = wanted;
        }
    }

    /// Whether a popup is open or about to open that is not the menu of a window, or such a menu that can be seen.
    pub(crate) fn has_popup_of_user(&self) -> bool {
        let shell = &self.shell;
        let comes = |s: &RoleSurface| s.opening.is_some() && s.name != WINDOW_MENU;
        let wanted = shell.wanted.as_ref().filter(|wanted| self.now() - wanted.since < WANTED_FOR);
        shell.surfaces.iter().any(|s| s.role == Role::Popup && (s.open || comes(s)))
            || wanted.is_some_and(|wanted| wanted.name != WINDOW_MENU)
    }

    /// Has the shell make the menu of a window, which opens at this point.
    pub(crate) fn want_menu(&mut self, window: WindowId, can: WindowAction, at: Point, reason: Reason) {
        self.want_popup_at(WINDOW_MENU, at, reason);
        self.shell.menu = Some((window, can));
        self.shell.desktops.iter().for_each(|to| to.window_menu(window.raw(), can));
    }

    /// Has the shell make the menu of the desktop, for a workspace.
    pub(crate) fn want_desktop_menu(&mut self, workspace: WorkspaceId, at: Point, reason: Reason) {
        self.want_popup_at(DESKTOP_MENU, at, reason);
        self.shell.desktops.iter().for_each(|to| to.desktop_menu(workspace.raw()));
    }

    fn want_popup_at(&mut self, name: &str, at: Point, reason: Reason) {
        self.close_popups(None, Reason::Replaced);
        self.shell.wanted = Some(Wanted { name: name.into(), reason, since: self.now(), at: Some(at) });
    }

    /// Tells what can be done with the window of the last menu, when that is something else now. The menu may still be open
    /// for as long as the window is in use.
    pub(super) fn tell_menu(&mut self) {
        let focus = self.desktop.layout().focus();
        let Some((window, told)) = self.shell.menu.take().filter(|(window, _)| focus == Some(*window)) else {
            return;
        };
        let can = self.can(window);
        self.shell.menu = Some((window, can));
        if can != told {
            self.shell.desktops.iter().for_each(|to| to.window_can(window.raw(), can));
        }
    }

    /// Opens the OSD of a name on every output, for a key: with the picture that answers it, or after a while with the
    /// last one.
    pub(crate) fn show_osd(&mut self, name: &str) {
        for i in 0..self.shell.surfaces.len() {
            let s = &self.shell.surfaces[i];
            if s.role == Role::Osd && s.name == name {
                self.ask(i);
                self.open_later(i, OSD_WAITS);
            }
        }
    }

    fn switcher(&self, name: &str) -> Option<usize> {
        self.shell.surfaces.iter().position(|s| s.role == Role::Switcher && s.name == name)
    }

    /// The surface of the switcher of a name, if there is one.
    pub(crate) fn switcher_surface(&self, name: &str) -> Option<&WlSurface> {
        self.switcher(name).map(|i| &self.shell.surfaces[i].surface)
    }

    /// Asks a switcher for a picture, which the shell makes once it has done all it was told before.
    pub(crate) fn ask_switcher(&mut self, name: &str) {
        if let Some(i) = self.switcher(name) {
            self.ask(i);
        }
    }

    /// Has a switcher open for a key, or show what that key selected.
    pub(crate) fn show_switcher(&mut self, name: &str) {
        let Some(i) = self.switcher(name) else {
            if self.shell.wanted.as_ref().is_none_or(|wanted| wanted.name != name) {
                self.toggle_surface(name, Reason::Key);
            }
            return;
        };
        self.shell_was_used();
        let s = &self.shell.surfaces[i];
        let size = self.outputs.rect(self.output_of_switcher(i).unwrap_or(s.on)).unwrap_or_default().size();
        if s.sent.as_ref().is_some_and(|sent| sent.bounds != self.room_for(Role::Switcher, size)) {
            self.configure(i);
        }
        self.ask(i);
        self.open_later(i, SWITCHER_WAITS);
    }

    pub(crate) fn has_switcher(&self, name: &str) -> bool {
        self.switcher(name).is_some()
    }

    /// The keys that a switcher is open for were let go. One that is not there yet does not come any more.
    pub(crate) fn hide_switcher(&mut self, name: &str, reason: Reason) {
        self.shell.wanted.take_if(|wanted| wanted.name == name);
        if let Some(i) = self.switcher(name) {
            self.set_open(i, false, reason);
        }
    }

    /// Asks for a picture of what the shell knows now.
    pub(super) fn ask(&mut self, i: usize) {
        let serial = SERIAL_COUNTER.next_serial();
        let s = &mut self.shell.surfaces[i];
        let first = s.updates.map_or(serial, |(first, _)| first);
        (s.updates, s.update) = (Some((first, serial)), Some(serial));
        s.object.update(serial.into());
        let root = s.surface.clone();
        self.note_update();
        self.frame_soon(&root);
    }

    fn open_later(&mut self, i: usize, wait: Duration) {
        let s = &self.shell.surfaces[i];
        if s.open || s.opening.is_some() {
            return;
        }
        let object = s.object.clone();
        let timer = self.after(wait, move |state| {
            let Some(i) = state.shell.surfaces.iter().position(|s| s.object == object) else { return };
            if let Some(opening) = &mut state.shell.surfaces[i].opening {
                opening.timer = None;
            }
            state.open_if_ready(i);
        });
        self.shell.surfaces[i].opening = Some(Opening { reason: Reason::Key, timer: Some(timer) });
    }

    /// Opens a surface when what its role waits for is there.
    pub(super) fn open_if_ready(&mut self, i: usize) {
        let s = &self.shell.surfaces[i];
        let Some(Opening { reason, timer }) = &s.opening else { return };
        let ready = match s.role {
            Role::Osd => s.update.is_none() || timer.is_none(),
            Role::Switcher => s.update.is_none() && timer.is_none(),
            _ => true,
        };
        if ready && s.node.is_some() {
            self.set_open(i, true, *reason);
        }
    }

    pub(super) fn forget_opening(&mut self, i: usize) {
        if let Some(timer) = self.shell.surfaces[i].opening.take().and_then(|opening| opening.timer) {
            self.cancel(timer);
        }
    }

    /// Where a popup goes that opens now, on the output it is on.
    pub(super) fn spot(&self, i: usize) -> Option<Spot> {
        let s = &self.shell.surfaces[i];
        let output = self.outputs.rect(s.on)?;
        let local = |rect: Rect| Rect::new(rect.x - output.x, rect.y - output.y, rect.width, rect.height);
        let all = Rect::new(0., 0., output.width, output.height);
        match s.placement {
            _ if s.role == Role::Banner => {
                let below = self
                    .desktop
                    .layout()
                    .output(s.on)
                    .map_or(0., |output| output.reserved.bottom.max(output.bar.bottom));
                Some(Spot::Edge { at: self.settings.notifications.position, below })
            }
            _ if s.role == Role::Switcher => self.offered_room().map(|room| Spot::Middle(local(room))),
            _ if !matches!(s.role, Role::Popup | Role::BarItem) => None,
            Placement::Pointer => {
                let at = s.at.unwrap_or_else(|| self.pointer());
                Some(Spot::At(Point::new(at.x - output.x, at.y - output.y)))
            }
            Placement::Center => Some(Spot::Middle(all)),
            Placement::Caret => {
                let caret = self.text_field().and_then(|field| field.caret).map(local);
                let window = self.desktop.layout().focus().and_then(|id| self.desktop.layout().window(id));
                let window = || Some(Spot::Middle(window.map_or(all, |window| local(window.rect))));
                let height = crate::surface::surface_size(&s.surface).unwrap_or_default().height;
                let bar = self.desktop.layout().output(s.on).map_or(0., |output| output.bar.bottom);
                let beside = |caret| Spot::beside(caret, height, output.height - bar);
                caret.filter(|caret| all.contains(Point::new(caret.x, caret.y))).map(beside).or_else(window)
            }
            _ => self.anchor(i).map(Spot::Under),
        }
    }

    /// The rectangle on its output that a surface belongs to.
    pub(super) fn anchor(&self, i: usize) -> Option<Rect> {
        let s = &self.shell.surfaces[i];
        s.anchors.iter().filter(|(object, _)| object.is_alive()).find_map(|(object, rect)| {
            let parent = self.shell.surfaces.iter().position(|p| p.object == *object && p.on == s.on)?;
            let frame = self.scene.node(self.shell.surfaces[parent].node?)?.rect.at_rest();
            let rect = self.in_frame(parent, *rect);
            Some(Rect::new(frame.x + rect.x, frame.y + rect.y, rect.width, rect.height))
        })
    }
}
