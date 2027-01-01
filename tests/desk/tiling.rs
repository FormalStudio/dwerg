//! Windows that are laid out: a strip that goes past its output, and tiles that go to another place.

use dwerg_comp::control::{Command, Frame};
use dwerg_protocol::client::dwerg_desktop_v1::DwergDesktopV1;
use dwerg_test::{Cost, Desk, Image, budget, golden};
use wayland_protocols::xdg::shell::client::xdg_toplevel::ResizeEdge;

mod bar;
mod choice;
mod direction;
mod drops;
mod hands;
mod plugin;
mod said;
mod shown;
mod sizes;
mod swipes;

use crate::input::{keys::keys, press};
use crate::windows::{
    BLUE, GREEN, LEFT, RED, app,
    client::{App, Window},
    ms, rgba, shell,
};

const COLORS: [u32; 3] = [BLUE, GREEN, RED];
/// `suspended` among the states of a window.
const SUSPENDED: &str = "9, 0, 0, 0";

/// An app with windows that answer each size, and the shell, which can use any of them.
struct Tiles {
    desk: Desk,
    app: App,
    windows: Vec<Window>,
    /// How many sizes each one has answered, and its colour.
    drawn: Vec<(usize, u32)>,
    shell: App,
    model: DwergDesktopV1,
}

/// A settled desktop for the lock, with every window drawn at the size it was given.
pub(crate) fn arranged(layout: &str, count: usize) -> (Desk, App, Vec<Window>) {
    let Tiles { desk, app, windows, .. } = Tiles::new(&["640x480", "640x480"], layout, count);
    (desk, app, windows)
}

pub(crate) fn sizes(app: &App, window: &Window) -> Vec<(i32, i32)> {
    let told = app.told(&window.toplevel);
    let number = |told: &str, name: &str| {
        let rest = told.split_once(name).unwrap().1;
        rest.split([',', ' ']).next().unwrap().parse().unwrap()
    };
    let sizes = told.into_iter().filter(|told| told.starts_with("Configure {"));
    sizes.map(|told| (number(told, "width: "), number(told, "height: "))).collect()
}

impl Tiles {
    fn new(outputs: &[&str], layout: &str, count: usize) -> Self {
        Self::with(outputs, &format!("tiling.layout = \"{layout}\""), count)
    }

    /// Nothing is seen but what the apps drew.
    fn plain(outputs: &[&str], layout: &str, count: usize) -> Self {
        Self::with(outputs, &format!("tiling.layout = \"{layout}\"\nwindows.round-corners = false"), count)
    }

    fn with(outputs: &[&str], toml: &str, count: usize) -> Self {
        let desk = Desk::start(outputs);
        desk.control(&Command::Settings { toml: toml.into() });
        let mut shell = shell(&desk);
        let model = shell.shell.as_ref().unwrap().get_desktop(&shell.handle, ());
        shell.sync();
        let app = app(&desk);
        let mut tiles = Self { desk, app, windows: Vec::new(), drawn: Vec::new(), shell, model };
        (0..count).for_each(|_| tiles.open());
        tiles.rest();
        tiles
    }

    /// Opens a window, and draws all others in the sizes they get for it.
    fn open(&mut self) {
        let window = self.app.bare_window();
        self.windows.push(window);
        self.drawn.push((0, COLORS[self.drawn.len() % COLORS.len()]));
        self.answer();
    }

    /// Draws each window in the size it was asked for last.
    fn answer(&mut self) {
        self.app.sync();
        for (at, window) in self.windows.iter().enumerate() {
            let (sizes, (answered, color)) = (self.sizes(window), self.drawn[at]);
            if sizes.len() == answered {
                continue;
            }
            // The first one is acknowledged already.
            if sizes.len() > 1 {
                self.app.ack(&window.xdg);
            }
            // Nothing is asked of one that may choose.
            let size = *sizes.last().unwrap();
            self.app.paint(&window.surface, if size == (0, 0) { (300, 200) } else { size }, color);
            window.surface.commit();
            self.drawn[at].0 = sizes.len();
        }
        self.app.sync();
    }

