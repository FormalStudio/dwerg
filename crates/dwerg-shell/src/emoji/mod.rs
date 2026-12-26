//! The picker for emoji and characters. It opens at the caret of the app that has the focus, gets the keys and types into it.

mod habits;
mod list;
mod table;
mod tones;
mod view;

use std::{
    path::PathBuf,
    time::{Duration, SystemTime},
};

use dwerg_services::clock;
use dwerg_ui::{
    caret_popup::{Lines, RADIUS},
    gpui::{App, AppContext, Context, Entity, Pixels, Point, ScrollDelta, ScrollEvent, Task, TouchPhase},
};
use wayland_client::WEnum;

use crate::{
    look::Look,
    model::Desktop,
    surface::{
        InputMethod, KeyState, Modifiers, Placement, Purpose, Role, State, Surface, SurfaceEvent, SurfaceOptions,
        TypingEvent, Way, open_for_app, open_surface,
    },
};
use habits::Habits;
use list::{COLUMNS, LINES, List, Place, SECTIONS, Step};
use tones::{TONES, Tones};
use view::Measures;

/// The surface, as the compositor knows it.
const NAME: &str = "emoji";
/// A press as long as this asks for the skin tones.
const LONG_PRESS: Duration = Duration::from_millis(400);
/// How long it says that there was no app to type into.
const SAYS_COPIED: Duration = Duration::from_secs(1);

/// XKB's numbers of the keys that type nothing.
mod keys {
    pub const BACKSPACE: u32 = 0xff08;
    pub const TAB: u32 = 0xff09;
    pub const ENTER: u32 = 0xff0d;
    pub const ESCAPE: u32 = 0xff1b;
    pub const LEFT: u32 = 0xff51;
    pub const UP: u32 = 0xff52;
    pub const RIGHT: u32 = 0xff53;
    pub const DOWN: u32 = 0xff54;
    pub const PAGE_UP: u32 = 0xff55;
    pub const PAGE_DOWN: u32 = 0xff56;
    pub const SHIFT: [u32; 2] = [0xffe1, 0xffe2];
    pub const ALT: [u32; 2] = [0xffe9, 0xffea];
    const TAB_BACK: u32 = 0xfe20;
    const PAD_ENTER: u32 = 0xff8d;
    const PAD_LEFT: u32 = 0xff96;
    const PAD_PAGE_DOWN: u32 = 0xff9b;

    /// The key of the same name that is not on the number pad.
    pub fn plain(sym: u32) -> u32 {
        match sym {
            TAB_BACK => TAB,
            PAD_ENTER => ENTER,
            PAD_LEFT..=PAD_PAGE_DOWN => sym - PAD_LEFT + LEFT,
            sym => sym,
        }
    }
}

/// The picker. It is there from the start, and each time it has closed it is drawn as it opens the next time.
pub struct Picker {
    desktop: Entity<Desktop>,
    surface: Option<Surface>,
    method: Option<InputMethod>,
    /// Where the habits are kept.
    file: Option<PathBuf>,
    habits: Habits,
    /// Whether they are others than those in the file.
    learned: bool,
    saving: Option<Task<()>>,
    /// The one of the table's that the desktop is in.
    language: usize,

    typed: String,
    list: List,
    lines: Lines,
    tones: Option<Tones>,
    /// Stays open after an emoji was chosen.
    pinned: bool,
    shift: bool,
    alt: bool,

    /// The window that had the focus when it opened, or nothing while it is closed.
    opened_for: Option<Option<u32>>,
    /// Whether the app has a field that takes text by itself.
    has_field: bool,
    /// Whether that is one for a password, of which nothing is remembered.
    is_secret: bool,
    /// It closes when it is known what became of the last text.
    leaves: bool,
    /// The last one went to the clipboard, which is said for a while.
    copied: Option<Task<()>>,

    /// Where the pointer was seen last. It was there already when it opened, so only the next place is a move.
    pointer: Option<Point<Pixels>>,
    press: Option<Task<()>>,
    /// The press was long, so its end is no click.
    was_long: bool,
}

/// Seconds since 1970.
fn seconds() -> u64 {
    SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map_or(0, |time| time.as_secs())
}

/// The language of the table that this locale is in, or English.
fn language(locale: &str) -> usize {
    match locale.split('_').next() {
        Some("es") => 1,
        Some("nl") => 2,
        _ => 0,
    }
}

