//! The page of the fingerprints: those of this account, and the step in which one is added.

use dwerg_settings::Page;
use dwerg_ui::{
    fingerprint::{self, Guide, Progress},
    gpui,
    style::{Style, StyleOptions},
};
use nd::{
    components::{ContextMenu, progress},
    native::Role,
    prelude::*,
};
use nd_backend_gpui::custom::{self, CustomCx, CustomWidget};

use crate::{
    Model,
    model::Adding,
    prefs,
    reader::{End, Hint, Reader},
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
        let add = menu_button("add-finger", Icon::Plus, menu).tooltip("Add Fingerprint").focusable();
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
    let disabled = state.is_removing(&finger);
    let remove = icon_button(format!("remove-{finger}"), Icon::Trash)
        .tooltip(format!("Remove {label}"))
        .tab_stop(!disabled)
        .disabled(disabled)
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
pub fn step(model: &Entity<Model>, leave: impl Fn(&mut Window, &mut App) + 'static, cx: &App) -> AnyElement {
    let state = model.read(cx);
    let nobody = Reader::default();
    let reader = state.reader().unwrap_or(&nobody);
    let Some(adding) = state.adding() else { return div().into_any_element() };
    let sign = match adding.end {
        Some(End::Refused | End::Full | End::Gone | End::InUse) => fingerprint::Adding::Blocked,
        _ if adding.is_reading => fingerprint::Adding::Reads,
        _ => fingerprint::Adding::Waits,
    };
    let print = Print { progress: adding.progress.clone(), sign, is_still: cx.reduce_motion() };
    let finger = name(&adding.finger);
    // The drawing is nothing to a screen reader. This says the same, and is not seen.
    let spoken =
        progress(adding.touches.map(|_| adding.progress.accepted())).id("finger-progress").label(finger.clone());
    let print = div()
        .relative()
        .size(SIDE)
        .child(div().absolute().inset_0().opacity(0.).child(spoken))
        .child(nd_ui::NativeElement::new::<Print>("print", print).size(SIDE));
    let words = words(adding, reader);
    let line = div().id("finger-words").role(Role::Status, words).max_w_full();
    let line = line.child(text(words).line_height(px(20.)).text_center());
    let leaves = |id: &'static str, name: &'static str| button(id, name).min_w(px(100.)).h(px(34.));
    let (this, again) = (model.clone(), adding.finger.clone());
    let goes_on = move |name: &'static str| {
        let (this, again) = (this.clone(), again.clone());
        leaves("finger-again", name)
            .variant(ButtonVariant::Accent)
            .focusable()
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
    let first = leaves("finger-leave", first).focusable().on_click(move |_: &ClickEvent, window, cx| leave(window, cx));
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
    prefs::scroll("adding-finger".into(), "Add Fingerprint".into(), inside)
}

/// How large the drawing is.
const SIDE: Pixels = px(144.);

/// The desktop's sign for a finger that is added. It is made of GPUI, and moves by itself.
#[derive(Clone, Debug)]
struct Print {
    progress: Progress,
    sign: fingerprint::Adding,
    is_still: bool,
}

impl PartialEq for Print {
    fn eq(&self, other: &Self) -> bool {
        let of = |print: &Self| (print.progress.accepted(), print.sign, print.is_still);
        of(self) == of(other)
    }
}

/// What the sign moves by, or does not.
pub fn style(is_still: bool) -> Style {
    Style::new(&StyleOptions { reduced_motion: is_still, ..StyleOptions::default() })
}

struct Draws {
    moving: Style,
    still: Style,
}

/// Has this thread's windows draw the sign.
pub fn register() {
    custom::register::<Print>(Draws { moving: style(false), still: style(true) });
}

impl CustomWidget for Draws {
    fn element(&self, cx: &CustomCx<'_>, _: &mut gpui::Window) -> gpui::AnyElement {
        use gpui::IntoElement as _;
        let Some(print) = cx.props().downcast_ref::<Print>() else { return gpui::Empty.into_any_element() };
        let theme = cx.theme();
        let guide = Guide { text: theme.text.primary, accent: theme.accent };
        // NativeDesktop says that the desktop wants more contrast only by giving all text the same ink.
        let contrast = theme.text.primary == theme.text.secondary;
        let style = if print.is_still { &self.still } else { &self.moving };
        print.progress.draw(print.sign, guide, contrast, SIDE, style).into_any_element()
    }
}
