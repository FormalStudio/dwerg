//! When frames are begun and seen, on a clock that stands still between steps: two outputs on one GPU that are planned
//! together, and what a hand that waits and a frame that was late make of it.

use std::time::Duration;

use dwerg_comp::control::{Command, Frame};
use dwerg_test::{Client, Desk, Role, ScriptedClient, Window};

const MS: u64 = 1_000_000;

/// Beginnings and moments shown of each output's frames while a client on both of them never rests.
fn frames(panel: &str, monitor: &str) -> [Vec<(u64, u64)>; 2] {
    let desk = Desk::start(&[panel, monitor]);
    let mut shell = desk.connect_as(Client::Shell);
    let bars = [0, 1].map(|output| shell.surface(Role::Panel, "", Some(output), (0, 32)));
    for step in 0..520 {
        let color = 0xff00_0000 | (step * 7919);
        bars.iter().for_each(|bar| shell.fill(bar, color));
        desk.advance(Duration::from_millis(1));
        if step == 20 {
            desk.control(&Command::Reset);
        }
    }
    let report = desk.report();
    [1, 2].map(|output| report.frames.iter().filter(|f| f.output == output).map(|f| (f.drawn_at, f.shown_at)).collect())
}

fn gaps(frames: &[(u64, u64)]) -> impl Iterator<Item = u64> {
    frames.windows(2).map(|pair| pair[1].1 - pair[0].1)
}

/// A frame takes half a millisecond of the thread and one and a half of the GPU.
fn never_on_the_gpu_together([a, b]: &[Vec<(u64, u64)>; 2]) -> bool {
    let gpu = |(drawn_at, _): &(u64, u64)| (drawn_at + MS / 2, drawn_at + 2 * MS);
    a.iter().map(gpu).all(|(start, end)| b.iter().map(gpu).all(|(from, to)| end <= from || to <= start))
}

#[test]
fn a_variable_panel_gives_way_to_a_fixed_monitor() {
    let frames = frames("640x480@120+vrr+takes=0.5x1.5", "640x480@144+takes=0.5x1.5");
    assert!(never_on_the_gpu_together(&frames), "{frames:?}");
    let [panel, monitor] = frames;
    let period = 1_000_000_000_000 / 144_000;
    assert!(monitor.len() >= 70, "{}", monitor.len());
    assert!(gaps(&monitor).all(|gap| gap == period), "a refresh was missed: {monitor:?}");
    assert!(panel.len() >= 55, "{}", panel.len());
    let shortest = 1_000_000_000_000 / 120_000;
    let uneven = gaps(&panel).filter(|gap| *gap != shortest).count();
    assert!(gaps(&panel).all(|gap| (shortest..=shortest + 2 * MS).contains(&gap)), "{panel:?}");
    assert!(uneven * 10 <= panel.len(), "{uneven} of {} frames were not in step", panel.len());
    let moved = panel.iter().filter(|(drawn_at, shown_at)| shown_at - drawn_at > 3 * MS).count();
    assert!(moved > 0, "no frame had to make room, so the test shows nothing");
}

#[test]
fn two_fixed_outputs_both_keep_their_rate() {
    let frames = frames("640x480@120+takes=0.5x1.5", "640x480@144+takes=0.5x1.5");
    assert!(never_on_the_gpu_together(&frames), "{frames:?}");
    for (frames, rate) in frames.iter().zip([120_000, 144_000]) {
        assert!(frames.len() >= rate as usize / 2000 - 2, "{} of {rate}", frames.len());
        assert!(gaps(frames).all(|gap| gap == 1_000_000_000_000 / rate), "a refresh was missed: {frames:?}");
    }
}

/// Frames of a window that draws at its callbacks, or every so many milliseconds, with something done beside it.
struct Watched {
    desk: Desk,
    client: ScriptedClient,
    window: Window,
    color: u32,
}

impl Watched {
    fn start(output: &str) -> Self {
        let desk = Desk::start(&[output]);
        let client = desk.connect();
        Self::over(desk, client)
    }

    fn over(desk: Desk, mut client: ScriptedClient) -> Self {
        let window = client.window("app", (200, 200), 0xff00_0000);
        desk.advance(Duration::from_secs(2));
        client.sync();
        desk.control(&Command::Reset);
        Self { desk, client, window, color: 0 }
    }

