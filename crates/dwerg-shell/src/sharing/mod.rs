//! The dialog that asks what an app may see: displays and windows to follow, a piece of a display, or one pixel. The compositor
//! keeps the question and gives the app only what is chosen here.
//!
//! What is chosen is [`choice`]'s and what it looks like [`look`]'s, so that either can change alone.

mod choice;
mod look;

use dwerg_protocol::client::dwerg_desktop_v1::Answer;
use dwerg_services::text;
use dwerg_ui::gpui::{
    App, AppContext, Bounds, Context, Div, Entity, FocusHandle, InteractiveElement, IntoElement, KeyDownEvent,
    MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, ParentElement, Pixels, Point, Render, ScrollHandle,
    SharedString, Size, Stateful, StatefulInteractiveElement, Styled, Window, canvas, div, px, size,
};
use dwerg_ui::{glide::Glide, style::Style};

use crate::{
    apps::Apps,
    dialog::{self, Read, WIDTH, plain},
    focus,
    look::Look,
    model::{Desktop, ShareKind, SharePurpose, ShareQuestion},
    parts::{self, Driver, Kind, Part, Stop},
    surface::{Role, State, Surface, SurfaceEvent, SurfaceOptions, open_surface},
    words,
};
use choice::{Choice, Chosen, choices, is_plain, marked, marks};

/// A thing to choose, as it is in the list.
#[derive(Clone, Debug, PartialEq)]
struct Item {
    choice: Choice,
    title: SharedString,
    /// The app of a window or the size of a display.
    about: SharedString,
    icon: SharedString,
}

/// The dialog. It is kept closed while there is no question.
pub struct Sharing {
    desktop: Entity<Desktop>,
    apps: Entity<Apps>,
    /// The question it shows, which it still does while it closes, and what the app is called.
    shown: Option<(ShareQuestion, SharedString)>,
    items: Vec<Item>,
    chosen: Chosen,
    /// Whether the user wants the app to be remembered, and where the knob of that switch is, of a hundred.
    remembers: bool,
    knob: Glide<()>,
    /// Where the user began to mark, and how far that goes.
    mark: Option<(Point<Pixels>, Point<Pixels>)>,
    /// What is marked, on this display. It is told once the dialog is closed, or it would be in the picture.
    marked: Option<(u32, [f64; 4])>,
    all: FocusHandle,
    switch: FocusHandle,
    /// No, and yes.
    buttons: [FocusHandle; 2],
    rows: Vec<FocusHandle>,
    scroll: ScrollHandle,
    surface: Option<Surface>,
    parts: Vec<Part>,
    read: Read,
}

/// Makes the dialog, closed.
pub fn open(desktop: Entity<Desktop>, apps: Entity<Apps>, cx: &mut App) -> anyhow::Result<Entity<Sharing>> {
    let sharing = cx.new(|cx| {
        cx.observe(&desktop, |sharing: &mut Sharing, _, cx| sharing.follow(cx)).detach();
        cx.observe(&apps, |sharing, _, cx| sharing.follow(cx)).detach();
        Sharing {
            desktop,
            apps,
            shown: None,
            items: Vec::new(),
            chosen: Chosen::default(),
            remembers: false,
            knob: Glide::default(),
            mark: None,
            marked: None,
            all: cx.focus_handle(),
            switch: cx.focus_handle().tab_stop(true),
            buttons: [(); 2].map(|()| cx.focus_handle().tab_stop(true)),
            rows: Vec::new(),
            scroll: ScrollHandle::new(),
            surface: None,
            parts: Vec::new(),
            read: Read::default(),
        }
    });
    let options =
        SurfaceOptions { role: Role::Dialog, name: "sharing".into(), display: None, size: size(WIDTH, px(1.)) };
    let (view, heard) = (sharing.clone(), sharing.downgrade());
    let listener = move |event, cx: &mut App| {
        if event == SurfaceEvent::Settled(State::Closed) {
            heard.update(cx, Sharing::is_closed).ok();
        }
    };
    let surface = open_surface(cx, options, listener, move |_, _| view)?;
    sharing.update(cx, |sharing, cx| {
        sharing.surface = Some(surface);
        sharing.follow(cx);
    });
    Ok(sharing)
}

