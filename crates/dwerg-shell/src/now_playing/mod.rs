//! Now Playing: what plays, as an item of the bar and in a panel that opens from it. A port of the Now Playing extension for
//! GNOME. `docs/design/now-playing/spec.md` has its sizes, colours and times.

mod hint;
mod moving;
mod piece;
mod row;
mod sheet;
mod spectrum;

use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use dwerg_services::{
    bus,
    media::{
        Bus, Channels, Command, Event, Player, Players, Press,
        apple::Apple,
        carry_out,
        cover::{self as still, Cover},
        follow,
        spectrum::Heights,
    },
};
use dwerg_ui::{
    gpui::{
        App, AppContext, Bounds, Context, DisplayId, Div, Entity, Font, FontWeight, Hsla, ParentElement, Pixels,
        RenderImage, Rgba, SharedString, Styled, Task, TextRun, Window, div, font, img, px, white,
    },
    style::Style,
};
use image::{Frame, RgbaImage};
use nd_adwaita::{Glyph, button::STROKE, glyph, ring};
use nd_icons::Icon;
use nd_theme::color::mix;

pub(crate) use row::width;

use self::{
    hint::Hint,
    moving::Moving,
    piece::{Kind, Piece, Sources},
    row::Row,
    sheet::Sheet,
    spectrum::Spectrum,
};
use crate::{apps::Apps, look::Look, model::Desktop, sound::Sound, surface::Surface};

/// The name of the panel among the popups, which a key can open too.
pub(crate) const NAME: &str = "now-playing";

/// How far Adwaita Sans goes up and down from its base, in parts of its size.
const ABOVE: f32 = 0.969;
const BELOW: f32 = 0.242;

const NOTE: Glyph = Glyph::symbolic(Icon::Music, "audio-x-generic-symbolic");

/// Where the bar of a display has room for the item.
#[derive(Clone)]
pub(crate) struct Seat {
    pub bar: Surface,
    pub rect: Bounds<Pixels>,
    pub ground: Ground,
    /// What the item leaves free in its middle, where it lies around a notch.
    pub gap: Option<Bounds<Pixels>>,
}

impl Seat {
    /// What the panel hangs from.
    fn hook(&self) -> Bounds<Pixels> {
        self.gap.unwrap_or(self.rect)
    }

    fn is_as(&self, other: &Self) -> bool {
        (self.rect, self.ground, self.gap) == (other.rect, other.ground, other.gap)
    }
}

/// The bar that something stands over.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Ground {
    pub has_notch: bool,
    pub height: Pixels,
}

impl Ground {
    /// Its style of the moment.
    fn style(self, window: &Window, cx: &App) -> Style {
        Look::of(cx).bar(self.has_notch).clone().with_bar_height(Some(self.height)).on(window)
    }
}

/// How far the item goes out to the sides of a notch without its button: at the start, and at the end.
pub(crate) fn beside(style: &Style) -> [Pixels; 2] {
    [piece::COVER, piece::BARS.0].map(|wide| style.em(wide) + style.em(row::GAP))
}

/// What plays, for all that shows it.
#[derive(Default)]
pub struct NowPlaying {
    players: Players,
    pub(crate) wanted: dwerg_settings::NowPlaying,
    bus: Option<Bus>,
    cover: Option<Cover>,
    /// How many there were, so that each has a number.
    covers: usize,
    /// Where the player on show has its cover, and whether one is being fetched.
    address: String,
    fetches: bool,
    pictures: Pictures,
    /// What finds the covers that move.
    apple: Option<Arc<Mutex<Apple>>>,
    /// Whether it may ask for them.
    looks_up: Arc<AtomicBool>,
    seats: HashMap<DisplayId, Seat>,
    /// Where the panel is open, and where an item was pressed last and by which means.
    open: Option<DisplayId>,
    pressed: Option<(DisplayId, bool)>,
    /// Where the pointer is on an item.
    hovered: Option<DisplayId>,
    /// When real time stopped, and how much has passed on the test clock since.
    still: Option<(Instant, Duration)>,
    /// How high the bars are whatever is heard.
    bars: Option<Heights>,
}