    /// Every size that a window was sent, the last one at the end.
    fn sizes(&self, window: &Window) -> Vec<(i32, i32)> {
        sizes(&self.app, window)
    }

    /// How often each window was sent a size, and how many sizes there were in that.
    fn heard(&self) -> Vec<usize> {
        self.windows.iter().map(|window| self.sizes(window).len()).collect()
    }

    fn rest(&self) {
        self.desk.advance(ms(3_500));
    }

    /// The one that the shell heard of last, which has no window.
    fn next_workspace(&self) -> u32 {
        let last = self.shell.last(&self.model, "Workspace {").unwrap();
        last.split(['{', ',', ':']).nth(2).unwrap().trim().parse().unwrap()
    }

    fn use_window(&mut self, number: u32) {
        self.model.activate_window(number);
        self.shell.sync();
        self.app.sync();
    }

    /// Runs for a while with a frame every 16 ms, and gives the frames of an output.
    fn frames(&self, output: u32, time: u64) -> (Cost, Vec<Frame>) {
        let cost = self.desk.cost(|| (0..time / 16).for_each(|_| self.desk.advance(ms(16))));
        let frames = cost.frames.iter().filter(|frame| frame.output == output).cloned().collect();
        (cost, frames)
    }
}

/// Where a window is at rest: left, top, width and height.
fn place(desk: &Desk, number: u32) -> [f64; 4] {
    desk.report().places.iter().find(|(id, _)| *id == number).unwrap().1
}

/// Where a window is drawn in a frame, from its left to its right edge.
fn across(frame: &Frame, number: u32) -> Option<(f64, f64)> {
    let (_, [x, _, width, _]) = frame.places.iter().find(|(id, _)| *id == number)?;
    Some((*x, x + width))
}

#[test]
fn a_strip_moves_as_one_and_stays_on_its_output() {
    let mut tiles = Tiles::plain(&["640x400@60", "640x400@60"], "scrolling", 8);
    let other = tiles.desk.capture(2);
    let picture = tiles.desk.capture(1);
    assert_eq!([(100, 200), (400, 200)].map(|(x, y)| picture.at(x, y)), [6, 7].map(|at| rgba(COLORS[at % 3])));
    tiles.use_window(1);
    let begun = tiles.heard();
    let mut last = f64::NEG_INFINITY;
    let mut moments = 0;
    let cost = tiles.desk.cost(|| {
        for _ in 0..40 {
            tiles.desk.advance(ms(16));
            let picture = tiles.desk.capture(1);
            let row: Vec<_> = (0..640).map(|x| picture.at(x, 200)).collect();
            assert!(row.iter().all(|pixel| COLORS.map(rgba).contains(pixel)), "wallpaper between two columns");
            assert_eq!(tiles.desk.capture(2).pixels, other.pixels, "something of it is on the next output");
        }
    });
    for frame in cost.frames.iter().filter(|frame| frame.output == 1 && frame.changed) {
        let columns: Vec<_> = (1..=8).filter_map(|number| across(frame, number)).collect();
        assert!(columns.windows(2).all(|two| two[0].1 == two[1].0), "{columns:?}");
        let first =
            columns.first().unwrap().0 - 320. * (frame.places.iter().map(|(id, _)| *id).min().unwrap() - 1) as f64;
        assert!(first >= last, "it turns round: {last} {first}");
        (last, moments) = (first, moments + 1);
    }
    assert!(moments > 15, "{moments}");
    assert_eq!(place(&tiles.desk, 1), [0., 0., 320., 400.]);
    tiles.app.sync();
    let resized = tiles.windows.iter().zip(&begun).map(|(window, begun)| {
        let sizes = tiles.sizes(window);
        sizes[*begun..].iter().filter(|size| **size != sizes[begun - 1]).count()
    });
    budget!("2S", "sizes-while-a-strip-moves", resized.sum::<usize>() as u32);
    budget!("2S", "shell-commits-while-a-strip-moves", cost.commits());
    budget!("2S", "passes-while-a-strip-moves", cost.frames.iter().map(|frame| frame.passes).max().unwrap() as u32);
}

