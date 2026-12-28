//! The title bar over a window whose app asks for one. It looks like libadwaita's header bar. The compositor draws it, so a
//! window can be moved and closed while there is no shell, and the bar is never of another width than its window.

mod draw;

use std::time::Duration;

use dwerg_anim::{Curve, Style, Time};
use dwerg_layout::{Point, Rect, View, WindowId};
use dwerg_scene::{Color, Content, ContentId, Frame, Node, NodeId, Value};
use dwerg_settings::{Button, Side, TitleBar};

use self::draw::{Face, Sign};
use crate::{
    State,
    desktop::{Hand, Pixels},
    seat::{Below, Holder, slot},
};

/// `BTN_LEFT` and `BTN_RIGHT` of `linux/input-event-codes.h`.
const LEFT: u32 = 0x110;
const RIGHT: u32 = 0x111;

/// How a button changes under the pointer.
const FADES: Style = Style::new(200, Curve::EaseOutQuad);
/// From the title to the edge of the bar or to the first button.
const BESIDE: f64 = 18.;
/// The side of the icon in a button.
const ICON: f64 = 16.;
/// How far apart the two clicks of a double one can be.
const APART: f64 = 5.;

/// The title bar of a window. Its nodes go with the window's.
pub(super) struct Bar {
    node: NodeId,
    /// Title and icons, less of which shows while the window is not used.
    face: NodeId,
    /// The room of the title, where its picture ends, and that.
    title: NodeId,
    words: NodeId,
    /// The circle of each button and its icon.
    buttons: Vec<(Button, NodeId, NodeId)>,
    /// What the pictures are of, or will be, and which time that is.
    drawn: Option<(Face, u64)>,
    /// How wide the title is with all of it.
    long: Option<f64>,
    /// Of the title and of the icons.
    pictures: Vec<ContentId>,
    /// Somebody draws.
    busy: bool,
}

/// A picture and how many pixels it has.
type Picture = (ContentId, (f64, f64));

/// What a hand does with the title bars.
#[derive(Default)]
pub(super) struct Hands {
    /// The button under the pointer.
    over: Option<(WindowId, Button)>,
    down: Option<Held>,
    /// The last press on a bar.
    clicked: Option<(WindowId, Time, Point)>,
    /// Of the last pictures that were asked for.
    number: u64,
}

/// A button of a title bar that is held.
struct Held {
    button: (WindowId, Button),
    hand: Hand,
    /// Where the hand is now, and whether that is on the button.
    at: Point,
    on: bool,
}

impl Hands {
    /// The button that a hand is on, and whether that holds it. While one is held no other one shows the pointer.
    fn on(&self) -> Option<((WindowId, Button), bool)> {
        match &self.down {
            Some(held) => held.on.then_some((held.button, true)),
            None => self.over.map(|button| (button, false)),
        }
    }
}

/// The middle of each button, from the left edge of a bar of this width.
fn middles(look: &TitleBar, buttons: &[Button], width: f64) -> Vec<(Button, f64)> {
    let [circle, _, pitch, edge] = TitleBar::BUTTON;
    let first = edge + circle / 2.;
    let last = buttons.len().saturating_sub(1) as f64;
    let at = |i: usize| match look.buttons.1 {
        Side::Left => first + pitch * i as f64,
        Side::Right => width - first - pitch * (last - i as f64),
    };
    buttons.iter().enumerate().map(|(i, button)| (*button, at(i))).collect()
}

/// Where the title goes that is this wide with all of it: in the middle of the window, or as near to that as the buttons let
/// it.
fn title_place(look: &TitleBar, count: usize, width: f64, long: f64) -> (f64, f64) {
    let [_, target, pitch, _] = TitleBar::BUTTON;
    let taken = if count == 0 { 0. } else { 6. + target + pitch * (count as f64 - 1.) };
    let (left, right) = match look.buttons.1 {
        Side::Left => (taken.max(BESIDE - 6.) + 6., width - BESIDE),
        Side::Right => (BESIDE, width - taken.max(BESIDE - 6.) - 6.),
    };
    let room = (right - left).max(0.);
    let wide = long.min(room);
    (((width - wide) / 2.).clamp(left, (right - wide).max(left)).round(), wide)
}

/// How high the title's line is, which is 18 for GNOME's size.
fn line(look: &TitleBar) -> f64 {
    (look.text_size * 27. / 22.).round()
}