impl Sharing {
    /// Opens for a question, keeps up with what there is to choose, and closes when there is no question any more.
    fn follow(&mut self, cx: &mut Context<Self>) {
        let open = self.desktop.read(cx).asks_to_share().cloned();
        let Some(surface) = self.surface.clone() else { return };
        let is_same = open.as_ref() == self.shown.as_ref().map(|of| &of.0);
        let Some(question) = open else {
            if !is_same {
                surface.close();
            }
            return;
        };
        let items = if marks(&question) { Vec::new() } else { self.items(&question, cx) };
        if is_same && items == self.items {
            return;
        }
        let Some(name) = self.apps.read(cx).name_of(&question.app_id) else { return };
        self.items = items;
        self.rows.resize_with(self.items.len(), || cx.focus_handle().tab_stop(true));
        self.chosen.keep(&self.items.iter().map(|item| item.choice).collect::<Vec<_>>());
        let serial = question.serial;
        if !is_same {
            (self.chosen, self.mark, self.marked) = (Chosen::default(), None, None);
            (self.remembers, self.knob) = (false, Glide::default());
            self.read = Read::default();
            self.scroll = ScrollHandle::new();
            surface.role().set_radius(if marks(&question) { 0. } else { dialog::RADIUS.into() });
            self.shown = Some((question, plain(&name)));
        }
        cx.notify();
        let sharing = cx.weak_entity();
        // The height of the text needs the window, which can not be read while a window is what called this.
        cx.defer(move |cx| {
            let window = surface.window();
            let done = window.update(cx, |_, window, cx| {
                let wanted = sharing.read_with(cx, |sharing, cx| sharing.size(window, cx))?;
                let all = sharing.read_with(cx, |sharing, _| sharing.all.clone())?;
                if is_same {
                    surface.fit(window, wanted);
                    return anyhow::Ok(());
                }
                dialog::open_as(surface, wanted, &all, window, cx, move |surface, cx| {
                    let opens = |sharing: &mut Self, cx: &mut Context<Self>| {
                        if sharing.desktop.read(cx).asks_to_share().is_some_and(|open| open.serial == serial) {
                            sharing.read.begin();
                            surface.open();
                        }
                    };
                    sharing.update(cx, opens).ok();
                });
                Ok(())
            });
            if let Err(error) = done.and_then(|done| done) {
                tracing::error!("it could not be asked what to share: {error:#}");
            }
        });
    }

    fn items(&self, question: &ShareQuestion, cx: &App) -> Vec<Item> {
        let (desktop, apps) = (self.desktop.read(cx), self.apps.read(cx));
        let item = |choice| match choice {
            Choice::Display(id) => {
                let output = desktop.outputs.get(&id)?;
                let title = text::one_line(&output.description);
                Some(Item {
                    choice,
                    title: if title.is_empty() { output.name.clone().into() } else { title.into() },
                    about: words::display(output.size),
                    icon: "video-display".into(),
                })
            }
            Choice::Window(id) => {
                let (window, app) = (desktop.windows.get(&id)?, apps.of_window(id));
                let name = app.map_or_else(|| words::UNKNOWN_APP.into(), |app| plain(&app.name));
                let title = text::one_line(&window.title);
                let icon = app.map(|app| app.icon.clone()).unwrap_or_default();
                let title = if title.is_empty() { name.clone() } else { title.into() };
                Some(Item { choice, title, about: name, icon })
            }
        };
        choices(desktop, question.kinds).into_iter().filter_map(item).collect()
    }

    /// It is not on the screen any more.
    fn is_closed(&mut self, cx: &mut Context<Self>) {
        if let (Some((question, _)), Some((output, area))) = (&self.shown, self.marked.take()) {
            let serial = question.serial;
            self.desktop.update(cx, |desktop, cx| {
                desktop.choose_area(serial, output, area);
                desktop.answer_to_share(serial, Answer::Allow, cx);
            });
        }
        // Whatever else closed it, that was no answer.
        self.shown = None;
        self.follow(cx);
    }

    fn answer(&mut self, answer: Answer, cx: &mut Context<Self>) {
        let Some((question, _)) = &self.shown else { return };
        if answer == Answer::Allow && !self.is_ready() {
            return;
        }
        let (serial, chosen) = (question.serial, self.chosen.clone());
        self.desktop.update(cx, |desktop, cx| {
            if self.remembers && answer == Answer::Allow {
                desktop.remember_share(serial);
            }
            for choice in chosen.all().iter().filter(|_| answer == Answer::Allow) {
                match choice {
                    Choice::Display(output) => desktop.choose_display(serial, *output),
                    Choice::Window(window) => desktop.choose_window(serial, *window),
                }
            }
            desktop.answer_to_share(serial, answer, cx);
        });
        self.surface.iter().for_each(Surface::close);
    }

    fn press(&mut self, choice: Choice, cx: &mut Context<Self>) {
        let several = self.shown.as_ref().is_some_and(|(question, _)| question.several);
        self.chosen.press(choice, several);
        cx.notify();
    }

    /// Something is pressed, whatever it is. It goes no further when the user can have meant it for the app.
    fn pressed(&mut self, cx: &mut Context<Self>) {
        if !self.read.pressed() {
            cx.stop_propagation();
        }
    }

