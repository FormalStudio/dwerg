//! The page of the fingerprints: those of this account, and the step in which one is added.

use std::time::{Duration, Instant};

use dwerg_settings::Page;
use nd::{
    components::{ContextMenu, progress},
    native::Role,
    prelude::*,
};

use crate::{
    Model,
    model::Adding,
    prefs,
    reader::{End, Hint, Reader},
    ridges::{self, Ink},
};

/// Every finger by fprintd's name, the likely ones first.
const FINGERS: [(&str, &str); 10] = [
    ("right-index-finger", "Right index finger"),
    ("right-thumb", "Right thumb"),
    ("right-middle-finger", "Right middle finger"),
    ("right-ring-finger", "Right ring finger"),
    ("right-little-finger", "Right little finger"),
    ("left-index-finger", "Left index finger"),
    ("left-thumb", "Left thumb"),
    ("left-middle-finger", "Left middle finger"),
    ("left-ring-finger", "Left ring finger"),
    ("left-little-finger", "Left little finger"),
];

/// Adds a finger, by fprintd's name.
#[derive(Clone, Debug, PartialEq, Action)]
#[action(namespace = settings, no_json)]
pub struct AddFinger(pub SharedString);

/// What a finger is called.
pub fn name(finger: &str) -> SharedString {
    let known = FINGERS.iter().find(|(id, _)| *id == finger);
    known.map_or_else(|| finger.replace('-', " ").into(), |(_, name)| (*name).into())
}

/// What a page is called with the reader there is.
pub fn title(page: Page, reader: Option<&Reader>) -> &'static str {
    match reader {
        Some(reader) if page == Page::Fingerprint && reader.is_touch_id => "Touch ID & Password",
        _ => page.title(),
    }
}

/// What stands on the page above the settings.
pub fn groups(model: &Entity<Model>, cx: &App) -> Vec<prefs::Group> {
    let state = model.read(cx);
    let Some(reader) = state.reader() else {
        let help = "Connect one to use your fingerprint.".to_owned();
        let row = prefs::row("no-reader-row".into(), "No Fingerprint Reader").help([help]).build(cx);
        return vec![prefs::group(None).rows([row])];
    };
    let mut rows: Vec<_> = reader.fingers.iter().map(|finger| saved(finger, model, cx)).collect();
    let left: Vec<_> = FINGERS.iter().filter(|(id, _)| !reader.fingers.iter().any(|finger| finger == id)).collect();
    if !left.is_empty() {
        let menu = move |menu: ContextMenu, _: &mut Window, _: &mut App| {
            left.iter().fold(menu, |menu, (id, name)| menu.item(*name, AddFinger((*id).into())))
        };
        let add = menu_button("add-finger", Icon::Plus, menu).tooltip("Add Fingerprint");
        rows.push(prefs::row("add-finger-row".into(), "Add Fingerprint").control(add).build(cx));
    }
    vec![prefs::group(Some("Fingerprints".into())).rows(rows)]
}

fn saved(finger: &str, model: &Entity<Model>, cx: &App) -> AnyElement {
    let label = name(finger);
    let (model, finger) = (model.clone(), finger.to_owned());
    let state = model.read(cx);
    let trouble = state.not_removed().filter(|(of, _)| *of == finger).map(|(_, why)| match why {
        End::InUse => "The reader is in use. Try again.".to_owned(),
        End::Gone => "The reader isn’t connected.".to_owned(),
        End::Refused => "Removing this fingerprint wasn’t allowed.".to_owned(),
        _ => "This fingerprint couldn’t be removed. Try again.".to_owned(),
    });
    let title = format!("Remove {label}?");
    let row = prefs::row(format!("{finger}-row"), label.clone()).help(trouble);
    let remove = icon_button(format!("remove-{finger}"), Icon::Trash)
        .tooltip(format!("Remove {label}"))
        .disabled(state.is_removing(&finger))
        .on_click(move |_: &ClickEvent, window, cx| {
            let (model, finger) = (model.clone(), finger.clone());
            let body = "It no longer unlocks anything on this computer.";
            window.confirm(cx, title.clone(), Some(body.into()), "Remove", move |yes, cx| {
                if yes {
                    model.update(cx, |model, cx| model.remove_finger(&finger, cx));
                }
            });
        });
    row.control(remove).build(cx)
}