/// `#rrggbb` as red, green and blue.
pub(super) fn rgb(color: &str) -> [u8; 3] {
    [1, 3, 5].map(|at| color.get(at..at + 2).and_then(|part| u8::from_str_radix(part, 16).ok()).unwrap_or(0))
}

fn color([r, g, b]: [u8; 3], a: f32) -> Color {
    Color { r: f32::from(r) / 255., g: f32::from(g) / 255., b: f32::from(b) / 255., a }
}

// Choose the higher contrast of black and white in linear sRGB.
fn light_background(fill: [u8; 3]) -> bool {
    let [r, g, b] = fill.map(|v| {
        let c = f32::from(v) / 255.;
        if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
    });
    0.2126 * r + 0.7152 * g + 0.0722 * b > 0.179
}

impl State {
    /// The buttons that a window has in its bar: one that has one size can not be maximized.
    fn buttons_of(&self, id: WindowId, look: &TitleBar) -> Vec<Button> {
        let fixed = self.has_one_size(id);
        look.buttons.0.iter().copied().filter(|button| !fixed || *button != Button::Maximise).collect()
    }

    /// Lays the title bar of a window that is this wide, or takes it away.
    pub(super) fn lay_title_bar(&mut self, id: WindowId, width: Option<f64>, focused: bool) {
        let Some(width) = width else { return self.drop_bar(id) };
        let mut look = self.settings.title_bar();
        let buttons = self.buttons_of(id, &look);
        let Some(framed) = self.framing.windows.get(&id) else { return };
        let fill = framed.tint.as_ref().and_then(|tint| tint.color).unwrap_or_else(|| rgb(&look.fill));
        if framed.tint.as_ref().is_some_and(|tint| tint.color.is_some()) {
            look.ink = if light_background(fill) { "#000000" } else { "#ffffff" }.into();
            look.ink_opacity = 1.;
        }
        let same = |bar: &Bar| bar.buttons.iter().map(|(button, ..)| button).eq(&buttons);
        if !framed.bar.as_ref().is_some_and(same) {
            let content = framed.content;
            self.drop_bar(id);
            let bar = self.new_bar(content, &buttons);
            if let Some(framed) = self.framing.windows.get_mut(&id) {
                framed.bar = bar;
            }
        }
        let Some(bar) = self.framing.windows.get(&id).and_then(|framed| framed.bar.as_ref()) else { return };
        let line = line(&look);
        let [circle, ..] = TitleBar::BUTTON;
        let middle = look.height / 2.;
        if let Some(node) = self.scene.node_mut(bar.node) {
            node.rect = Rect::new(0., 0., width, look.height).into();
            node.content = Content::Color(color(fill, 1.).into());
        }
        if let Some(node) = self.scene.node_mut(bar.face) {
            node.opacity = if focused { 1. } else { f64::from(look.unfocused_opacity) }.into();
        }
        let (x, wide) = title_place(&look, buttons.len(), width, bar.long.unwrap_or(0.));
        if let Some(node) = self.scene.node_mut(bar.title) {
            node.rect = Rect::new(x, ((look.height - line) / 2.).round(), wide, line).into();
        }
        for ((button, at), (_, round, icon)) in middles(&look, &buttons, width).into_iter().zip(&bar.buttons) {
            let square = |side: f64| Rect::new(at - side / 2., middle - side / 2., side, side);
            let opacity = self.round_opacity((id, button));
            if let Some(node) = self.scene.node_mut(*round) {
                node.rect = square(circle).into();
                node.content = Content::Color(color(rgb(&look.ink), look.button_opacity[2]).into());
                // One that is on its way goes on.
                if node.opacity.at_rest() != opacity {
                    node.opacity = opacity.into();
                }
            }
            if let Some(node) = self.scene.node_mut(*icon) {
                node.rect = square(ICON).into();
            }
        }
        self.draw_face(id, width, look, &buttons);
    }

    fn new_bar(&mut self, content: NodeId, buttons: &[Button]) -> Option<Bar> {
        let bare = || Node::new(Rect::default(), Content::None);
        let node = self.scene.insert(content, Node { input: true, ..bare() })?;
        let face = self.scene.insert(node, Node { group: true, ..bare() })?;
        let title = self.scene.insert(face, Node { clip: true, ..bare() })?;
        let words = self.scene.insert(title, bare())?;
        let radius = TitleBar::BUTTON[0] / 2.;
        let mut nodes = Vec::new();
        for button in buttons {
            let round = self.scene.insert(face, Node { radius: radius.into(), ..bare() })?;
            nodes.push((*button, round, self.scene.insert(face, bare())?));
        }
        Some(Bar {
            node,
            face,
            title,
            words,
            buttons: nodes,
            drawn: None,
            long: None,
            pictures: Vec::new(),
            busy: false,
        })
    }

