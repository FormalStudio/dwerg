//! FormalShell's Omarchy engine, linked as a library. One short-lived process owns each reveal.
//! ttfx 0.5.1 interns visuals for the lifetime of the process.
use clap::Parser;
use cosmic_text::{Attrs, Buffer, Color, Family, FontSystem, Metrics, Shaping, SwashCache};
use smithay::reexports::calloop::{LoopHandle, RegistrationToken, channel};
use std::{
    hash::{BuildHasher, RandomState},
    sync::mpsc,
    thread,
};
use std::{
    io::{self, Read, Write},
    process::{Child, Command, Stdio},
    sync::{Arc, Mutex},
};
use ttfx::{
    cli::Cli,
    engine::{
        ctx::{Clock, EngineCtx},
        effect::Effect,
    },
    utils::rng::Rng,
};

use super::art::GLYPHS;
use crate::{State, desktop::Pixels};

const NAMES: [&str; 37] = [
    "beams",
    "binarypath",
    "blackhole",
    "bouncyballs",
    "bubbles",
    "burn",
    "colorshift",
    "crumble",
    "decrypt",
    "errorcorrect",
    "expand",
    "fireworks",
    "highlight",
    "laseretch",
    "matrix",
    "middleout",
    "orbittingvolley",
    "overflow",
    "pour",
    "print",
    "rain",
    "randomsequence",
    "rings",
    "scattered",
    "slice",
    "slide",
    "smoke",
    "spotlights",
    "spray",
    "swarm",
    "sweep",
    "synthgrid",
    "thunderstorm",
    "unstable",
    "vhstape",
    "waves",
    "wipe",
];
pub(super) fn pick(previous: Option<&str>) -> &'static str {
    let count = NAMES.len() - usize::from(previous.is_some());
    let index = RandomState::new().hash_one(()) as usize % count;
    if Some(NAMES[index]) == previous { NAMES[count] } else { NAMES[index] }
}

pub(super) struct Cell {
    pub x: usize,
    pub y: usize,
    pub glyph: usize,
    pub color: [u8; 3],
}

pub(super) struct Banner {
    pub size: (u32, u32),
    pub cells: Vec<Cell>,
}
const SYMBOLS: &[u8] = b" .:+x*#@";

impl Banner {
    pub fn still(&self) -> Pixels {
        let mut pixels = Pixels { size: self.size, data: vec![0; (self.size.0 * self.size.1 * 4) as usize] };
        for cell in &self.cells {
            stamp(&mut pixels, cell.x, cell.y, cell.color, &GLYPHS[cell.glyph]);
        }
        pixels
    }

    fn input(&self) -> String {
        let columns = self.size.0 as usize / 6;
        let mut rows = vec![vec![b' '; columns]; self.size.1 as usize / 9];
        for cell in &self.cells {
            rows[cell.y / 9][cell.x / 6] = SYMBOLS[cell.glyph];
        }
        String::from_utf8(rows.join(&b'\n')).unwrap_or_default()
    }
}

fn stamp(pixels: &mut Pixels, x: usize, y: usize, color: [u8; 3], glyph: &[u8; 7]) {
    for (r, bits) in glyph.iter().enumerate() {
        for c in 0..5 {
            if bits & (1 << (4 - c)) != 0 {
                let at = ((y + r) * pixels.size.0 as usize + x + c) * 4;
                pixels.data[at..at + 4].copy_from_slice(&[color[0], color[1], color[2], 255]);
            }
        }
    }
}

// ttfx uses additional symbols (including kana and box drawing) during a reveal.
#[derive(Default)]
struct Glyphs {
    extra: std::collections::HashMap<char, [u8; 7]>,
    fonts: Option<FontSystem>,
    cache: Option<SwashCache>,
}
impl Glyphs {
    fn get(&mut self, c: char) -> [u8; 7] {
        if let Some(i) = SYMBOLS.iter().position(|&b| char::from(b) == c) {
            return GLYPHS[i];
        }
        if let Some(g) = self.extra.get(&c) {
            return *g;
        }
        let fonts = self.fonts.get_or_insert_with(FontSystem::new);
        let mut buffer = Buffer::new(fonts, Metrics::new(7., 7.));
        buffer.set_text(&c.to_string(), &Attrs::new().family(Family::Monospace), Shaping::Advanced, None);
        buffer.shape_until_scroll(fonts, false);
        let mut glyph = [0; 7];
        buffer.draw(
            fonts,
            self.cache.get_or_insert_with(SwashCache::new),
            Color::rgb(255, 255, 255),
            |x, y, _, _, ink| {
                if (0..5).contains(&x) && (0..7).contains(&y) && ink.a() > 55 {
                    glyph[y as usize] |= 1 << (4 - x)
                }
            },
        );
        self.extra.insert(c, glyph);
        glyph
    }

    // Only the engine's SGR output reaches here. User lettering was rasterized
    // into the eight ASCII symbols before passing through the engine.
    fn paint(&mut self, frame: &str, size: (u32, u32)) -> Pixels {
        let mut pixels = Pixels { size, data: vec![0; (size.0 * size.1 * 4) as usize] };
        parse(frame, (size.0 / 6, size.1 / 9), |x, y, c, color| {
            stamp(&mut pixels, x as usize * 6, y as usize * 9, color, &self.get(c))
        });
        pixels
    }
}