/// What is said of the finger that is being added.
fn words(adding: &Adding, reader: &Reader) -> &'static str {
    let Some(end) = adding.end else {
        return match () {
            () if !adding.has_begun => "",
            () if adding.is_reading => "Reading…",
            () if adding.is_to_lift => "Lift your finger.",
            () => match adding.hint {
                None if adding.seen > 0 && reader.is_swiped => "Swipe the same finger again.",
                None if adding.seen > 0 => "Rest the same finger again.",
                None if reader.is_touch_id => "Rest your finger on Touch ID.",
                None if reader.is_swiped => "Swipe your finger across the fingerprint reader.",
                None => "Rest your finger on the fingerprint reader.",
                Some(Hint::Slower) if reader.is_swiped => "Move your finger more slowly.",
                Some(Hint::Slower) => "Hold your finger still a little longer.",
                Some(Hint::Again) => "Try again.",
                Some(Hint::Center) => "Center your finger on the reader.",
                Some(Hint::Lift) => "Lift your finger, then try again.",
            },
        };
    };
    match end {
        End::Added => "Fingerprint added.",
        End::Duplicate => "This fingerprint is already saved.",
        End::Full if reader.is_touch_id && reader.fingers.is_empty() => {
            "Touch ID holds three fingerprints for all accounts together. Ask an administrator for help."
        }
        End::Full if reader.is_touch_id => {
            "Touch ID holds three fingerprints for all accounts together. Remove one first."
        }
        End::Full if reader.fingers.is_empty() => "The reader is full. Ask an administrator for help.",
        End::Full => "The reader is full. Remove a fingerprint first.",
        // Apple's holds few for all accounts together, and has an administrator allow more than one of the same.
        End::Refused if reader.is_touch_id && !reader.fingers.is_empty() => {
            "An administrator needs to approve this fingerprint."
        }
        End::Refused => "Enter your password to add a fingerprint.",
        End::InUse => "The reader is in use. Try again.",
        End::Gone => "The reader isn’t connected.",
        End::Failed => "This fingerprint couldn’t be added. Try again.",
    }
}

/// The step in which a finger is added.
pub fn step(
    shares: &Shares,
    model: &Entity<Model>,
    leave: impl Fn(&mut Window, &mut App) + 'static,
    cx: &App,
) -> AnyElement {
    let state = model.read(cx);
    let nobody = Reader::default();
    let reader = state.reader().unwrap_or(&nobody);
    let Some(adding) = state.adding() else { return div().into_any_element() };
    let theme = cx.theme();
    // NativeDesktop says that the desktop wants more contrast only by giving all text the same ink.
    let is_plain = theme.text.primary == theme.text.secondary;
    let behind = theme.surface.base;
    // The text of a light desktop lets some of what is behind it through, and the parts of a ridge lie over each other.
    let text_ink = behind.blend(theme.text.primary);
    let guide = if adding.is_reading { 0.4 } else { 0.22 };
    let guide = if is_plain { text_ink } else { behind.blend(theme.text.primary.opacity(guide)) };
    let is_struck = matches!(adding.end, Some(End::Refused | End::Full | End::Gone | End::InUse));
    let done = if is_plain || is_struck { text_ink } else { theme.accent };
    let ink = Ink { guide, done, is_plain, struck: is_struck.then_some(behind) };
    let finger = name(&adding.finger);
    // The drawing is nothing to a screen reader. This says the same, and is not seen.
    let spoken = progress(adding.touches.map(|_| adding.share())).id("finger-progress").label(finger.clone());
    let print = div()
        .relative()
        .size(px(144.))
        .child(div().absolute().inset_0().opacity(0.).child(spoken))
        .child(ridges::print(px(144.), shares.now(), ink));
    let words = words(adding, reader);
    let line = div().id("finger-words").role(Role::Status, words).max_w_full();
    let line = line.child(text(words).line_height(px(20.)).text_center());
    let leaves = |id: &'static str, name: &'static str| button(id, name).min_w(px(100.)).h(px(34.));
    let (this, again) = (model.clone(), adding.finger.clone());
    let goes_on = move |name: &'static str| {
        let (this, again) = (this.clone(), again.clone());
        leaves("finger-again", name)
            .variant(ButtonVariant::Accent)
            .on_click(move |_: &ClickEvent, _, cx| this.update(cx, |model, cx| model.add_finger(&again, cx)))
    };
    let (first, second) = match adding.end {
        Some(End::Added | End::Duplicate) => ("Done", None),
        Some(End::Full) if !reader.fingers.is_empty() => ("Manage Fingerprints", None),
        Some(End::Full | End::Gone) => ("Close", None),
        Some(End::Refused) => ("Cancel", Some("Continue")),
        Some(End::InUse | End::Failed) => ("Cancel", Some("Try Again")),
        None => ("Cancel", None),
    };
    let first = leaves("finger-leave", first).on_click(move |_: &ClickEvent, window, cx| leave(window, cx));
    let column = v_flex()
        .w_full()
        .max_w(px(600.))
        .items_center()
        .child(text(finger).text_size(px(20.)).line_height(px(25.)).font_weight(FontWeight::EXTRA_BOLD).text_center())
        .child(print.mt(px(24.)))
        .child(h_flex().mt(px(16.)).min_h(px(40.)).max_w_full().items_center().justify_center().child(line))
        .child(h_flex().mt(px(16.)).gap(px(12.)).child(first).children(second.map(goes_on)));
    let inside = v_flex().w_full().min_h_full().flex_none().px(px(18.)).pt(px(24.)).pb(px(32.)).items_center();
    let inside = inside.justify_center().child(column);
    div().id("adding-finger").flex_1().min_h_0().w_full().overflow_y_scroll().child(inside).into_any_element()
}