    fn drop_bar(&mut self, id: WindowId) {
        let node = self.framing.windows.get(&id).and_then(|framed| framed.bar.as_ref()).map(|bar| bar.node);
        let pictures = self.leave_bar(id);
        if let Some(node) = node {
            self.scene.remove(node);
        }
        pictures.into_iter().for_each(|picture| self.remove_picture(picture));
    }

    /// Lets go of a title bar without its nodes, whose pictures the caller has now.
    pub(crate) fn leave_bar(&mut self, id: WindowId) -> Vec<ContentId> {
        let bar = self.framing.windows.get_mut(&id).and_then(|framed| framed.bar.take());
        self.framing.hands.over.take_if(|(window, _)| *window == id);
        self.framing.hands.down.take_if(|held| held.button.0 == id);
        bar.map(|bar| bar.pictures).unwrap_or_default()
    }

    /// The title bar of a window as it is seen, in a picture of this size with its corner at zero.
    pub(crate) fn bar_frame(&self, id: WindowId, frame: Frame) -> Option<Frame> {
        let bar = self.framing.windows.get(&id)?.bar.as_ref()?;
        Some(self.scene.sample_into(frame, &[bar.node]))
    }

    /// The title bar as another picture of its window shows it: each piece with its place in the window, from the back.
    pub(crate) fn bar_pieces(&self, id: WindowId) -> Vec<(Rect, Content)> {
        let Some(bar) = self.framing.windows.get(&id).and_then(|framed| framed.bar.as_ref()) else { return Vec::new() };
        let title = self.scene.node(bar.title).map(|node| node.rect.at_rest()).unwrap_or_default();
        let piece = |node: NodeId, by: Point| {
            let node = self.scene.node(node)?;
            let rect = node.rect.at_rest();
            Some((Rect { x: rect.x + by.x, y: rect.y + by.y, ..rect }, node.content.clone()))
        };
        let (own, inside) = (Point::default(), Point::new(title.x, title.y));
        let icons = bar.buttons.iter().map(|(.., icon)| (*icon, own));
        let nodes = [(bar.node, own), (bar.words, inside)].into_iter().chain(icons);
        nodes.filter_map(|(node, by)| piece(node, by)).filter(|(_, content)| *content != Content::None).collect()
    }

    /// Has the title and the icons drawn when they are others than those that are seen. One at a time for each window: a
    /// terminal can change its title with every line.
    fn draw_face(&mut self, id: WindowId, width: f64, look: TitleBar, buttons: &[Button]) {
        let scale = self.window_output(id).and_then(|output| self.outputs.info(output)).map_or(1., |info| info.scale);
        let maximized = self.desktop.layout().window(id).is_some_and(|window| window.state.maximized);
        let to = Face {
            title: self.xdg.info(id).title,
            room: title_place(&look, buttons.len(), width, f64::INFINITY).1,
            line: line(&look),
            scale,
            signs: buttons.iter().map(|button| Sign::of(*button, maximized)).collect(),
            theme: self.settings.appearance.icons.clone(),
            look,
        };
        let number = self.framing.hands.number + 1;
        let Some(bar) = self.framing.windows.get_mut(&id).and_then(|framed| framed.bar.as_mut()) else { return };
        if bar.busy || bar.drawn.as_ref().is_some_and(|(drawn, _)| drawn.is_like(&to, bar.long)) {
            return;
        }
        (bar.busy, bar.drawn) = (true, Some((to.clone(), number)));
        self.framing.hands.number = number;
        self.work(
            move || to.draw(),
            move |state, (long, mut pictures)| {
                pictures.reverse();
                state.take_face(id, number, long, pictures, Vec::new());
            },
        );
    }