    fn key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        match event.keystroke.key.as_str() {
            "escape" => self.answer(Answer::Closed, cx),
            // All of the display, for who has no pointer.
            "enter" if self.is_marked() => self.mark(Point::default(), Point::default(), window, cx),
            "up" => window.focus_prev(cx),
            "down" => window.focus_next(cx),
            _ if focus::step(event, Look::of(cx).desktop.is_rtl(), window, cx) => {}
            _ => return,
        }
        cx.stop_propagation();
    }

    /// Whether the open question is one for which the user marks something.
    fn is_marked(&self) -> bool {
        self.shown.as_ref().is_some_and(|(question, _)| marks(question))
    }

    /// The user has marked from here to there. It goes to the compositor when the dialog is off the screen.
    fn mark(&mut self, from: Point<Pixels>, to: Point<Pixels>, window: &Window, cx: &mut Context<Self>) {
        let Some((question, _)) = &self.shown else { return };
        let room = window.viewport_size();
        let pair = |at: Point<Pixels>| (f64::from(at.x), f64::from(at.y));
        let area = match question.purpose {
            SharePurpose::Colour => [f64::from(to.x), f64::from(to.y), 1., 1.],
            _ => marked(pair(from), pair(to), (room.width.into(), room.height.into())),
        };
        let output = window.display(cx).and_then(|display| self.desktop.read(cx).output(display.id(), cx));
        self.marked = output.map(|(id, _)| (id, area));
        self.surface.iter().for_each(Surface::close);
    }

    fn size(&self, window: &Window, cx: &App) -> Size<Pixels> {
        let outputs = self.desktop.read(cx).outputs.values().map(|output| output.size);
        if self.is_marked() {
            let on =
                window.display(cx).and_then(|display| Some(self.desktop.read(cx).output(display.id(), cx)?.1.size));
            let (width, height) = on.or_else(|| outputs.clone().next()).unwrap_or_default();
            return size(px(width as f32), px(height as f32));
        }
        let lowest = outputs.map(|(_, height)| height).min().unwrap_or_default();
        let style = Look::of(cx).desktop.on(window);
        let is_plain = self.shown.as_ref().is_some_and(|(question, _)| is_plain(question));
        let rows = (!is_plain).then_some(self.items.len());
        size(WIDTH, look::height(&self.texts(), rows, self.has_switch(), px(lowest as f32), &style, window))
    }

    /// Whether a yes can be given now.
    fn is_ready(&self) -> bool {
        !self.chosen.is_empty() || self.shown.as_ref().is_some_and(|(question, _)| is_plain(question))
    }

    fn has_switch(&self) -> bool {
        self.shown.as_ref().is_some_and(|(question, _)| question.can_be_remembered)
    }

    /// The switch, if the question has it.
    fn remember(&mut self, style: &Style, window: &Window, cx: &mut Context<Self>) -> Option<Stateful<Div>> {
        if !self.has_switch() {
            return None;
        }
        let now = style.time();
        let at = self.knob.sample((), px(if self.remembers { 100. } else { 0. }), now);
        if now.is_some_and(|now| self.knob.moving(now)) {
            window.request_animation_frame();
        }
        let presses = cx.listener(|sharing, _, _, cx| {
            if sharing.read.is_taken() {
                sharing.remembers = !sharing.remembers;
                cx.notify();
            }
        });
        Some(look::remember(at / px(100.), self.remembers, &self.switch, style, window).on_click(presses))
    }

    fn texts(&self) -> dialog::Texts {
        let Some((question, app)) = &self.shown else { return Default::default() };
        let has = |kind| question.kinds.contains(kind);
        let control =
            |start| words::control(start, has(ShareKind::Keyboard), has(ShareKind::Pointer), has(ShareKind::Touch));
        let (title, text) = match question.purpose {
            SharePurpose::Control if is_plain(question) => (words::CONTROL, control(words::CONTROL_ALONE)),
            SharePurpose::Control => (words::CONTROL, control(words::CONTROL_AND_SHARE)),
            SharePurpose::Capture => (words::CAPTURE, words::CAPTURE_TEXT.into()),
            _ if question.several => (words::SHARE, words::SHARE_SEVERAL.into()),
            _ => (words::SHARE, words::SHARE_ONE.into()),
        };
        [title.into(), app.clone(), text]
    }

    /// Has the compositor put the windows into the picture, from the commit on that this frame ends with.
    fn cut(&mut self, whole: Size<Pixels>, faces: &[(u32, Bounds<Pixels>)]) {
        let whole = Bounds { origin: Point::default(), size: whole };
        let part = |kind, target, place: Bounds<Pixels>| Part {
            target,
            ..Part::new(kind, Driver::Track, place.size, vec![(0, Stop::picture(place))])
        };
        let faces = faces.iter().map(|(window, place)| part(Kind::Preview, *window, *place));
        let parts: Vec<_> = match self.is_marked() {
            true => Vec::new(),
            false => [part(Kind::Frame, 0, whole), part(Kind::Picture, 0, whole)].into_iter().chain(faces).collect(),
        };
        if let Some(surface) = self.surface.as_ref().filter(|_| self.parts != parts) {
            parts::set(surface.role(), &parts);
            self.parts = parts;
        }
    }

    fn list(&mut self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let style = Look::of(cx).desktop.on(window);
        let faces = look::Faces::default();
        let rows = self.items.iter().zip(&self.rows).enumerate().map(|(i, (item, focus))| {
            let (choice, several) = (item.choice, self.shown.as_ref().is_some_and(|(question, _)| question.several));
            let presses = cx.listener(move |sharing, _, _, cx| {
                if sharing.read.is_taken() {
                    sharing.press(choice, cx);
                }
            });
            look::row(i, item, (self.chosen.has(choice), several), focus, &faces, &style, window, cx).on_click(presses)
        });
        let list = look::list(rows.collect::<Vec<_>>(), &self.scroll);
        let list = list.on_scroll(cx.listener(|_, _, _, cx| cx.notify()));
        let remember = self.remember(&style, window, cx);
        let is_control = self.shown.as_ref().is_some_and(|(question, _)| question.purpose == SharePurpose::Control);
        let buttons = [false, true].map(|yes| {
            let answers = cx.listener(move |sharing, _, _, cx| {
                if sharing.read.is_taken() {
                    sharing.answer(if yes { Answer::Allow } else { Answer::Deny }, cx);
                }
            });
            let label = if !yes {
                words::CANCEL
            } else if is_control {
                words::ALLOW
            } else {
                words::SHARE_YES
            };
            let button = dialog::button(label, &self.buttons[usize::from(yes)], &style, window, answers);
            if yes && !self.is_ready() { look::off(button) } else { button }
        });
        let (sharing, scroll, room) = (cx.entity(), self.scroll.clone(), window.viewport_size());
        let cut = canvas(
            |_, _, _| {},
            move |_, (), _, cx| {
                let seen = faces.seen(scroll.bounds());
                sharing.update(cx, |sharing, _| sharing.cut(room, &seen));
            },
        );
        let list = (!self.shown.as_ref().is_some_and(|(question, _)| is_plain(question))).then_some(list);
        look::card(self.texts(), list, remember, buttons, &style).child(cut.absolute().size_0())
    }

    fn marking(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let style = Look::of(cx).desktop.on(window);
        let is_colour = self.shown.as_ref().is_some_and(|(question, _)| question.purpose == SharePurpose::Colour);
        let mark =
            self.mark.filter(|_| !is_colour).map(|(from, to)| Bounds::from_corners(from.min(&to), from.max(&to)));
        let room = window.viewport_size();
        let sharing = cx.entity();
        let cut = canvas(|_, _, _| {}, move |_, (), _, cx| sharing.update(cx, |sharing, _| sharing.cut(room, &[])));
        let app = self.shown.as_ref().map(|(_, app)| app.clone()).unwrap_or_default();
        look::marking(app, if is_colour { words::PICK_COLOUR } else { words::MARK_AREA }, mark, &style)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|sharing, event: &MouseDownEvent, _, cx| {
                    if sharing.read.is_taken() {
                        sharing.mark = Some((event.position, event.position));
                        cx.notify();
                    }
                }),
            )
            .on_mouse_move(cx.listener(|sharing, event: &MouseMoveEvent, _, cx| {
                if let Some((_, to)) = &mut sharing.mark {
                    *to = event.position;
                    cx.notify();
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|sharing, event: &MouseUpEvent, window, cx| {
                    if let Some((from, _)) = sharing.mark.take() {
                        sharing.mark(from, event.position, window, cx);
                    }
                }),
            )
            .child(cut.absolute().size_0())
    }
}

impl Render for Sharing {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let content = if self.is_marked() {
            self.marking(window, cx).into_any_element()
        } else {
            self.list(window, cx).into_any_element()
        };
        div()
            .id("sharing")
            .size_full()
            .track_focus(&self.all)
            .capture_key_down(cx.listener(|sharing, _, _, cx| sharing.pressed(cx)))
            .capture_any_mouse_down(cx.listener(|sharing, _, _, cx| sharing.pressed(cx)))
            .on_key_down(cx.listener(|sharing, event, window, cx| sharing.key(event, window, cx)))
            .child(content)
    }
}
