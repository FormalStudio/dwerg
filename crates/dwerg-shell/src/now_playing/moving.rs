//! The moving cover: whose it is, and which of its pictures is shown. The bar and the panel show the same one.

use std::{
    path::PathBuf,
    sync::Arc,
    time::{Duration, Instant},
};

use dwerg_services::media::{
    Player,
    apple::{self, Album},
    battery,
    film::Film,
};
use dwerg_ui::gpui::{AppContext, Context, Entity, Pixels, PowerMode, RenderImage, Task};
use fast_image_resize::{
    FilterType, PixelType, ResizeAlg, ResizeOptions, Resizer,
    images::{Image, ImageRef},
};
use image::RgbaImage;

use super::{
    NowPlaying, Pictures,
    spectrum::{Beat, STEP, Spectrum},
};

/// How long a track plays before its album is looked for, so that nothing is asked for one that is skipped.
const DELAY: Duration = Duration::from_millis(1500);
/// How long it is known whether the machine runs on battery.
const KNOWN: Duration = Duration::from_secs(5);

/// A film, and whether it is the one for the panel.
type Open = (bool, Film);

/// The moving cover of what plays.
pub(super) struct Moving {
    playing: Entity<NowPlaying>,
    spectrum: Entity<Spectrum>,
    album: Option<Album>,
    /// The file with it, or what looks for one.
    file: Option<PathBuf>,
    looks: Option<Task<()>>,
    /// The film, which is away while something is done with it.
    film: Option<Open>,
    works: Option<Task<()>>,
    /// The time of the picture on show and of the next one.
    shown: Duration,
    next: Duration,
    /// When its next picture is, and what wakes up for it while the bars do not move.
    due: Option<Instant>,
    ticks: Option<Task<()>>,
    /// Whether it holds still to save power, since when that is known, and what asks for it.
    saves: bool,
    asked: Option<Instant>,
    asks: Option<Task<()>>,
    /// The picture on show, and whether it is as large as the panel needs.
    picture: Option<(bool, Arc<RgbaImage>)>,
    pictures: Pictures,
    /// It keeps the memory that it needs beside a picture.
    resizer: Resizer,
    /// How many there were, so that each has a number.
    count: usize,
}

impl Moving {
    pub fn new(playing: Entity<NowPlaying>, spectrum: Entity<Spectrum>, cx: &mut Context<Self>) -> Self {
        cx.observe(&playing, |moving, _, cx| moving.follow(cx)).detach();
        cx.observe(&spectrum, |moving, _, cx| moving.go(cx)).detach();
        cx.subscribe(&spectrum, |moving, _, beat, cx| moving.beat(beat, cx)).detach();
        Self {
            playing,
            spectrum,
            album: None,
            file: None,
            looks: None,
            film: None,
            works: None,
            shown: Duration::ZERO,
            next: Duration::ZERO,
            due: None,
            ticks: None,
            saves: false,
            asked: None,
            asks: None,
            picture: None,
            pictures: Pictures::default(),
            resizer: Resizer::default(),
            count: 0,
        }
    }

    /// The number of the picture on show, or nothing while the cover does not move.
    pub fn number(&self) -> Option<usize> {
        self.picture.is_some().then_some(self.count)
    }

    /// The picture for a square of this size.
    pub fn picture(&mut self, side: Pixels, scale: f32) -> Option<Arc<RenderImage>> {
        let (_, picture) = self.picture.as_ref()?;
        Some(self.pictures.at(side, scale, |side| shrunk(&mut self.resizer, picture, side)))
    }

    /// Looks for the one of another album. The one of the same album goes on. Turned off, there is none of any album.
    fn follow(&mut self, cx: &mut Context<Self>) {
        let playing = self.playing.read(cx);
        let album = playing.current().filter(|_| playing.wanted.moving_covers).and_then(album);
        let name = |album: &Option<Album>| album.as_ref().map(|album| (album.artist.clone(), album.name.clone()));
        if name(&self.album) != name(&album) {
            self.album = album;
            (self.file, self.looks, self.film, self.works) = (None, None, None, None);
            (self.shown, self.next) = (Duration::ZERO, Duration::ZERO);
            self.show(None, cx);
            self.look(cx);
        }
        self.go(cx);
    }