    /// Shows the pictures of a bar, the title first, once all of them are on the GPU.
    fn take_face(&mut self, id: WindowId, number: u64, long: f64, mut left: Vec<Pixels>, mut have: Vec<Picture>) {
        if let Some(next) = left.pop() {
            let (width, height) = next.size;
            let gpu = self.window_gpu(id);
            return self.upload_kept(gpu, next, move |state, picture| {
                have.push((picture, (width.into(), height.into())));
                state.take_face(id, number, long, left, have);
            });
        }
        let bar = self.framing.windows.get_mut(&id).and_then(|framed| framed.bar.as_mut());
        let drawn = bar.and_then(|bar| Some((bar.drawn.as_ref().filter(|(_, last)| *last == number)?.0.scale, bar)));
        let Some((scale, bar)) = drawn else {
            return have.into_iter().for_each(|(picture, _)| self.remove_picture(picture));
        };
        (bar.busy, bar.long) = (false, Some(long));
        let before = std::mem::replace(&mut bar.pictures, have.iter().map(|(picture, _)| *picture).collect());
        let nodes = std::iter::once(bar.words).chain(bar.buttons.iter().map(|(.., icon)| *icon));
        for (at, (node, (id, (width, height)))) in nodes.zip(have).enumerate() {
            let Some(node) = self.scene.node_mut(node) else { continue };
            node.content = Content::Picture { id, source: Rect::new(0., 0., width, height).into() };
            if at == 0 {
                node.rect = Rect::new(0., 0., width / scale, height / scale).into();
            }
        }
        before.into_iter().for_each(|picture| self.remove_picture(picture));
        // The title is as wide as it is now, and there may be another one.
        self.frame_window(id);
        self.redraw_all();
    }

    /// The title bar that a node of the scene is, with the button at a point of it. In the overview it is a part of the
    /// preview as the app's surface is.
    pub(super) fn bar_at(&self, node: NodeId, at: Point) -> Option<Below> {
        let mut bars = self.framing.windows.iter().filter_map(|(id, framed)| Some((*id, framed.bar.as_ref()?)));
        let (id, bar) = bars.find(|(_, bar)| bar.node == node)?;
        let root = self.xdg.surface(id).filter(|root| self.desktop.layout().is_shown(id) && self.modal_lets(root))?;
        if self.desktop.view() != View::Desktop {
            let own = self.window_geometry(id)?;
            return Some(Below::Surface(root.clone(), Point::new(own.x + at.x, own.y + at.y)));
        }
        let near = TitleBar::BUTTON[1] / 2.;
        let on = bar.buttons.iter().find(|(_, round, _)| {
            let middle = self.scene.node(*round).map(|node| node.rect.at_rest().center()).unwrap_or_default();
            (at.x - middle.x).abs() <= near && (at.y - middle.y).abs() <= near
        });
        Some(Below::Bar(id, on.map(|(button, ..)| *button)))
    }

    /// The pointer is on a button of a title bar, or on none any more.
    pub(crate) fn over_button(&mut self, on: Option<(WindowId, Button)>) {
        self.change_hands(|hands| {
            hands.over = on;
            if let Some(held) = hands.down.as_mut().filter(|held| matches!(held.hand, Hand::Button(_))) {
                held.on = on == Some(held.button);
            }
        });
    }

    /// Changes what the hands do, and has the buttons look like that.
    fn change_hands(&mut self, change: impl FnOnce(&mut Hands)) {
        let before = self.framing.hands.on();
        change(&mut self.framing.hands);
        let after = self.framing.hands.on();
        if before == after {
            return;
        }
        let now = self.moment();
        for ((id, button), _) in before.into_iter().chain(after) {
            let to = self.round_opacity((id, button));
            let bar = self.framing.windows.get(&id).and_then(|framed| framed.bar.as_ref());
            let round =
                bar.and_then(|bar| bar.buttons.iter().find(|(of, ..)| *of == button)).map(|(_, round, _)| *round);
            let Some(node) = round.and_then(|round| self.scene.node_mut(round)) else { continue };
            match &mut node.opacity {
                Value::Own(motion) if !self.settings.motion.reduced => motion.to(now, to, FADES),
                opacity => *opacity = to.into(),
            }
        }
        self.redraw_all();
    }

    /// How much shows of the circle behind a button, whose colour is that of one that is held.
    fn round_opacity(&self, button: (WindowId, Button)) -> f64 {
        let [rest, over, held] = self.settings.title_bar().button_opacity;
        let on = self.framing.hands.on().filter(|(on, _)| *on == button);
        f64::from(on.map_or(rest, |(_, holds)| if holds { held } else { over }) / held)
    }

