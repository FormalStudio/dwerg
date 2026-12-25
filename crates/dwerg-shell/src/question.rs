//! The dialog that asks whether an app may do what is only the user's to allow. The compositor keeps the question and
//! the answer.

use std::time::{Duration, Instant};

use dwerg_protocol::client::dwerg_desktop_v1::{Answer, Question as About};
use dwerg_settings::write_app;
use dwerg_ui::{
    gpui::{
        App, AppContext, Context, Div, Entity, FocusHandle, InteractiveElement, IntoElement, KeyDownEvent,
        ParentElement, Pixels, Render, Role as Name, SharedString, Stateful, StatefulInteractiveElement, Styled,
        Window, div, px, size,
    },
    style::{Style, Type},
};
use nd_adwaita::Pointer;

use crate::{
    apps::Apps,
    focus,
    look::Look,
    model::{Desktop, Question},
    surface::{Role, State, Surface, SurfaceEvent, SurfaceOptions, open_surface},
    words,
};

/// As wide as GNOME's log out dialog.
const WIDTH: f32 = 400.;
const RADIUS: Pixels = px(18.);
const PADDING: Pixels = px(24.);
/// Between the texts and the buttons.
const SPACING: Pixels = px(18.);
const BUTTON_RADIUS: Pixels = px(12.);
const BUTTON_GAP: Pixels = px(12.);

/// How long nothing has to be pressed before the dialog takes anything. An app can ask at the moment when the user types or
/// clicks for something else, and goes on with that without looking.
const READ: Duration = Duration::from_millis(500);

/// The longest name that is looked at. More than this many letters do not fit in the line anyway.
const LONGEST: usize = 200;

/// The longest app id that is written into the user's file, as long as the name of a file can be.
const LONGEST_ID: usize = 255;

/// The dialog. It is kept closed while there is no question.
pub struct Ask {
    desktop: Entity<Desktop>,
    apps: Entity<Apps>,
    /// The question it shows, which it still does while it closes, and what the app is called.
    shown: Option<(Question, SharedString)>,
    /// The dialog's own, which it begins with: what was typed into the app must not press a button.
    all: FocusHandle,
    /// No, and yes.
    buttons: [FocusHandle; 2],
    surface: Option<Surface>,
    /// When it began to show this question or something was pressed after that, and whether it took what was pressed last.
    since: Option<Instant>,
    taken: bool,
}

/// Makes the dialog, closed.
pub fn open(desktop: Entity<Desktop>, apps: Entity<Apps>, cx: &mut App) -> anyhow::Result<Entity<Ask>> {
    let ask = cx.new(|cx| {
        cx.observe(&desktop, |ask: &mut Ask, _, cx| ask.follow(cx)).detach();
        cx.observe(&apps, |ask, _, cx| ask.follow(cx)).detach();
        let buttons = [(); 2].map(|()| cx.focus_handle().tab_stop(true));
        Ask { desktop, apps, shown: None, all: cx.focus_handle(), buttons, surface: None, since: None, taken: false }
    });
    let options = SurfaceOptions { role: Role::Dialog, name: "question", display: None, size: size(px(WIDTH), px(1.)) };
    let (view, heard) = (ask.clone(), ask.downgrade());
    let listener = move |event, cx: &mut App| {
        // Whatever else closed it, that was no answer.
        if event == SurfaceEvent::Settled(State::Closed) {
            heard.update(cx, |ask, cx| (ask.shown = None, ask.follow(cx))).ok();
        }
    };
    let surface = open_surface(cx, options, listener, move |_, _| view)?;
    surface.role().set_radius(RADIUS.into());
    ask.update(cx, |ask, cx| {
        ask.surface = Some(surface);
        ask.follow(cx);
    });
    Ok(ask)
}