#[test]
fn a_new_column_draws_once_and_resizes_nobody() {
    let mut tiles = Tiles::new(&["1280x800"], "scrolling", 1);
    for count in 1..5 {
        let was = tiles.heard();
        tiles.open();
        let new = tiles.windows.last().unwrap();
        let sizes = tiles.sizes(new);
        assert_eq!(sizes[0], (640, 800));
        budget!("2S", "sizes-after-the-first-picture", sizes.iter().filter(|size| **size != sizes[0]).count() as u32);
        // How many other sizes than its last one each of the others was sent.
        let others = tiles.windows.iter().zip(was).map(|(window, was)| {
            let sizes = tiles.sizes(window);
            sizes[was - 1..].windows(2).filter(|two| two[0] != two[1]).count() as u32
        });
        let others: Vec<_> = others.collect();
        budget!("2S", "sizes-for-one-command", *others.iter().max().unwrap());
        if count == 1 {
            // The lone one filled the area.
            assert_eq!(others, [1]);
        } else {
            budget!("2S", "others-resized-by-a-column", others.iter().sum::<u32>());
        }
    }
}

#[test]
fn what_is_out_of_view_costs_nothing_until_it_comes_in() {
    let mut tiles = Tiles::new(&["1280x800@60"], "scrolling", 8);
    let states = |tiles: &mut Tiles, at: usize| {
        tiles.app.sync();
        tiles.app.last(&tiles.windows[at].toplevel, "Configure {").unwrap().contains(SUSPENDED)
    };
    assert_eq!([0, 5, 6, 7].map(|at| states(&mut tiles, at)), [true, true, false, false]);
    // One that wants to draw as often as it may.
    let first = tiles.windows[0].surface.clone();
    let draw = |app: &mut App| {
        let callback = first.frame(&app.handle, ());
        app.paint(&first, (640, 800), BLUE);
        first.commit();
        callback
    };
    let mut callback = draw(&mut tiles.app);
    let mut answers = 0;
    tiles.desk.control(&Command::Reset);
    for _ in 0..300 {
        tiles.desk.advance(ms(10));
        tiles.app.sync();
        if !tiles.app.told(&callback).is_empty() {
            answers += 1;
            callback = draw(&mut tiles.app);
        }
    }
    budget!("2S", "callbacks-out-of-view", (f64::from(answers) / 3.).round() as u32);
    let frames = tiles.desk.report().frames;
    budget!("2S", "frames-for-a-window-out-of-view", frames.iter().filter(|frame| frame.changed).count() as u32);
    // On the way back it draws before it is seen.
    tiles.use_window(1);
    tiles.desk.advance(ms(17));
    tiles.app.sync();
    assert!(!tiles.app.told(&callback).is_empty(), "it was not woken");
    tiles.desk.advance(ms(1_000));
    assert_eq!([0, 7].map(|at| states(&mut tiles, at)), [false, false]);
    tiles.desk.advance(ms(3_000));
    assert_eq!([0, 7].map(|at| states(&mut tiles, at)), [false, true]);
}

#[test]
fn a_dialog_goes_along_with_its_column() {
    let mut tiles = Tiles::new(&["1280x800@60"], "scrolling", 3);
    let dialog = tiles.app.bare_window();
    dialog.toplevel.set_parent(Some(&tiles.windows[2].toplevel));
    tiles.app.paint(&dialog.surface, (200, 100), GREEN);
    dialog.surface.commit();
    tiles.app.sync();
    tiles.rest();
    let by = place(&tiles.desk, 4)[0] - place(&tiles.desk, 3)[0];
    tiles.use_window(1);
    let (_, frames) = tiles.frames(1, 600);
    let mut seen = 0;
    for frame in &frames {
        if let (Some(column), Some(dialog)) = (across(frame, 3), across(frame, 4)) {
            assert_eq!(dialog.0 - column.0, by);
            seen += 1;
        }
    }
    assert!(seen > 3, "{seen}");
}