    fn draw(&mut self) {
        self.color += 7919;
        self.client.draw(&self.window.surface, (200, 200), 0xff00_0000 | self.color);
    }

    /// The frames since the last call, of a client that draws again as soon as it may.
    fn at_callbacks(&mut self, during: Duration) -> Vec<Frame> {
        let mut heard = self.client.heard.frames;
        self.draw();
        for _ in 0..during.as_micros() / 500 {
            self.desk.advance(Duration::from_micros(500));
            self.client.sync();
            if self.client.heard.frames > heard {
                heard = self.client.heard.frames;
                self.draw();
            }
        }
        self.frames()
    }

    /// The same of one that draws every 16 ms, like a video.
    fn at_60(&mut self, times: u32) -> Vec<Frame> {
        for _ in 0..times {
            self.draw();
            self.desk.advance(Duration::from_millis(16));
        }
        self.frames()
    }

    fn frames(&self) -> Vec<Frame> {
        let frames = self.desk.report().frames.into_iter().filter(|frame| frame.changed).collect();
        self.desk.control(&Command::Reset);
        frames
    }
}

const PANEL: &str = "640x480@120+vrr+steps+takes=0.2x0.5";

/// How old what a frame shows of a hand is when it is seen, at least, in milliseconds: the middle one of all.
fn age(frames: &[Frame]) -> f64 {
    let mut ages: Vec<_> = frames.iter().map(|frame| frame.seen_at - frame.drawn_at).collect();
    ages.sort_unstable();
    ages[ages.len() / 2] as f64 / MS as f64
}

#[test]
fn a_late_frame_takes_no_rate_from_a_client() {
    for output in [PANEL, "640x480@120+vrr+takes=0.2x0.5", "640x480@120+takes=0.2x0.5"] {
        let mut app = Watched::start(&format!("{output}+late=20"));
        let frames = app.at_callbacks(Duration::from_millis(500));
        let late: Vec<_> = frames.iter().filter(|frame| frame.seen_at > frame.shown_at).collect();
        assert_eq!(late.len(), 1, "{output}");
        assert!(frames.len() >= 57, "{output}: {} frames in half a second", frames.len());
    }
}

#[test]
fn a_frame_is_early_only_while_no_hand_waits() {
    let mut app = Watched::start(PANEL);
    let late = 1.7;
    let middle = |app: &mut Watched| age(&app.at_60(30));
    // As far before its step as it comes, up to 5 ms.
    let rests = middle(&mut app);
    assert!(rests > 3., "{rests}");
    for (pressed, code) in [(true, 17), (false, 17)] {
        app.desk.control(&Command::Key { code, pressed });
        let waits = middle(&mut app);
        assert!((waits - late).abs() < 0.1, "a key: {waits}");
    }
    app.at_60(10);
    let rests = middle(&mut app);
    assert!(rests > 3., "half a second after it: {rests}");
    // A key that is held for long is still held.
    app.desk.control(&Command::Button { code: 272, pressed: true });
    app.at_60(100);
    let held = middle(&mut app);
    assert!((held - late).abs() < 0.1, "a button: {held}");
    app.desk.control(&Command::Button { code: 272, pressed: false });
    app.at_60(40);
    app.desk.control(&Command::Pointer { x: 9., y: 9. });
    let moved = middle(&mut app);
    assert!((moved - late).abs() < 0.1, "the pointer: {moved}");
}

#[test]
fn a_frame_of_a_game_is_never_early() {
    for prepare in [(|_, window| window.toplevel.set_fullscreen(None)) as fn(&ScriptedClient, &Window), |_, window| {
        window.toplevel.set_app_id("steam_app_620".into())
    }] {
        let mut app = Watched::start(PANEL);
        prepare(&app.client, &app.window);
        app.at_60(60);
        let age = age(&app.at_60(30));
        assert!((age - 1.7).abs() < 0.1, "{age}");
    }
}