impl Ask {
    /// Opens for a question and closes when there is none any more.
    fn follow(&mut self, cx: &mut Context<Self>) {
        let open = self.desktop.read(cx).question.clone();
        let Some(surface) = self.surface.clone().filter(|_| open.as_ref() != self.shown.as_ref().map(|of| &of.0))
        else {
            return;
        };
        let Some(question) = open else { return surface.close() };
        let Some(name) = self.apps.read(cx).name_of(&question.app_id) else { return };
        let serial = question.serial;
        // What was pressed for the one before is no answer to this one.
        (self.since, self.taken) = (None, false);
        self.shown = Some((question, plain(&name)));
        cx.notify();
        let ask = cx.weak_entity();
        // The height of the text needs the window, which can not be read while a window is what called this.
        cx.defer(move |cx| {
            let window = surface.window();
            let done = window.update(cx, |_, window, cx| {
                let height = ask.read_with(cx, |ask, cx| ask.height(&Look::of(cx).desktop.on(window), window, cx))?;
                window.resize(size(px(WIDTH), height));
                ask.read_with(cx, |ask, _| ask.all.clone())?.focus(window, cx);
                window.on_next_frame(move |_, cx| {
                    // It can be gone since.
                    let opens = |ask: &mut Self, cx: &mut Context<Self>| {
                        if ask.desktop.read(cx).question.as_ref().is_some_and(|open| open.serial == serial) {
                            ask.since = Some(Instant::now());
                            surface.open();
                        }
                    };
                    ask.update(cx, opens).ok();
                });
                anyhow::Ok(())
            });
            if let Err(error) = done.and_then(|done| done) {
                tracing::error!("a question could not be asked: {error:#}");
            }
        });
    }

    fn answer(&mut self, answer: Answer, cx: &mut Context<Self>) {
        if let Some((question, _)) = &self.shown {
            let serial = question.serial;
            self.desktop.update(cx, |desktop, cx| desktop.answer(serial, answer, cx));
        }
        if let Some(surface) = self.surface.as_ref().filter(|_| self.desktop.read(cx).question.is_none()) {
            surface.close();
        }
    }

    /// Has the user's file say what a button said, for all sessions from now on. Escape is no such answer.
    fn write_down(&self, yes: bool, cx: &App) {
        let Some((question, _)) = &self.shown else { return };
        let id = question.app_id.clone();
        let key = match question.about {
            About::Shortcuts => "all-keys",
            About::Overlays => "overlays",
            _ => return,
        };
        let is_open = self.desktop.read(cx).question.as_ref() == Some(question);
        // An app that says no id, or none that a file name could be, is allowed for this session only.
        if !is_open || id.is_empty() || id.len() > LONGEST_ID || id.contains(char::is_control) {
            return;
        }
        let Some(file) = self.apps.read(cx).file().map(ToOwned::to_owned) else { return };
        cx.background_spawn(async move {
            if let Err(error) = write_app(&file, &id, key, Some(yes.into())) {
                tracing::error!("the answer about {id} is not saved in {}: {error}", file.display());
            }
        })
        .detach();
    }

    /// Something is pressed, whatever it is. It goes no further when the user can have meant it for the app.
    fn pressed(&mut self, cx: &mut Context<Self>) {
        self.taken = self.since.is_some_and(|since| since.elapsed() >= READ);
        self.since = self.since.map(|_| Instant::now());
        if !self.taken {
            cx.stop_propagation();
        }
    }

    /// The title, the app's name and the text.
    fn texts(&self) -> [SharedString; 3] {
        let Some((question, app)) = &self.shown else { return Default::default() };
        let (title, text) = match question.about {
            About::Overlays => (words::OVERLAYS, words::OVERLAYS_TEXT.into()),
            _ => (words::ALL_KEYS, words::all_keys(&question.way_back)),
        };
        [title.into(), app.clone(), text]
    }