/// Its place is on the other display while its column is out of the picture there.
#[test]
fn a_dialog_that_goes_out_of_the_picture_is_not_on_the_display_beside_it() {
    let mut tiles = Tiles::new(&["1280x800@60", "1280x800@60"], "scrolling", 6);
    let dialog = tiles.app.bare_window();
    dialog.toplevel.set_parent(Some(&tiles.windows[5].toplevel));
    tiles.app.paint(&dialog.surface, (200, 100), GREEN);
    dialog.surface.commit();
    tiles.app.sync();
    tiles.rest();
    let other = tiles.desk.capture(2);
    let (mut there, mut out) = (false, false);
    for number in [5, 4, 3, 2, 1] {
        tiles.use_window(number);
        let (_, frames) = tiles.frames(2, 480);
        there |= frames.iter().any(|frame| across(frame, 7).is_some());
        let at = place(&tiles.desk, 7)[0];
        out |= (1280. ..2560.).contains(&at);
        assert!(tiles.desk.capture(2) == other, "{number}: it is on the other display, at {at}");
    }
    assert!(out, "no place of it was on the other display");
    assert!(!there);
}

#[test]
fn tiles_that_change_places_stay_side_by_side_on_the_way() {
    let mut tiles = Tiles::new(&["1280x800@60"], "scrolling", 3);
    tiles.use_window(1);
    tiles.rest();
    // The one at the left goes, and the others take its place in one piece.
    let gone = tiles.windows.remove(0);
    tiles.drawn.remove(0);
    gone.toplevel.destroy();
    gone.xdg.destroy();
    gone.surface.destroy();
    tiles.app.sync();
    let (_, frames) = tiles.frames(1, 600);
    let ways: Vec<_> = frames.iter().filter_map(|frame| Some((across(frame, 2)?, across(frame, 3)?))).collect();
    assert!(ways.iter().all(|(two, three)| two.1 == three.0 && two.1 - two.0 == 640.), "{ways:?}");
    assert!(ways.windows(2).filter(|two| two[0] != two[1]).count() > 10, "it jumped: {ways:?}");
    assert_eq!(ways.last().unwrap(), &((0., 640.), (640., 1280.)));
}

/// It goes with its strip like any other column, and nothing hears of a size for it.
#[test]
fn a_fullscreen_window_is_a_column_as_wide_as_the_output() {
    let mut tiles = Tiles::new(&["1280x800@60"], "scrolling", 3);
    tiles.windows[1].toplevel.set_fullscreen(None);
    tiles.answer();
    tiles.use_window(2);
    tiles.rest();
    assert_eq!(place(&tiles.desk, 2), [0., 0., 1280., 800.]);
    let picture = tiles.desk.capture(1);
    assert!([(1, 1), (1278, 798)].iter().all(|(x, y)| picture.at(*x, *y) == rgba(GREEN)));
    let heard = tiles.sizes(&tiles.windows[1]).last().copied();
    tiles.use_window(3);
    let (_, frames) = tiles.frames(1, 600);
    let ways: Vec<_> = frames.iter().filter_map(|frame| Some((across(frame, 2)?, across(frame, 3)?))).collect();
    assert!(ways.len() > 10 && ways.iter().all(|(full, next)| full.1 == next.0), "{ways:?}");
    tiles.use_window(2);
    tiles.rest();
    assert_eq!(place(&tiles.desk, 2), [0., 0., 1280., 800.]);
    assert_eq!(tiles.sizes(&tiles.windows[1]).last().copied(), heard);
}