fn parse(frame: &str, size: (u32, u32), mut cell: impl FnMut(u32, u32, char, [u8; 3])) {
    let mut color = [255; 3];
    for (row, line) in frame.lines().take(size.1 as usize).enumerate() {
        let mut x = 0;
        let mut rest = line;
        while !rest.is_empty() && x < size.0 {
            if let Some((code, tail)) = rest.strip_prefix("\x1b[").and_then(|s| s.split_once('m')) {
                rest = tail;
                if code == "0" {
                    color = [255; 3]
                }
                if let Some(rgb) = code.strip_prefix("38;2;") {
                    let mut parts = rgb.split(';');
                    color = std::array::from_fn(|_| parts.next().and_then(|s| s.parse().ok()).unwrap_or(255));
                }
                continue;
            }
            let Some(c) = rest.chars().next() else { break };
            rest = &rest[c.len_utf8()..];
            if c != ' ' {
                cell(x, row as u32, c, color);
            }
            x += 1;
        }
    }
}

fn canvas(banner: &Banner) -> (u32, u32) {
    ((banner.size.0 / 6 + 16).max(64), (banner.size.1 / 9 + 8).max(20))
}

struct Animation {
    ctx: EngineCtx,
    effect: Box<dyn Effect>,
}
impl Animation {
    fn new(input: &str, (cols, rows): (u32, u32), name: &str, rng: Rng) -> Option<Self> {
        let cli = Cli::try_parse_from([
            "ttfx",
            "--canvas-width",
            &cols.to_string(),
            "--canvas-height",
            &rows.to_string(),
            "--anchor-canvas",
            "c",
            "--anchor-text",
            "c",
            "--ignore-terminal-dimensions",
            "--frame-rate",
            "60",
            "--terminal-background-color",
            "#000000",
            name,
        ])
        .ok()?;
        let mut ctx = EngineCtx::new(input, cli.terminal_config(), rng, Clock::virtual_with_frame_rate(60)).ok()?;
        let mut effect = cli.effect?.build_effect();
        effect.build(&mut ctx).ok()?;
        Some(Self { ctx, effect })
    }
    fn next(&mut self) -> Option<String> {
        self.effect.next_frame(&mut self.ctx)
    }
}

mod grid;
mod preview;
pub(super) use grid::{Frame, Grid};

const HELPER: &str = "--dwerg-ttfx";
const LIMIT: usize = 3600;