impl NowPlaying {
    /// Follows the players of the session, for as long as the shell runs. Covers that move are kept in a folder.
    pub fn start(channels: Channels, covers: Option<PathBuf>, cx: &mut App) -> Entity<Self> {
        let looks_up = Arc::<AtomicBool>::default();
        let apple = covers.map(|folder| Arc::new(Mutex::new(Apple::new(folder, looks_up.clone()))));
        let playing = cx.new(|_| Self { apple, looks_up, ..Self::default() });
        playing.update(cx, |_, cx| {
            cx.spawn(async move |playing, cx| {
                let run = async {
                    let bus = bus::session().await?;
                    playing.update(cx, |playing, _| playing.bus = Some(bus.clone())).ok();
                    let mut cx = cx.clone();
                    let hear = |event| {
                        playing.update(&mut cx, |playing, cx| playing.hear(event, cx)).ok();
                    };
                    follow(&bus, &channels, hear).await
                };
                if let Err(error) = run.await {
                    tracing::error!("no players: {error}");
                }
            })
            .detach();
        });
        playing
    }

    /// Has the time of a track stay where the player says it is and the bars at these heights, for a test's pictures.
    pub fn stand_still(&mut self, bars: Heights) {
        (self.still, self.bars) = (Some((Instant::now(), Duration::ZERO)), Some(bars));
    }

    /// One step from a test's clock, with the sound and the moving cover at that time.
    pub fn step(&mut self, elapsed: Duration, bars: Heights, picture: RgbaImage, cx: &mut Context<Self>) {
        self.still = self.still.map(|(at, _)| (at, elapsed));
        self.bars = Some(bars);
        if let Some(cover) = self.cover.as_mut() {
            cover.picture = picture;
            self.covers += 1;
            self.pictures.clear(cx);
        }
        cx.notify();
    }

    /// How far into the track a player is.
    fn position(&self, player: &Player) -> Duration {
        // The player can answer a fresh request for its position while the film clock stands still.
        match self.still {
            Some((at, elapsed)) => player.position(at) + elapsed,
            None => player.position(Instant::now()),
        }
    }

    fn hear(&mut self, event: Event, cx: &mut Context<Self>) {
        self.players.hear(event, Instant::now());
        self.look_for_cover(cx);
        cx.notify();
    }

    /// The player on show.
    pub(crate) fn current(&self) -> Option<&Player> {
        self.players.current()
    }

    /// On which display the panel is open.
    pub(crate) fn open_on(&self) -> Option<DisplayId> {
        self.open
    }

    /// An item is pressed, which is about to open the panel or to close it.
    pub(crate) fn pressed(&mut self, display: DisplayId, by_key: bool) {
        self.pressed = Some((display, by_key));
    }

    /// The panel has opened. Returns whether that was with the keyboard, which `by_key` says when no item was pressed.
    fn opened(&mut self, by_key: bool, desktop: &Entity<Desktop>, cx: &mut Context<Self>) -> bool {
        let (display, by_key) = match self.pressed.take() {
            Some((display, by_key)) => (Some(display), by_key),
            None => (desktop.read(cx).popup_display(cx), by_key),
        };
        self.open = display;
        self.tell(self.players.ask_position(), cx).detach();
        cx.notify();
        by_key
    }

    fn closed(&mut self, cx: &mut Context<Self>) {
        (self.open, self.pressed) = (None, None);
        cx.notify();
    }

    /// Shows it in another way.
    pub(crate) fn set(&mut self, wanted: &dwerg_settings::NowPlaying, cx: &mut Context<Self>) {
        self.looks_up.store(wanted.moving_covers, Ordering::Relaxed);
        if self.wanted != *wanted {
            self.wanted = wanted.clone();
            cx.notify();
        }
    }

    /// The pointer is on the item of a display, or not on that.
    pub(crate) fn hover(&mut self, display: DisplayId, is_on: bool, cx: &mut Context<Self>) {
        if is_on != (self.hovered == Some(display)) {
            self.hovered = is_on.then_some(display);
            cx.notify();
        }
    }

    /// Has the item in another place on a display, or in none.
    pub(crate) fn sit(&mut self, display: DisplayId, seat: Option<Seat>, cx: &mut Context<Self>) {
        match (self.seats.get(&display), &seat) {
            (None, None) => return,
            (Some(before), Some(seat)) if before.is_as(seat) => return,
            _ => {}
        }
        match seat {
            Some(seat) => drop(self.seats.insert(display, seat)),
            None => drop(self.seats.remove(&display)),
        }
        cx.notify();
    }

    /// The media keys use the same player and capabilities as the panel, even when it is closed.
    pub(crate) fn media_key(&mut self, action: &str, cx: &mut Context<Self>) {
        let press = match action {
            "media-play" => Press::PlayPause,
            "media-pause" => Press::Pause,
            "media-stop" => Press::Stop,
            "media-previous" => Press::Previous,
            "media-next" => Press::Next,
            _ => return,
        };
        self.press(press, cx);
    }