#[test]
fn another_layout_takes_the_windows_over_and_gives_them_back() {
    let mut tiles = Tiles::new(&["1280x800@60"], "free", 3);
    let places = |tiles: &Tiles| [1, 2, 3].map(|number| place(&tiles.desk, number));
    let free = places(&tiles);
    let choose = |tiles: &mut Tiles, layout: &str| {
        tiles.desk.control(&Command::Settings { toml: format!("tiling.layout = \"{layout}\"") });
        tiles.answer();
        tiles.rest();
    };
    choose(&mut tiles, "dwindle");
    assert_eq!(places(&tiles), [[0., 0., 640., 800.], [640., 0., 640., 400.], [640., 400., 640., 400.]]);
    choose(&mut tiles, "scrolling");
    assert_eq!(places(&tiles).map(|place| place[2..].to_vec()), [[640., 800.]; 3]);
    choose(&mut tiles, "free");
    assert_eq!(places(&tiles), free);
}

/// The columns beyond a border that is pulled are pushed, without a hole or an overlap at any moment.
#[test]
fn a_pulled_column_pushes_the_ones_beside_it() {
    let mut tiles = Tiles::new(&["1280x800@60"], "scrolling", 3);
    tiles.use_window(1);
    tiles.rest();
    let pointer = |tiles: &Tiles, x| tiles.desk.control(&Command::Pointer { x, y: 400. });
    pointer(&tiles, 638.);
    tiles.desk.control(&Command::Button { code: LEFT, pressed: true });
    tiles.app.sync();
    let serial = tiles.app.serial(&tiles.app.pointer);
    tiles.windows[0].toplevel.resize(&tiles.app.seat, serial, ResizeEdge::Right);
    tiles.app.sync();
    for x in [598., 538., 500.] {
        pointer(&tiles, x);
        tiles.desk.frame();
        tiles.answer();
        tiles.answer();
        let (_, frames) = tiles.frames(1, 200);
        assert!(!frames.is_empty());
        for frame in frames {
            let (one, two) = (across(&frame, 1).unwrap(), across(&frame, 2).unwrap());
            assert_eq!((one, two.0, two.1 - two.0), ((0., x + 2.), x + 2., 640.));
        }
    }
    tiles.desk.control(&Command::Button { code: LEFT, pressed: false });
}

#[test]
fn between_two_workspaces_no_column_goes_past_its_own() {
    for axis in ["horizontal", "vertical"] {
        let mut tiles = Tiles::with(
            &["1280x800@60"],
            &format!("tiling.layout = 'scrolling'\nworkspaces.scrolling-direction = '{axis}'"),
            6,
        );
        tiles.use_window(1);
        tiles.rest();
        tiles.model.activate_workspace(tiles.next_workspace());
        tiles.shell.sync();
        let mut between = 0;
        for _ in 0..40 {
            tiles.desk.advance(ms(16));
            let picture = tiles.desk.capture(1);
            let row: Vec<_> = (0..1280).map(|x| picture.at(x, 400)).collect();
            // The first two columns fill the view. The red one is beside them, where the next workspace comes in.
            assert!(!row.contains(&rgba(RED)), "a column lies over the next workspace");
            let edge = if axis == "horizontal" { row[1279] } else { picture.at(960, 799) };
            let visible =
                if axis == "horizontal" { row.contains(&rgba(GREEN)) } else { picture.at(960, 10) == rgba(GREEN) };
            between += usize::from(visible && edge != rgba(GREEN));
        }
        assert!(between > 5, "{axis} {between}");
    }
}

#[test]
fn a_strip_draws_what_is_in_view_and_at_rest_nothing() {
    let draws = |count| {
        let mut tiles = Tiles::new(&["1280x800@60"], "scrolling", count);
        tiles.use_window(1);
        tiles.rest();
        let rest = tiles.desk.cost(|| tiles.desk.advance(ms(10_000)));
        assert_eq!(rest.passes(), 0, "{:?}", rest.frames);
        tiles.use_window(2);
        tiles.use_window(3);
        let (_, frames) = tiles.frames(1, 640);
        frames.iter().map(|frame| frame.draws).max().unwrap()
    };
    // While it moves by one column three of them are in view. The others cost nothing.
    let (few, many) = (draws(3), draws(9));
    budget!("2S", "quads-out-of-view", many.saturating_sub(few) as u32);
}