    /// As high as its texts need, where the lowest output has room for that.
    fn height(&self, style: &Style, window: &Window, cx: &App) -> Pixels {
        let [title, _, text] = self.texts();
        let wide = px(WIDTH) - PADDING * 2.;
        let name = style.text_height(&"A".into(), Type::Title, wide, window);
        let texts =
            style.text_height(&title, Type::Title, wide, window) + style.text_height(&text, Type::Body, wide, window);
        let all = (PADDING * 2. + texts + name + SPACING * 3. + button_height(style)).ceil();
        let lowest = self.desktop.read(cx).outputs.values().map(|output| output.size.1).min();
        lowest.map_or(all, |lowest| all.min(px(lowest as f32) - PADDING * 2.))
    }

    fn key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if event.keystroke.key == "escape" {
            self.answer(Answer::Closed, cx);
        } else if !focus::step(event, Look::of(cx).desktop.is_rtl(), window, cx) {
            return;
        }
        cx.stop_propagation();
    }

    fn button(&self, yes: bool, style: &Style, window: &Window, cx: &Context<Self>) -> Stateful<Div> {
        let (focus, label) = (&self.buttons[usize::from(yes)], if yes { words::ALLOW } else { words::DENY });
        let [rest, hover, press] = [0.1, 0.13, 0.16].map(|share| style.shell.text.opacity(share));
        let ring = focus.is_focused(window).then(|| style.shell.focus_ring(false, BUTTON_RADIUS));
        let button = style.text(div().id(label), Type::Title).role(Name::Button).aria_label(label).track_focus(focus);
        Pointer::Own
            .style(button.bg(rest), move |s| s.bg(hover), move |s| s.bg(press))
            .relative()
            .flex()
            .flex_1()
            .items_center()
            .justify_center()
            .h(button_height(style))
            .rounded(BUTTON_RADIUS)
            .on_click(cx.listener(move |ask, _, _, cx| {
                if ask.taken {
                    ask.write_down(yes, cx);
                    ask.answer(if yes { Answer::Allow } else { Answer::Deny }, cx);
                }
            }))
            .child(label)
            .children(ring)
    }
}

/// An app's name in one line that turns nothing round.
fn plain(name: &str) -> SharedString {
    let is_plain = |letter: &char| {
        let hidden = matches!(letter, '\u{61c}' | '\u{200b}' | '\u{200e}'..='\u{200f}' | '\u{202a}'..='\u{202e}'
            | '\u{2060}'..='\u{206f}' | '\u{feff}');
        !letter.is_control() && !hidden
    };
    let name: String = name.chars().filter(is_plain).take(LONGEST).collect();
    if name.trim().is_empty() { words::UNKNOWN_APP.into() } else { name.into() }
}

fn button_height(style: &Style) -> Pixels {
    style.em(19.) + px(24.)
}

impl Render for Ask {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let style = Look::of(cx).desktop.on(window);
        let [title, name, text] = self.texts();
        let buttons = [false, true].map(|yes| self.button(yes, &style, window, cx));
        div()
            .id("question")
            .role(Name::AlertDialog)
            .aria_label(title.clone())
            .aria_description(format!("{name}. {text}"))
            .track_focus(&self.all)
            .capture_key_down(cx.listener(|ask, _, _, cx| ask.pressed(cx)))
            .capture_any_mouse_down(cx.listener(|ask, _, _, cx| ask.pressed(cx)))
            .on_key_down(cx.listener(|ask, event, window, cx| ask.key(event, window, cx)))
            .size_full()
            .bg(style.shell.surface)
            .p(PADDING)
            .flex()
            .flex_col()
            .gap(SPACING)
            .text_color(style.shell.text)
            .text_center()
            .child(style.text(div(), Type::Title).flex_none().child(title))
            .child(style.text(div(), Type::Title).flex_none().truncate().child(name))
            .child(style.text(div(), Type::Body).id("text").flex_1().min_h_0().overflow_y_scroll().child(text))
            .child(style.row().flex_none().gap(BUTTON_GAP).children(buttons))
    }
}