/// How often the ink moves.
const FRAME: Duration = Duration::from_millis(8);
/// The desktop's spring for what settles: a mass of 1, a stiffness of 1600 and a damping of 80, which does not swing.
const PACE: f32 = 40.;

/// How much of the drawing is done, which follows what the reader has seen.
pub struct Shares {
    to: f32,
    from: f32,
    /// How much it changes in a second where it left `from`.
    speed: f32,
    since: Instant,
}

impl Shares {
    /// Nothing is done.
    pub fn new() -> Self {
        Self { to: 0., from: 0., speed: 0., since: Instant::now() }
    }

    fn at(&self, time: f32) -> (f32, f32) {
        let off = self.from - self.to;
        let push = self.speed + PACE * off;
        let fades = (-PACE * time).exp();
        (self.to + (off + push * time) * fades, (push - PACE * (off + push * time)) * fades)
    }

    fn now(&self) -> f32 {
        self.at(self.since.elapsed().as_secs_f32()).0
    }

    /// Goes to another share from where it is, or is there at once.
    fn go(&mut self, to: f32, at_once: bool) {
        let (from, speed) = if at_once { (to, 0.) } else { self.at(self.since.elapsed().as_secs_f32()) };
        *self = Self { to, from, speed, since: Instant::now() };
    }

    fn is_still(&self) -> bool {
        self.since.elapsed() > Duration::from_millis(300)
    }
}

/// Moves the ink to where the model says, and draws until it is there.
pub fn follow(this: &Entity<Shares>, model: &Entity<Model>, cx: &mut App) {
    let Some(to) = model.read(cx).adding().map(Adding::share) else {
        return;
    };
    let was = this.read(cx).to;
    if to == was {
        return;
    }
    let at_once = to < was || cx.reduce_motion();
    this.update(cx, |shares, cx| {
        shares.go(to, at_once);
        cx.notify();
    });
    if !at_once {
        draw(this.clone(), this.read(cx).since, cx);
    }
}

fn draw(this: Entity<Shares>, since: Instant, _: &mut App) {
    nd::system::after(FRAME, move |cx| {
        if this.read(cx).since != since {
            return;
        }
        this.update(cx, |_, cx| cx.notify());
        if !this.read(cx).is_still() {
            draw(this, since, cx);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_ink_goes_on_from_where_it_is() {
        let shares = Shares { to: 0.5, from: 0., speed: 0., since: Instant::now() };
        assert_eq!(shares.at(0.), (0., 0.));
        let (share, speed) = shares.at(0.03);
        assert!(share > 0.1 && share < 0.5 && speed > 0.);
        assert!((shares.at(0.3).0 - 0.5).abs() < 0.001);
        let next = Shares { to: 1., from: share, speed, since: Instant::now() };
        assert!((next.at(0.).0 - share).abs() < 1e-6 && (next.at(0.).1 - speed).abs() < 1e-3);
    }
}