/// Makes the picker. The compositor opens it. What the user chooses is kept in `file`.
pub fn open(desktop: Entity<Desktop>, file: Option<PathBuf>, cx: &mut App) -> anyhow::Result<Entity<Picker>> {
    let text = file.as_ref().map(std::fs::read_to_string).and_then(|read| match read {
        Ok(text) => Some(text),
        Err(error) => {
            if error.kind() != std::io::ErrorKind::NotFound {
                tracing::warn!("what emoji were used is not known: {error}");
            }
            None
        }
    });
    let picker = cx.new(|cx| {
        cx.observe(&desktop, |picker: &mut Picker, desktop, cx| {
            // It types for the window it was opened for, and for no other.
            if picker.opened_for.is_some_and(|window| window != desktop.read(cx).focus) {
                picker.close();
            }
        })
        .detach();
        let mut picker = Picker {
            desktop,
            surface: None,
            method: None,
            file,
            habits: text.as_deref().map(Habits::read).unwrap_or_default(),
            learned: false,
            saving: None,
            language: language(&clock::locale(|name| std::env::var(name).ok()).to_string()),
            typed: String::new(),
            list: List::default(),
            lines: Lines::default(),
            tones: None,
            pinned: false,
            shift: false,
            alt: false,
            opened_for: None,
            has_field: false,
            is_secret: false,
            leaves: false,
            copied: None,
            pointer: None,
            press: None,
            was_long: false,
        };
        picker.fill();
        picker
    });
    let size = Measures::of(&Look::of(cx).desktop).size;
    let options = SurfaceOptions { role: Role::Popup, name: NAME.into(), display: None, size };
    let (view, heard) = (picker.clone(), picker.downgrade());
    let listener = move |event, cx: &mut App| {
        heard.update(cx, |picker, cx| picker.hear(event, cx)).ok();
    };
    let surface = open_surface(cx, options, listener, move |_, _| view)?;
    surface.role().set_radius(RADIUS.into());
    surface.role().set_placement(Placement::Caret);
    let heard = picker.downgrade();
    let method = surface.input_method(cx, move |event, cx| {
        heard.update(cx, |picker, cx| picker.hear_typing(event, cx)).ok();
    });
    picker.update(cx, |picker, _| (picker.surface, picker.method) = (Some(surface), method));
    Ok(picker)
}

impl Picker {
    /// Has the size that the style gives it.
    pub fn measure(&self, cx: &mut App) {
        let Some(surface) = self.surface.clone() else { return };
        cx.defer(move |cx| {
            let wanted = Measures::of(&Look::of(cx).desktop).size;
            let done = surface.window().update(cx, |_, window, _| {
                if window.viewport_size() != wanted {
                    window.resize(wanted);
                }
            });
            if let Err(error) = done {
                tracing::debug!("the emoji picker is gone: {error}");
            }
        });
    }

    /// Opens for a button of an app, if the user pressed that.
    pub fn open_for_app(&self, token: String, cx: &mut App) {
        if let Some(surface) = &self.surface {
            open_for_app(surface, token, cx);
        }
    }

    fn close(&self) {
        self.surface.iter().for_each(Surface::close);
    }

    fn time(cx: &App) -> Option<f64> {
        Look::of(cx).desktop.time()
    }

    fn hear(&mut self, event: SurfaceEvent, cx: &mut Context<Self>) {
        match event {
            SurfaceEvent::Update(serial) => self.surface.iter().for_each(|surface| surface.ready(serial)),
            // It has the picture that it opens with.
            SurfaceEvent::Opened(_) => return self.opened_for = Some(self.desktop.read(cx).focus),
            SurfaceEvent::Closed(_) => {
                self.opened_for = None;
                (self.press, self.copied) = (None, None);
            }
            SurfaceEvent::Settled(State::Closed) => {
                self.typed.clear();
                (self.pinned, self.shift, self.alt, self.leaves) = (false, false, false, false);
                self.pointer = None;
                self.save(cx);
                self.fill();
            }
            _ => return,
        }
        cx.notify();
    }

    fn hear_typing(&mut self, event: TypingEvent, cx: &mut Context<Self>) {
        match event {
            TypingEvent::Field { active, purpose } => {
                self.has_field = active != 0;
                self.is_secret = matches!(purpose, WEnum::Value(Purpose::Password | Purpose::Pin));
            }
            TypingEvent::Key { keysym, text, modifiers, state: WEnum::Value(state), .. } => {
                let modifiers = Modifiers::from_bits_truncate(modifiers.into());
                let held = (self.shift, self.alt);
                self.key(keys::plain(keysym), &text, modifiers, state, cx);
                if state != KeyState::Released || held != (self.shift, self.alt) {
                    cx.notify();
                }
            }
            TypingEvent::Committed { way: WEnum::Value(Way::Copied) } => {
                self.copied = Some(cx.spawn(async move |picker, cx| {
                    cx.background_executor().timer(SAYS_COPIED).await;
                    let done = picker.update(cx, |picker, cx| {
                        picker.copied = None;
                        if picker.leaves {
                            picker.close();
                        }
                        cx.notify();
                    });
                    drop(done);
                }));
                cx.notify();
            }
            TypingEvent::Committed { .. } if self.leaves => self.close(),
            _ => {}
        }
    }