    /// Does what a button is for.
    fn press(&mut self, press: Press, cx: &mut Context<Self>) {
        let command = self.players.press(press, Instant::now());
        self.tell(command, cx).detach();
        cx.notify();
    }

    /// Has Cider ask the user for permission. Where it is too old for that, Settings take the key that the user makes.
    fn connect(&mut self, apps: &Entity<Apps>, cx: &mut Context<Self>) {
        self.raise(apps, cx);
        let Some(command) = self.players.press(Press::Connect, Instant::now()) else { return };
        let player = command.player().to_owned();
        let (told, apps) = (self.tell(Some(command), cx), apps.clone());
        cx.spawn(async move |playing, cx| {
            told.await;
            playing
                .update(cx, |playing, cx| {
                    if playing.players.wants_key(&player) {
                        apps.update(cx, |apps, cx| apps.setting("cider", false, cx));
                    }
                })
                .ok();
        })
        .detach();
        cx.notify();
    }

    /// Goes to the player's window.
    fn raise(&mut self, apps: &Entity<Apps>, cx: &mut Context<Self>) {
        let Some(player) = self.current().cloned() else { return };
        if !apps.update(cx, |apps, cx| apps.raise(&player, cx)) {
            self.press(Press::Raise, cx);
        }
    }

    fn select(&mut self, player: Option<String>, cx: &mut Context<Self>) {
        self.players.select(player);
        self.look_for_cover(cx);
        cx.notify();
    }

    fn tell(&self, command: Option<Command>, cx: &mut Context<Self>) -> Task<()> {
        let (Some(command), Some(bus)) = (command, self.bus.clone()) else { return Task::ready(()) };
        cx.spawn(async move |playing, cx| {
            let hear = |event| {
                playing.update(cx, |playing, cx| playing.hear(event, cx)).ok();
            };
            carry_out(&bus, command, hear).await;
        })
    }

    /// Fetches the cover of what is on show. The one before stays until this one is there. One at a time, since a server
    /// that does not answer keeps a thread.
    fn look_for_cover(&mut self, cx: &mut Context<Self>) {
        let address = self.current().map_or("", Player::art_url);
        if address == self.address {
            return;
        }
        self.address = address.to_owned();
        if std::mem::replace(&mut self.fetches, true) {
            return;
        }
        cx.spawn(async move |playing, cx| {
            loop {
                let Ok(address) = playing.read_with(cx, |playing, _| playing.address.clone()) else { return };
                let from = address.clone();
                let fetched = cx.background_spawn(async move { (!from.is_empty()).then(|| still::load(&from)) }).await;
                let cover = fetched.and_then(|cover| {
                    cover.inspect_err(|error| tracing::warn!("a cover can not be shown: {error}")).ok()
                });
                let show = |playing: &mut Self, cx: &mut Context<Self>| {
                    let is_wanted = playing.address == address;
                    if is_wanted {
                        playing.fetches = false;
                        playing.show(cover, cx);
                    }
                    is_wanted
                };
                if playing.update(cx, show).unwrap_or(true) {
                    return;
                }
            }
        })
        .detach();
    }

    fn show(&mut self, cover: Option<Cover>, cx: &mut Context<Self>) {
        self.cover = cover;
        self.covers += 1;
        self.pictures.clear(cx);
        cx.notify();
    }

    /// The cover for a square of this size, if there is one.
    fn picture(&mut self, side: Pixels, scale: f32) -> Option<Arc<RenderImage>> {
        let cover = self.cover.as_ref()?;
        Some(self.pictures.at(side, scale, |side| cover.at(side)))
    }

    /// The colour of the cover, or nothing when it has none.
    fn accent(&self) -> Option<Hsla> {
        let accent = self.cover.as_ref().map(|cover| cover.accent).filter(|accent| *accent != still::WHITE)?;
        let [r, g, b] = accent.map(|part| f32::from(part) / 255.);
        Some(Rgba { r, g, b, a: 1. }.into())
    }
}

/// A cover as large as it is shown, by its side in pixels of a display, and whether it was asked for.
#[derive(Default)]
struct Pictures(HashMap<u32, (Arc<RenderImage>, bool)>);

impl Pictures {
    fn at(&mut self, side: Pixels, scale: f32, make: impl FnOnce(u32) -> RgbaImage) -> Arc<RenderImage> {
        let side = (side.as_f32() * scale).round() as u32;
        let (picture, is_shown) = self.0.entry(side).or_insert_with(|| (drawable(make(side)), true));
        *is_shown = true;
        picture.clone()
    }