/// Private mode of the compositor and its headless test executable. The helper
/// never opens display devices or connects to the session. Only ASCII art goes in.
pub fn effect_process() -> io::Result<bool> {
    let mut args = std::env::args_os().skip(1);
    let mode = args.next();
    if mode.as_deref() == Some(std::ffi::OsStr::new("--dwerg-saver-preview")) {
        return preview::run();
    }
    if mode.as_deref() != Some(std::ffi::OsStr::new(HELPER)) {
        return Ok(false);
    }
    let mut bytes = Vec::new();
    io::stdin().take(16384).read_to_end(&mut bytes)?;
    let (name, size, input): (String, (u32, u32), String) = serde_json::from_slice(&bytes)?;
    if !NAMES.contains(&name.as_str())
        || !(64..=240).contains(&size.0)
        || !(20..=160).contains(&size.1)
        || input.lines().count() > 48
        || input.lines().any(|line| line.len() > 224 || !line.bytes().all(|b| SYMBOLS.contains(&b)))
    {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let mut anim = Animation::new(&input, size, &name, Rng::from_entropy()).ok_or(io::ErrorKind::InvalidData)?;
    let mut out = io::stdout().lock();
    for _ in 0..LIMIT {
        let Some(frame) = anim.next() else {
            // A zero length distinguishes normal completion from the frame limit or failure.
            out.write_all(&0u32.to_le_bytes())?;
            break;
        };
        out.write_all(&(frame.len() as u32).to_le_bytes())?;
        out.write_all(frame.as_bytes())?;
        out.flush()?;
    }
    Ok(true)
}

// Close a blocked reader as soon as the cover disappears. The reader thread
// owns the wait, so waking never waits for process exit.
struct Process(Mutex<Option<Child>>);
impl Process {
    fn stop(&self) {
        if let Ok(mut guard) = self.0.lock()
            && let Some(child) = guard.as_mut()
        {
            let _ = child.kill();
        }
    }
}
// This guard lives only on the reader thread, including all error paths.
struct Reap {
    process: Arc<Process>,
}
impl Drop for Reap {
    fn drop(&mut self) {
        let child = self.process.0.lock().unwrap_or_else(|e| e.into_inner()).take();
        if let Some(mut child) = child {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

fn play(
    owner: Reap,
    banner: &Banner,
    name: &str,
    asked: mpsc::Receiver<()>,
    grid: Grid,
    tell: channel::Sender<Frame>,
) -> io::Result<()> {
    #[cfg(feature = "test-control")]
    let short = std::env::var_os("DWERG_TEST_SHORT_EFFECT").is_some();
    #[cfg(not(feature = "test-control"))]
    let short = false;
    let name = if short { "decrypt" } else { name };
    let size = grid.size;
    if banner.cells.is_empty() || asked.recv().is_err() {
        return Ok(());
    }
    let (mut input, mut frames) = {
        let mut guard = owner.process.0.lock().map_err(|_| io::ErrorKind::BrokenPipe)?;
        let child = guard.as_mut().ok_or(io::ErrorKind::BrokenPipe)?;
        (child.stdin.take().ok_or(io::ErrorKind::BrokenPipe)?, child.stdout.take().ok_or(io::ErrorKind::BrokenPipe)?)
    };
    serde_json::to_writer(&mut input, &(name, size, banner.input()))?;
    drop(input);
    let mut glyphs = grid::Ink::new(grid);
    let mut shown = false;
    for index in 0..LIMIT {
        let mut len = [0; 4];
        if frames.read_exact(&mut len).is_err() {
            break;
        }
        let len = u32::from_le_bytes(len) as usize;
        if len == 0 {
            if shown {
                return Ok(());
            }
            break;
        }
        if len > 1024 * 1024 {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let mut bytes = vec![0; len];
        frames.read_exact(&mut bytes)?;
        let frame = glyphs.paint(std::str::from_utf8(&bytes).map_err(|_| io::ErrorKind::InvalidData)?);
        if !shown && index < 120 && !visible(&frame.pixels) {
            continue;
        }
        shown = true;
        if tell.send(frame).is_err() || asked.recv().is_err() {
            return Ok(());
        }
        if short {
            break;
        }
    }
    // A dense banner can outlast the frame budget. Always rest on readable lettering.
    if tell.send(grid.still(banner)).is_ok() {
        let _ = asked.recv();
    }
    Ok(())
}
fn visible(frame: &Pixels) -> bool {
    frame.data.as_chunks::<4>().0.iter().filter(|p| p[3] != 0).take(160).count() >= 160
}

pub(super) struct Player {
    ask: mpsc::SyncSender<()>,
    process: std::sync::Weak<Process>,
    handle: LoopHandle<'static, State>,
    token: RegistrationToken,
}
impl Drop for Player {
    fn drop(&mut self) {
        if let Some(process) = self.process.upgrade() {
            process.stop();
        }
        self.handle.remove(self.token);
    }
}
impl Player {
    pub fn next(&self) {
        let _ = self.ask.try_send(());
    }
    pub fn start(
        handle: LoopHandle<'static, State>,
        banner: std::sync::Arc<Banner>,
        name: &'static str,
        grid: Grid,
        reply: impl Fn(&mut State, Option<Frame>) + 'static,
    ) -> Option<Self> {
        let (ask, asked) = mpsc::sync_channel(1);
        let (tell, told) = channel::channel();
        // Launch alongside all other clients, before a worker can race a
        // private Wayland socket handoff. Cancellation can always see the child.
        let child = crate::process::start(
            Command::new("/proc/self/exe").arg(HELPER).stdin(Stdio::piped()).stdout(Stdio::piped()),
        )
        .ok()?;
        let owner = Reap { process: Arc::new(Process(Mutex::new(Some(child)))) };
        let process = Arc::downgrade(&owner.process);
        thread::Builder::new()
            .name("ttfx".into())
            .spawn(move || {
                if let Err(error) = play(owner, &banner, name, asked, grid, tell) {
                    tracing::debug!(%error,"the text effect ended");
                }
            })
            .ok()?;
        let token = handle
            .insert_source(told, move |event, (), state| match event {
                channel::Event::Msg(frame) => reply(state, Some(frame)),
                channel::Event::Closed => reply(state, None),
            })
            .ok()?;
        Some(Self { ask, handle, token, process })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::CommandFactory;

    #[test]
    fn all_upstream_effects_draw_the_banner() {
        let cli = Cli::command();
        let names = cli.get_subcommands().map(|c| c.get_name()).collect::<Vec<_>>();
        assert_eq!(names, NAMES);
        let banner = super::super::art::banner("Dwerg", 1);
        for name in NAMES {
            assert_ne!(pick(Some(name)), name);
            let size = canvas(&banner);
            let mut glyphs = Glyphs::default();
            let mut effect = Animation::new(&banner.input(), size, name, Rng::seeded(71)).unwrap();
            assert!(
                (0..120).filter_map(|_| effect.next()).any(|s| visible(&glyphs.paint(&s, (size.0 * 6, size.1 * 9)))),
                "{name}"
            );
        }
    }

    #[test]
    fn upstream_gradient_runs_and_resets_reach_the_pixels() {
        let frame = Glyphs::default().paint("\x1b[38;2;1;30;245m@\x1b[0m#", (12, 9));
        let ink = frame.data.as_chunks::<4>().0;
        assert!(ink.contains(&[1, 30, 245, 255]) && ink.contains(&[255; 4]));
    }
}