    fn look(&mut self, cx: &mut Context<Self>) {
        let Some(apple) = self.playing.read(cx).apple.clone().filter(|_| self.album.is_some()) else { return };
        self.looks = Some(cx.spawn(async move |moving, cx| {
            cx.background_executor().timer(DELAY).await;
            // By now the player's own channel can have said which it is at Apple Music.
            let known = |moving: &Self, cx: &_| moving.playing.read(cx).current().and_then(album);
            let Ok(Some(album)) = moving.read_with(cx, known) else { return };
            match apple::find(apple, album).await {
                Ok(None) => {}
                Ok(file) => drop(moving.update(cx, |moving, cx| {
                    moving.file = file;
                    moving.go(cx);
                })),
                Err(error) => tracing::warn!("it is not known whether a cover moves: {error}"),
            }
        }));
    }

    fn moves(&self, cx: &Context<Self>) -> bool {
        self.spectrum.read(cx).moves && !self.saves
    }

    /// Has it hold still on battery with the power saver on, for it costs as much as all else that moves in the bar. This is
    /// called while something plays only, so nothing wakes up to ask.
    fn save(&mut self, cx: &mut Context<Self>) {
        if cx.power_mode() != PowerMode::LowPower {
            (self.saves, self.asked, self.asks) = (false, None, None);
            return;
        }
        let is_known = self.asked.is_some_and(|asked| asked.elapsed() < KNOWN);
        if is_known || self.asks.is_some() || self.file.is_none() || !self.spectrum.read(cx).moves {
            return;
        }
        self.asks = Some(cx.spawn(async move |moving, cx| {
            let saves = cx.background_spawn(battery::is_used()).await;
            let set = |moving: &mut Self, cx: &mut Context<Self>| {
                ended(&mut moving.asks);
                (moving.saves, moving.asked) = (saves, Some(Instant::now()));
                moving.go(cx);
            };
            moving.update(cx, set).ok();
        }));
    }

    /// Whether a picture of it is needed: while it moves, or once when the panel opens and has only the small one of the bar.
    fn needs(&self, cx: &Context<Self>) -> bool {
        let is_small = self.picture.as_ref().is_some_and(|(is_large, _)| !is_large);
        self.file.is_some() && (self.moves(cx) || self.is_large(cx) && is_small)
    }

    fn is_large(&self, cx: &Context<Self>) -> bool {
        self.playing.read(cx).open.is_some()
    }

    /// Sees to it that the next picture comes when it is time for it, or that nothing wakes up.
    fn go(&mut self, cx: &mut Context<Self>) {
        self.save(cx);
        if !self.needs(cx) {
            (self.due, self.ticks) = (None, None);
            if !self.is_large(cx) {
                // It takes much more memory than the one for the bar.
                if self.film.take_if(|(is_large, _)| *is_large).is_some() {
                    self.resizer = Resizer::default();
                }
            }
            return;
        }
        if self.works.is_some() {
            return;
        }
        if self.film.as_ref().is_none_or(|(is_large, _)| *is_large != self.is_large(cx)) {
            return self.open(cx);
        }
        let due = *self.due.get_or_insert_with(Instant::now);
        if self.spectrum.read(cx).is_stepping() {
            self.ticks = None;
        } else if self.ticks.is_none() {
            self.ticks = Some(cx.spawn(async move |moving, cx| {
                cx.background_executor().timer(due.saturating_duration_since(Instant::now())).await;
                let pass = |moving: &mut Self, cx: &mut Context<Self>| {
                    ended(&mut moving.ticks);
                    moving.pass(cx);
                };
                moving.update(cx, pass).ok();
            }));
        }
    }

    /// The bars have moved, or do not move any more.
    fn beat(&mut self, beat: &Beat, cx: &mut Context<Self>) {
        match beat {
            // The nearest of their steps does for it.
            Beat::Step if self.due.is_some_and(|due| due <= Instant::now() + STEP / 2) => self.pass(cx),
            Beat::Step if self.ticks.is_none() && !self.saves => {}
            Beat::Step | Beat::Rest => self.go(cx),
        }
    }