    /// Writes the habits down, after what is written already.
    fn save(&mut self, cx: &Context<Self>) {
        let Some(file) = self.file.clone().filter(|_| std::mem::take(&mut self.learned)) else { return };
        let (text, before) = (self.habits.text(), self.saving.take());
        self.saving = Some(cx.background_spawn(async move {
            if let Some(before) = before {
                before.await;
            }
            if let Err(error) = habits::save(&file, &text) {
                tracing::error!("what emoji were used is not saved in {}: {error}", file.display());
            }
        }));
    }

    /// Has the list show what fits the text, or everything there is.
    fn fill(&mut self) {
        let now = seconds();
        self.list = if self.typed.is_empty() {
            List::whole(&self.habits.most_used(now), self.language)
        } else {
            List::found(&table::search(&self.typed, |emoji| self.habits.points(emoji, now)))
        };
        self.tones = None;
        self.lines.jump(0);
    }

    fn write(&mut self, change: impl FnOnce(&mut String)) {
        change(&mut self.typed);
        self.fill();
    }

    fn key(&mut self, sym: u32, text: &str, modifiers: Modifiers, state: KeyState, cx: &mut Context<Self>) {
        let is_down = state != KeyState::Released;
        // What is held is told as it was before the key itself.
        let held = |of: [u32; 2], modifier| if of.contains(&sym) { is_down } else { modifiers.contains(modifier) };
        self.shift = held(keys::SHIFT, Modifiers::Shift);
        self.alt = held(keys::ALT, Modifiers::Alt);
        if !is_down {
            return;
        }
        let is_first = state == KeyState::Pressed;
        if self.tones.is_some() {
            return self.key_of_tones(sym, is_first, cx);
        }
        let ctrl = modifiers.contains(Modifiers::Ctrl);
        let step = match sym {
            keys::DOWN if self.alt => return self.open_tones(cx),
            keys::LEFT => Some(Step::Left),
            keys::RIGHT => Some(Step::Right),
            keys::UP => Some(Step::Up),
            keys::DOWN => Some(Step::Down),
            keys::PAGE_UP => Some(Step::PageUp),
            keys::PAGE_DOWN => Some(Step::PageDown),
            _ => None,
        };
        if let Some(step) = step {
            self.list.step(step);
            let first = self.lines.target().round() as usize;
            let to = self.list.reveal(first);
            if to != first {
                self.lines.jump(to);
            }
            return;
        }
        match sym {
            keys::TAB => {
                let at = self.section(self.lines.target()).unwrap_or_default();
                self.go(if self.shift { at + SECTIONS - 1 } else { at + 1 } % SECTIONS, cx);
            }
            keys::ENTER if is_first => self.choose(None, cx),
            keys::ESCAPE if is_first && self.typed.is_empty() => self.close(),
            keys::ESCAPE if is_first => self.write(String::clear),
            keys::BACKSPACE if ctrl => self.write(String::clear),
            keys::BACKSPACE if !self.typed.is_empty() => self.write(|typed| _ = typed.pop()),
            keys::BACKSPACE => self.method.iter().for_each(InputMethod::take_back),
            _ if !is_first && (ctrl || self.alt) => {}
            _ if ctrl && matches!(char::from_u32(sym), Some('p' | 'P')) => self.pinned = !self.pinned,
            _ if self.alt => {
                let digit = char::from_u32(sym).and_then(|key| key.to_digit(10)).filter(|digit| *digit > 0);
                let Some(digit) = digit else { return };
                let at = Place { line: self.numbered(), cell: digit as usize - 1 };
                if self.list.get(at).is_some() {
                    self.list.at = at;
                    self.choose(None, cx);
                }
            }
            // A space before the first letter looks for nothing.
            _ if text.is_empty() || self.typed.is_empty() && text.trim().is_empty() => {}
            _ => self.write(|typed| typed.push_str(text)),
        }
    }

    fn key_of_tones(&mut self, sym: u32, is_first: bool, cx: &mut Context<Self>) {
        let Some(tones) = &mut self.tones else { return };
        match sym {
            keys::LEFT | keys::RIGHT => tones.step(sym == keys::RIGHT),
            keys::UP | keys::DOWN if tones.of.get().is_two() => tones.person = usize::from(sym == keys::DOWN),
            keys::ENTER if is_first => {
                let at = tones.at;
                self.pick(at, cx);
            }
            keys::ESCAPE | keys::DOWN if is_first => self.tones = None,
            _ => {
                let digit = char::from_u32(sym).and_then(|key| key.to_digit(10));
                if let Some(digit) = digit.filter(|digit| (1..=u32::from(TONES)).contains(digit)) {
                    tones.at = tones.with(tones.person, digit as u8 - 1);
                }
            }
        }
    }