    /// Has one ready before it is asked for.
    fn keep(&mut self, side: u32, picture: RgbaImage) {
        self.0.insert(side, (drawable(picture), false));
    }

    /// Those that were asked for.
    fn sides(&self) -> Vec<u32> {
        self.0.iter().filter(|(_, (_, is_shown))| *is_shown).map(|(side, _)| *side).collect()
    }

    fn clear(&mut self, cx: &mut App) {
        for (_, (picture, _)) in self.0.drain() {
            cx.drop_image(picture, None);
        }
    }
}

fn drawable(mut picture: RgbaImage) -> Arc<RenderImage> {
    // GPUI has them blue first.
    picture.pixels_mut().for_each(|pixel| pixel.0.swap(0, 2));
    Arc::new(RenderImage::new(vec![Frame::new(picture)]))
}

/// What to show of the cover in a square of this size: the picture that it is at when it moves.
fn cover(
    playing: &Entity<NowPlaying>,
    moving: &Entity<Moving>,
    side: Pixels,
    scale: f32,
    cx: &mut App,
) -> Option<Arc<RenderImage>> {
    let picture = moving.update(cx, |moving, _| moving.picture(side, scale));
    picture.or_else(|| playing.update(cx, |playing, _| playing.picture(side, scale)))
}

/// The surfaces of it. They are made when something plays for the first time, and kept then.
pub(crate) struct Views {
    playing: Entity<NowPlaying>,
    desktop: Entity<Desktop>,
    apps: Entity<Apps>,
    spectrum: Entity<Spectrum>,
    moving: Entity<Moving>,
    rows: HashMap<DisplayId, (Entity<Row>, [Entity<Piece>; 2])>,
    /// Only on displays with a notch.
    hints: HashMap<DisplayId, Entity<Hint>>,
    sheet: Option<Entity<Sheet>>,
}

impl Views {
    pub fn new(
        playing: Entity<NowPlaying>,
        desktop: Entity<Desktop>,
        apps: Entity<Apps>,
        sound: Entity<Sound>,
        cx: &mut Context<Self>,
    ) -> Self {
        cx.observe(&playing, |views, _, cx| views.follow(cx)).detach();
        let spectrum = cx.new(|cx| Spectrum::new(playing.clone(), desktop.clone(), sound, cx));
        let moving = cx.new(|cx| Moving::new(playing.clone(), spectrum.clone(), cx));
        Self { playing, desktop, apps, spectrum, moving, rows: HashMap::new(), hints: HashMap::new(), sheet: None }
    }

    fn follow(&mut self, cx: &mut Context<Self>) {
        let displays: Vec<_> = cx.displays().iter().map(|display| display.id()).collect();
        self.rows.retain(|display, _| displays.contains(display));
        self.hints.retain(|display, _| displays.contains(display));
        if self.playing.read(cx).current().is_none() {
            return;
        }
        let seats = self.playing.read(cx).seats.clone();
        for (display, seat) in seats {
            if seat.gap.is_some() && !self.hints.contains_key(&display) && displays.contains(&display) {
                match hint::open(display, &seat, self.playing.clone(), self.desktop.clone(), cx) {
                    Ok(hint) => drop(self.hints.insert(display, hint)),
                    Err(error) => tracing::error!("no title under the notch: {error:#}"),
                }
            }
            if self.rows.contains_key(&display) || !displays.contains(&display) {
                continue;
            }
            let row = row::open(display, seat.clone(), self.playing.clone(), self.desktop.clone(), cx);
            let of =
                Sources { playing: self.playing.clone(), moving: self.moving.clone(), spectrum: self.spectrum.clone() };
            let mut piece = |kind| piece::open(kind, display, &seat, of.clone(), cx);
            let all = row.and_then(|row| Ok((row, [piece(Kind::Cover)?, piece(Kind::Bars)?])));
            match all {
                Ok(all) => drop(self.rows.insert(display, all)),
                Err(error) => tracing::error!("what plays is not in the bar: {error:#}"),
            }
        }
        if self.sheet.is_none() {
            let sheet = sheet::open(
                self.playing.clone(),
                self.moving.clone(),
                self.desktop.clone(),
                self.apps.clone(),
                self.spectrum.clone(),
                cx,
            );
            match sheet {
                Ok(sheet) => self.sheet = Some(sheet),
                Err(error) => tracing::error!("no panel for what plays: {error:#}"),
            }
        }
    }
}