    /// A button or a finger went down on a title bar.
    pub(crate) fn bar_pressed(&mut self, id: WindowId, on: Option<Button>, hand: Hand, at: Point) {
        let clicked = self.framing.hands.clicked.take();
        let holder = match hand {
            Hand::Button(RIGHT) => return self.open_window_menu(id, Some(at)),
            Hand::Button(LEFT) => Holder::Button(LEFT),
            Hand::Finger(finger) => Holder::Finger(slot(finger)),
            _ => return,
        };
        if let Some(button) = on {
            return self.change_hands(|hands| hands.down = Some(Held { button: (id, button), hand, at, on: true }));
        }
        let (now, within) = (self.now(), Duration::from_millis(self.settings.mouse.double_click.into()));
        let again = |(before, then, there): (WindowId, Time, Point)| {
            before == id && now - then <= within && (there.x - at.x).abs().max((there.y - at.y).abs()) <= APART
        };
        if clicked.is_some_and(again) {
            return self.use_button(id, Button::Maximise);
        }
        self.framing.hands.clicked = Some((id, now, at));
        self.take_window(id, None, holder, at);
    }

    /// The button of a title bar at a point.
    fn button_at(&self, at: Point) -> Option<(WindowId, Button)> {
        match self.found_at(at)? {
            Below::Bar(id, button) => Some((id, button?)),
            _ => None,
        }
    }

    /// The finger that went down on a button is somewhere else.
    pub(crate) fn bar_moved(&mut self, hand: Hand, to: Point) {
        if self.framing.hands.down.as_ref().is_none_or(|held| held.hand != hand) {
            return;
        }
        let on = self.button_at(to);
        self.change_hands(|hands| {
            if let Some(held) = &mut hands.down {
                (held.at, held.on) = (to, on == Some(held.button));
            }
        });
    }

    /// That hand is up again. The button does what it is for when the hand is still on it.
    pub(crate) fn bar_released(&mut self, hand: Hand, at: Option<Point>) {
        let mut up = None;
        self.change_hands(|hands| up = hands.down.take_if(|held| held.hand == hand));
        let Some(Held { button: (id, button), at: last, .. }) = up else { return };
        if self.button_at(at.unwrap_or(last)) == Some((id, button)) {
            self.use_button(id, button);
        }
    }

    pub(crate) fn bar_press_cancelled(&mut self) {
        self.change_hands(|hands| hands.down = None);
    }

    fn use_button(&mut self, id: WindowId, button: Button) {
        let fixed = self.has_one_size(id);
        match button {
            Button::Close => self.close_window(id),
            Button::Minimise => self.window_wants(id, None, |state| state.minimized = true),
            Button::Maximise if fixed => {}
            Button::Maximise => self.window_wants(id, None, |state| state.maximized = !state.maximized),
        }
    }

    fn has_one_size(&self, id: WindowId) -> bool {
        self.desktop.layout().window(id).is_some_and(|window| window.max_size == Some(window.min_size))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dwerg_settings::Settings;

    fn look(side: Side) -> TitleBar {
        let mut look = Settings::default().title_bar();
        look.buttons.1 = side;
        look
    }

    #[test]
    fn close_is_where_gnome_has_it_and_the_next_ones_follow_inwards() {
        use Button::{Close, Maximise, Minimise};
        // A window of 460: the circle of 24 is 11 from the edge.
        assert_eq!(middles(&look(Side::Right), &[Close], 460.), [(Close, 437.)]);
        let all = middles(&look(Side::Right), &[Minimise, Maximise, Close], 460.);
        assert_eq!(all, [(Minimise, 363.), (Maximise, 400.), (Close, 437.)]);
        assert_eq!(middles(&look(Side::Left), &[Close, Minimise], 460.), [(Close, 23.), (Minimise, 60.)]);
    }

    #[test]
    fn a_title_is_in_the_middle_of_the_window_until_the_buttons_are_in_the_way() {
        let right = look(Side::Right);
        assert_eq!(title_place(&right, 1, 460., 62.), (199., 62.));
        // From 18 to 46 before the edge.
        assert_eq!(title_place(&right, 1, 200., 130.), (24., 130.));
        assert_eq!(title_place(&right, 1, 200., 500.), (18., 136.));
        assert_eq!(title_place(&look(Side::Left), 1, 200., 500.), (46., 136.));
        assert_eq!(title_place(&right, 3, 100., 500.).1, 0.);
    }
}