/// The overview shows the same however early its frames are begun, but what a hand does beside it does not.
#[test]
fn a_motion_is_early_only_while_no_hand_waits() {
    const SUPER: u32 = 125;
    for (moves, expected) in [(false, 8.3), (true, 1.7)] {
        let app = Watched::start(PANEL);
        for pressed in [true, false] {
            app.desk.control(&Command::Key { code: SUPER, pressed });
        }
        for step in 0..30 {
            if moves {
                app.desk.control(&Command::Pointer { x: 100. + f64::from(step), y: 100. });
            }
            app.desk.advance(Duration::from_millis(5));
        }
        let age = age(&app.frames());
        assert!((age - expected).abs() < 0.2, "{moves}: {age}");
    }
}

/// The panel counts its steps from the last picture that was another one.
#[test]
fn a_frame_that_changed_nothing_moves_no_step() {
    let desk = Desk::start(&[PANEL]);
    let mut client = desk.connect();
    // Each window opens in the middle, so nobody sees this one.
    let below = client.window("below", (100, 100), 0xff00_0000);
    let mut app = Watched::over(desk, client);
    let whole = app.client.compositor.create_region(&app.client.handle, ());
    whole.add(0, 0, 200, 200);
    app.window.surface.set_opaque_region(Some(&whole));
    for wait in [3, 7, 11, 13] {
        app.draw();
        app.desk.advance(Duration::from_millis(20));
        app.client.draw(&below.surface, (100, 100), 0xff00_ffff);
        app.desk.advance(Duration::from_millis(wait));
    }
    assert!(app.desk.report().frames.iter().any(|frame| !frame.changed), "the test shows nothing");
    let frames = app.frames();
    assert_eq!(frames.len(), 4);
    for pair in frames.windows(2) {
        let steps = (pair[1].seen_at - pair[0].seen_at) as f64 * 240. / 1e9;
        assert!((steps - steps.round()).abs() < 0.001, "{steps}");
    }
}

/// A fullscreen game that commits at these moments, in microseconds after a frame was seen, and what is seen of it.
fn plays(output: &str, commits: impl Iterator<Item = u64>) -> (Vec<u64>, Vec<Frame>) {
    let mut app = Watched::start(output);
    app.window.toplevel.set_app_id("steam_app_620".into());
    app.window.toplevel.set_fullscreen(None);
    // It never answers the size of the output, and is stretched to it for a second.
    app.at_60(70);
    let begin = app.desk.report().now;
    let mut committed = Vec::new();
    for at in commits {
        let now = app.desk.report().now;
        app.desk.advance(Duration::from_nanos((begin + at * 1000).saturating_sub(now)));
        app.draw();
        app.client.sync();
        committed.push(app.desk.report().now);
    }
    app.desk.advance(Duration::from_millis(30));
    (committed, app.frames())
}

#[test]
fn at_a_fixed_rate_a_game_is_shown_at_the_latch_and_no_second_frame_waits() {
    // Four times in a refresh of 10 ms, from right after the flip on.
    let commits = (0..50).flat_map(|n| [100, 2500, 5000, 7000].map(|at| 10_000 * n + at));
    let (committed, frames) = plays("640x480@100+takes=0.2x0.5", commits);
    assert!((50..=52).contains(&frames.len()), "{}", frames.len());
    assert!(age(&frames) < 2., "{}", age(&frames));
    let shown: Vec<_> = frames.iter().filter(|frame| frame.drawn_at > committed[3]).take(45).collect();
    for pair in shown.windows(2) {
        assert_eq!(pair[1].seen_at - pair[0].seen_at, 10 * MS);
        let newest = committed.iter().rev().find(|at| **at <= pair[1].drawn_at).unwrap();
        assert!(pair[1].seen_at - newest < 5 * MS, "an older picture was seen: {pair:?}");
    }
}

#[test]
fn at_a_variable_rate_a_game_is_shown_when_it_commits() {
    for (step, count) in [(10_000, 50), (5000, 100)] {
        let (committed, frames) = plays("640x480@240+vrr+takes=0.2x0.5", (1..=count).map(|n| n * step));
        assert_eq!(frames.len() as u64, count);
        for (frame, at) in frames.iter().zip(&committed) {
            assert_eq!(frame.drawn_at, *at, "a timer was between them");
        }
        assert!(
            gaps(&frames.iter().map(|f| (f.drawn_at, f.seen_at)).collect::<Vec<_>>()).all(|gap| gap == step * 1000)
        );
    }
}