#[test]
fn a_strip_goes_to_the_display_that_is_left_as_it_was() {
    let mut tiles = Tiles::new(&["1280x800@60", "1280x800@60"], "scrolling", 6);
    tiles.use_window(4);
    tiles.answer();
    tiles.rest();
    let (picture, begun) = (tiles.desk.capture(1), tiles.heard());
    for change in [Command::Disconnect { output: 1 }, Command::Connect { output: "1280x800@60".into() }] {
        tiles.desk.control(&change);
        tiles.answer();
        tiles.rest();
        assert!(tiles.desk.capture(2).pixels == picture.pixels, "{change:?}");
    }
    let resized = tiles.windows.iter().zip(&begun).filter(|(window, begun)| {
        let sizes = tiles.sizes(window);
        sizes[**begun..].iter().any(|size| *size != sizes[**begun - 1])
    });
    assert_eq!(resized.count(), 0, "it is as large");
}

#[test]
fn the_overview_has_every_column_and_they_fly_in_from_their_sides() {
    let mut tiles = Tiles::new(&["1280x800@60"], "scrolling", 6);
    tiles.use_window(3);
    tiles.rest();
    let before = place(&tiles.desk, 3);
    tiles.desk.control(&Command::Overview { view: 1 });
    let (_, frames) = tiles.frames(1, 800);
    // The view had 3 and 4. The others are seen first at the edge of their workspace, beside where the row ends.
    let first = |number| frames.iter().find(|frame| across(frame, number).is_some()).unwrap();
    let last = frames.last().unwrap();
    let edges = |frame, number| across(frame, number).unwrap();
    let (left, right) = (edges(last, 1).0, edges(last, 6).1);
    for (number, shown) in [(1, 3), (2, 3), (5, 4), (6, 4)] {
        let from = edges(first(number), number);
        assert!(if number < 3 { from.0 < left } else { from.1 > right }, "{number}: {from:?}");
        // The workspace gets smaller, which moves all of them, so how it moves shows beside one that was in view.
        let apart = |frame| (edges(frame, number).0 - edges(frame, shown).0).abs();
        let (begins, ends) = (apart(first(number)), apart(last));
        let width = edges(last, number).1 - edges(last, number).0;
        assert!(begins - ends >= width / 2., "{number} comes from {begins} to {ends} beside {shown}");
    }
    for (number, [x, y, width, height]) in &last.places {
        assert!(*x >= 0. && x + width <= 1280. && *y >= 0. && y + height <= 800., "{number} is not in the picture");
    }
    assert_eq!(last.places.len(), 6);
    tiles.desk.control(&Command::Overview { view: 0 });
    tiles.rest();
    assert_eq!(place(&tiles.desk, 3), before);
    assert_eq!(tiles.desk.capture(1).at(100, 400), rgba(COLORS[2]));
}

#[test]
fn how_a_strip_looks() {
    let mut tiles = Tiles::new(&["640x400@60"], "scrolling", 6);
    tiles.use_window(1);
    tiles.rest();
    let mut pictures = vec![tiles.desk.capture(1)];
    tiles.use_window(4);
    tiles.desk.advance(ms(112));
    pictures.push(tiles.desk.capture(1));
    tiles.rest();
    pictures.push(tiles.desk.capture(1));
    tiles.model.activate_workspace(tiles.next_workspace());
    tiles.shell.sync();
    tiles.desk.advance(ms(80));
    pictures.push(tiles.desk.capture(1));
    golden!("2S", "strip", Image::row(&pictures));
}