    fn open(&mut self, cx: &mut Context<Self>) {
        let (Some(file), is_large) = (self.file.clone(), self.is_large(cx)) else { return };
        self.works = Some(cx.spawn(async move |moving, cx| {
            let opens = async move { if is_large { Film::open(&file) } else { Film::open_small(&file) } };
            let film = cx.background_spawn(opens).await;
            let set = |moving: &mut Self, cx: &mut Context<Self>| {
                ended(&mut moving.works);
                match film {
                    Ok(film) => moving.film = Some((is_large, film)),
                    Err(error) => moving.fail(&error.to_string()),
                }
                moving.go(cx);
            };
            moving.update(cx, set).ok();
        }));
    }

    /// Has the next picture made and shows it.
    fn pass(&mut self, cx: &mut Context<Self>) {
        if self.works.is_some() || !self.needs(cx) {
            return;
        }
        let Some((is_large, mut film)) = self.film.take() else { return };
        let step = film.step;
        if self.moves(cx) {
            (self.shown, self.next) = (self.next, after(self.next, step, film.length));
        }
        let time = self.shown;
        // Counted from when it was due, so that the steps do not add up to a slower time.
        let now = Instant::now();
        self.due = Some((self.due.unwrap_or(now) + step).max(now));
        let (sides, mut resizer) = (self.pictures.sides(), std::mem::take(&mut self.resizer));
        self.works = Some(cx.spawn(async move |moving, cx| {
            let makes = async move {
                let picture = film.at(time).map(|picture| {
                    let ready = sides.into_iter().map(|side| (side, shrunk(&mut resizer, &picture, side)));
                    let ready: Vec<_> = ready.collect();
                    (picture, ready)
                });
                (film, resizer, picture)
            };
            let (film, resizer, picture) = cx.background_spawn(makes).await;
            let set = |moving: &mut Self, cx: &mut Context<Self>| {
                ended(&mut moving.works);
                moving.resizer = resizer;
                match picture {
                    Ok((picture, ready)) => {
                        moving.film = Some((is_large, film));
                        moving.show(Some((is_large, picture)), cx);
                        ready.into_iter().for_each(|(side, picture)| moving.pictures.keep(side, picture));
                    }
                    Err(error) => moving.fail(&error.to_string()),
                }
                moving.go(cx);
            };
            moving.update(cx, set).ok();
        }));
    }

    /// The last picture stays.
    fn fail(&mut self, error: &str) {
        tracing::warn!("a moving cover stopped: {error}");
        (self.file, self.film) = (None, None);
    }

    fn show(&mut self, picture: Option<(bool, Arc<RgbaImage>)>, cx: &mut Context<Self>) {
        if picture.is_none() && self.picture.is_none() {
            return;
        }
        self.picture = picture;
        self.count += 1;
        self.pictures.clear(cx);
        cx.notify();
    }
}

/// Lets go of the task that this is called from, which would end if it were dropped.
fn ended(task: &mut Option<Task<()>>) {
    if let Some(task) = task.take() {
        task.detach();
    }
}

/// The time of the next picture of a film that begins again after its end.
fn after(time: Duration, step: Duration, length: Duration) -> Duration {
    let next = time + step;
    if next + step / 2 > length { Duration::ZERO } else { next }
}

fn album(player: &Player) -> Option<Album> {
    let (artist, name) = (player.artist().to_owned(), player.album().to_owned());
    (!artist.is_empty() && !name.is_empty()).then(|| Album { artist, name, known: player.apple_album().cloned() })
}

fn shrunk(resizer: &mut Resizer, picture: &RgbaImage, side: u32) -> RgbaImage {
    let mut to = RgbaImage::new(side, side);
    let options = ResizeOptions::new().resize_alg(ResizeAlg::Convolution(FilterType::Bilinear)).use_alpha(false);
    let from = ImageRef::new(picture.width(), picture.height(), picture.as_raw(), PixelType::U8x4);
    let resized = from.map_err(|error| error.to_string()).and_then(|from| {
        let mut to = Image::from_slice_u8(side, side, &mut to, PixelType::U8x4).map_err(|error| error.to_string())?;
        resizer.resize(&from, &mut to, &options).map_err(|error| error.to_string())
    });
    if let Err(error) = resized {
        tracing::warn!("a moving cover has no picture of {side} pixels: {error}");
    }
    to
}