/// How a cover is shown.
struct Frames {
    side: Pixels,
    radius: Pixels,
    /// The side of the icon in place of a cover.
    note: Pixels,
    behind: Hsla,
    ink: Hsla,
}

/// The cover, or an icon in its place.
fn framed(picture: Option<Arc<RenderImage>>, Frames { side, radius, note, behind, ink }: Frames, style: &Style) -> Div {
    let grid = style.shell.look.grid;
    let square = div().relative().flex_none().size(side).rounded(radius).bg(behind);
    match picture {
        Some(picture) => {
            let line = px(1. / grid.scale());
            let edge = ring::outline(grid, white().opacity(0.09), radius, -line, line);
            square.child(img(picture).size(side).rounded(radius)).child(edge)
        }
        None => square.flex().items_center().justify_center().child(glyph(NOTE, note, ink, STROKE)),
    }
}

/// Text of a size in parts of the shell's own.
#[derive(Clone, Copy)]
struct Text {
    size: f32,
    weight: FontWeight,
}

impl Text {
    const fn new(size: f32, weight: FontWeight) -> Self {
        Self { size, weight }
    }

    /// The height of its lines. As in GNOME what is above the base and what is below it are whole pixels of a display each.
    fn line(self, style: &Style) -> Pixels {
        let grid = style.shell.look.grid.scale();
        let size = (style.shell.look.text_size * self.size).as_f32() * grid;
        px(((ABOVE * size).ceil() + (BELOW * size).ceil()) / grid)
    }

    fn on(self, element: Div, style: &Style) -> Div {
        element
            .font_family(style.font())
            .text_size(style.shell.look.text_size * self.size)
            .line_height(self.line(style))
            .font_weight(self.weight)
    }

    /// How many lines a text takes at this width.
    fn lines(self, text: &SharedString, wide: Pixels, style: &Style, window: &Window) -> usize {
        let size = style.shell.look.text_size * self.size;
        let run = TextRun {
            len: text.len(),
            font: Font { weight: self.weight, ..font(style.font()) },
            color: style.shell.text,
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let lines = window.text_system().shape_text(text.clone(), size, &[run], Some(wide), None);
        lines.map_or(1, |lines| lines.iter().map(|line| line.wrap_boundaries().len() + 1).sum())
    }
}

/// Whether the text of a surface is dark, so that the surface is light.
fn is_dark(ink: Hsla) -> bool {
    let Rgba { r, g, b, .. } = ink.to_rgb();
    0.2126 * r + 0.7152 * g + 0.0722 * b < 128. / 255.
}

/// The cover's colour in the text's, as much of it as reads well.
fn tinted(accent: Option<Hsla>, ink: Hsla, share: f32) -> Hsla {
    accent.map_or(ink, |accent| mix(ink, accent, share))
}

/// A time as a player shows it.
fn clock(time: Duration) -> String {
    let seconds = time.as_secs();
    let (hours, minutes, seconds) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
    match hours {
        0 => format!("{minutes}:{seconds:02}"),
        _ => format!("{hours}:{minutes:02}:{seconds:02}"),
    }
}

#[cfg(test)]
mod tests {
    use dwerg_ui::gpui::rgb;

    use super::*;

    #[test]
    fn a_time_has_hours_only_when_it_needs_them() {
        let clocks = [0, 9, 83, 600, 3599, 3600, 36_125].map(|seconds| clock(Duration::from_secs(seconds)));
        assert_eq!(clocks, ["0:00", "0:09", "1:23", "10:00", "59:59", "1:00:00", "10:02:05"]);
    }

    /// The fills that `docs/design/now-playing/spec.md` has for the test's cover.
    #[test]
    fn a_covers_colour_goes_into_the_texts_as_in_the_extension() {
        let accent = Some(rgb(0xeb663c).into());
        let near = |ink: u32, share, wanted: [f32; 3]| {
            let Rgba { r, g, b, .. } = tinted(accent, rgb(ink).into(), share).to_rgb();
            for (ours, theirs) in [r, g, b].into_iter().zip(wanted) {
                assert!((ours * 255. - theirs).abs() < 1.5, "{ours} {theirs}");
            }
        };
        near(0xffffff, 0.48, [245., 182., 161.]);
        near(0x222226, 0.27, [88., 52., 44.]);
        assert!(is_dark(rgb(0x222226).into()) && !is_dark(white()));
    }
}