    /// The section in view when the list is here. What was found has none.
    fn section(&self, at: f64) -> Option<usize> {
        // One that is less than a pixel away is there.
        self.list.section((at + 0.02).floor() as usize)
    }

    /// The line whose cells have the numbers: the first that is whole in view.
    fn numbered(&self) -> usize {
        self.list.first_cells((self.lines.target() - 0.02).ceil() as usize)
    }

    /// Goes to a section.
    fn go(&mut self, section: usize, cx: &App) {
        if !self.typed.is_empty() {
            self.write(String::clear);
        }
        self.tones = None;
        let line = self.list.go(section);
        self.lines.go(line, Self::time(cx));
    }

    /// Types the selected one, with this tone or else its own.
    fn choose(&mut self, tone: Option<table::Tone>, cx: &mut Context<Self>) {
        let (Some(found), Some(method)) = (self.list.selected(), &self.method) else { return };
        let emoji = found.get().emoji;
        method.commit(found.get().toned(tone.unwrap_or_else(|| self.habits.tone(emoji))));
        self.tones = None;
        if !self.is_secret {
            if let Some(tone) = tone {
                self.habits.set_tone(emoji, tone);
            }
            self.habits.use_it(emoji, seconds());
            self.learned = true;
        }
        if !(self.pinned || self.shift) {
            // Without a field it is still to be said what became of the text.
            if self.has_field { self.close() } else { self.leaves = true }
        }
        cx.notify();
    }

    /// Types the emoji of the strip with this tone, which is its own from now on.
    fn pick(&mut self, tone: table::Tone, cx: &mut Context<Self>) {
        if self.tones.is_some() {
            self.choose(Some(tone), cx);
        }
    }

    /// Offers the skin tones of the selected one, if it has any.
    fn open_tones(&mut self, cx: &mut Context<Self>) {
        let of = self.list.selected().filter(|found| found.get().has_tones());
        self.tones = of.map(|of| Tones::new(of, self.habits.tone(of.get().emoji), Self::time(cx)));
        cx.notify();
    }

    /// The pointer is here.
    fn point(&mut self, at: Point<Pixels>, measures: &Measures, cx: &mut Context<Self>) {
        let moved = self.pointer.replace(at).is_some_and(|before| before != at);
        if !moved || self.tones.is_some() {
            return;
        }
        let (x, y) = ((at.x - measures.grid.x) / measures.cell, (at.y - measures.grid.y) / measures.cell);
        if !(0. ..COLUMNS as f32).contains(&x) || !(0. ..LINES as f32).contains(&y) {
            return;
        }
        let line = (self.lines.at(Self::time(cx)) + f64::from(y)) as usize;
        self.select(Place { line, cell: x as usize }, cx);
    }

    fn select(&mut self, at: Place, cx: &mut Context<Self>) {
        if self.list.at != at && self.list.get(at).is_some() {
            self.list.at = at;
            cx.notify();
        }
    }

    /// A button went down on a cell.
    fn press(&mut self, at: Place, cx: &mut Context<Self>) {
        self.was_long = false;
        if self.tones.is_some() {
            return;
        }
        self.select(at, cx);
        self.press = Some(cx.spawn(async move |picker, cx| {
            cx.background_executor().timer(LONG_PRESS).await;
            picker
                .update(cx, |picker, cx| {
                    picker.open_tones(cx);
                    // Of one that has none it is a click.
                    picker.was_long = picker.tones.is_some();
                })
                .ok();
        }));
    }

    /// And up again.
    fn click(&mut self, at: Place, cx: &mut Context<Self>) {
        self.press = None;
        if std::mem::take(&mut self.was_long) {
            return;
        }
        if self.tones.take().is_none() {
            self.select(at, cx);
            self.choose(None, cx);
        }
        cx.notify();
    }

    fn scroll(&mut self, event: &ScrollEvent, measures: &Measures, cx: &mut Context<Self>) {
        let (now, most) = (Self::time(cx), self.list.most());
        (self.tones, self.press) = (None, None);
        match event.delta {
            // With Shift held a wheel turns sideways, and that is held to insert several.
            ScrollDelta::Lines(by) => self.lines.turn(f64::from(-by.x - by.y), most, now),
            ScrollDelta::Pixels(_) if event.touch_phase == TouchPhase::Ended => self.lines.let_go(most, now),
            ScrollDelta::Pixels(by) => self.lines.follow(f64::from(-(by.x + by.y) / measures.cell), most, now),
        }
        cx.notify();
    }
}
