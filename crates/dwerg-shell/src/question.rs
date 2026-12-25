//! The dialog that asks whether an app may do what is only the user's to allow. The compositor keeps the question and
//! the answer.

use std::time::{Duration, Instant};

use dwerg_protocol::client::dwerg_desktop_v1::{Answer, Question as About};
use dwerg_ui::{
    gpui::{
        App, AppContext, ClickEvent, Context, Div, Entity, FocusHandle, InteractiveElement, IntoElement, KeyDownEvent,
        MouseButton, ParentElement, Pixels, Render, Role as Name, SharedString, Stateful, StatefulInteractiveElement,
        Styled, Window, div, px, size,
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

/// How long a question has to be there before it can be allowed. An app can ask at the moment when the user presses a key
/// or a button for something else.
const READ: Duration = Duration::from_millis(500);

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
    /// When it began to show this question, and whether the last press came too early after that.
    since: Option<Instant>,
    early: bool,
}

/// Makes the dialog, closed.
pub fn open(desktop: Entity<Desktop>, apps: Entity<Apps>, cx: &mut App) -> anyhow::Result<Entity<Ask>> {
    let ask = cx.new(|cx| {
        cx.observe(&desktop, |ask: &mut Ask, _, cx| ask.follow(cx)).detach();
        cx.observe(&apps, |ask, _, cx| ask.follow(cx)).detach();
        let buttons = [(); 2].map(|()| cx.focus_handle().tab_stop(true));
        Ask { desktop, apps, shown: None, all: cx.focus_handle(), buttons, surface: None, since: None, early: false }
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
        self.since = None;
        self.shown = Some((question, if name.is_empty() { words::UNKNOWN_APP.into() } else { name }));
        cx.notify();
        let ask = cx.weak_entity();
        // The height of the text needs the window, which can not be read while a window is what called this.
        cx.defer(move |cx| {
            let window = surface.window();
            let done = window.update(cx, |_, window, cx| {
                let height = ask.read_with(cx, |ask, cx| ask.height(&Look::of(cx).desktop.on(window), window))?;
                window.resize(size(px(WIDTH), height));
                ask.read_with(cx, |ask, _| ask.all.clone())?.focus(window, cx);
                ask.update(cx, |ask, _| ask.since = Some(Instant::now()))?;
                window.on_next_frame(move |_, _| surface.open());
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
    }

    /// Whether the user can have seen what is asked.
    fn is_read(&self) -> bool {
        self.since.is_some_and(|since| since.elapsed() >= READ)
    }

    fn texts(&self) -> [SharedString; 2] {
        match &self.shown {
            Some((Question { about: About::Overlays, .. }, app)) => [words::overlays(app), words::OVERLAYS.into()],
            Some((question, app)) => [words::ALL_KEYS.into(), words::all_keys(app, &question.way_back)],
            None => Default::default(),
        }
    }

    /// As high as its texts need.
    fn height(&self, style: &Style, window: &Window) -> Pixels {
        let [title, text] = self.texts();
        let wide = px(WIDTH) - PADDING * 2.;
        let texts =
            style.text_height(&title, Type::Title, wide, window) + style.text_height(&text, Type::Body, wide, window);
        (PADDING * 2. + texts + SPACING * 2. + button_height(style)).ceil()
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
            .on_mouse_down(MouseButton::Left, cx.listener(|ask, _, _, _| ask.early = !ask.is_read()))
            .on_click(cx.listener(move |ask, event: &ClickEvent, _, cx| {
                let early = !ask.is_read() || !event.is_keyboard() && ask.early;
                if !yes || !early {
                    ask.answer(if yes { Answer::Allow } else { Answer::Deny }, cx);
                }
            }))
            .child(label)
            .children(ring)
    }
}

fn button_height(style: &Style) -> Pixels {
    style.em(19.) + px(24.)
}

impl Render for Ask {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let style = Look::of(cx).desktop.on(window);
        let [title, text] = self.texts();
        let buttons = [false, true].map(|yes| self.button(yes, &style, window, cx));
        div()
            .id("question")
            .role(Name::AlertDialog)
            .aria_label(title.clone())
            .track_focus(&self.all)
            .on_key_down(cx.listener(|ask, event, window, cx| ask.key(event, window, cx)))
            .size_full()
            .bg(style.shell.surface)
            .p(PADDING)
            .flex()
            .flex_col()
            .gap(SPACING)
            .text_color(style.shell.text)
            .text_center()
            .child(style.text(div(), Type::Title).child(title))
            .child(style.text(div(), Type::Body).child(text))
            .child(style.row().gap(BUTTON_GAP).children(buttons))
    }
}
