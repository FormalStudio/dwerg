//! FormalShell's Omarchy engine, linked as a library. Only the effect thread owns
//! ttfx's single-threaded animation state. It advances on demand after each upload.
use clap::Parser;
use cosmic_text::{Attrs, Buffer, Color, Family, FontSystem, Metrics, Shaping, SwashCache};
use smithay::reexports::calloop::{LoopHandle, RegistrationToken, channel};
use std::{
    hash::{BuildHasher, RandomState},
    sync::mpsc,
    thread,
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
        let mut color = [255; 3];
        for (row, line) in frame.lines().take(size.1 as usize / 9).enumerate() {
            let mut x = 0;
            let mut rest = line;
            while !rest.is_empty() && x + 6 <= size.0 as usize {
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
                    stamp(&mut pixels, x, row * 9, color, &self.get(c));
                }
                x += 6;
            }
        }
        pixels
    }
}

struct Animation {
    ctx: EngineCtx,
    effect: Box<dyn Effect>,
    size: (u32, u32),
    glyphs: Glyphs,
}
impl Animation {
    fn new(banner: &Banner, name: &str, rng: Rng) -> Option<Self> {
        if banner.cells.is_empty() {
            return None;
        }
        let cols = (banner.size.0 / 6 + 16).max(64);
        let rows = (banner.size.1 / 9 + 8).max(20);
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
        let mut ctx =
            EngineCtx::new(&banner.input(), cli.terminal_config(), rng, Clock::virtual_with_frame_rate(60)).ok()?;
        let mut effect = cli.effect?.build_effect();
        effect.build(&mut ctx).ok()?;
        Some(Self { ctx, effect, size: (cols * 6, rows * 9), glyphs: Glyphs::default() })
    }
    fn next(&mut self) -> Option<Pixels> {
        let frame = self.effect.next_frame(&mut self.ctx)?;
        Some(self.glyphs.paint(&frame, self.size))
    }
}

pub(super) struct Player {
    ask: mpsc::SyncSender<()>,
    handle: LoopHandle<'static, State>,
    token: RegistrationToken,
}
impl Drop for Player {
    fn drop(&mut self) {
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
        reply: impl Fn(&mut State, Option<Pixels>) + 'static,
    ) -> Option<Self> {
        let (ask, asked) = mpsc::sync_channel(1);
        let (tell, told) = channel::channel();
        thread::Builder::new()
            .name("ttfx".into())
            .spawn(move || {
                let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    let Some(mut anim) = Animation::new(&banner, name, Rng::from_entropy()) else { return };
                    for index in 0..=3600 {
                        if asked.recv().is_err() || index == 3600 {
                            return;
                        }
                        let Some(mut frame) = anim.next() else { return };
                        if index == 0 {
                            for _ in 0..120 {
                                if frame.data.as_chunks::<4>().0.iter().filter(|p| p[3] != 0).take(160).count() >= 160 {
                                    break;
                                }
                                let Some(next) = anim.next() else { break };
                                frame = next;
                            }
                        }
                        if tell.send(frame).is_err() {
                            return;
                        }
                    }
                }));
            })
            .ok()?;
        let token = handle
            .insert_source(told, move |event, (), state| match event {
                channel::Event::Msg(frame) => reply(state, Some(frame)),
                channel::Event::Closed => reply(state, None),
            })
            .ok()?;
        Some(Self { ask, handle, token })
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
            let mut effect = Animation::new(&banner, name, Rng::seeded(71)).unwrap();
            assert!(
                (0..120).filter_map(|_| effect.next()).any(|p| p
                    .data
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .filter(|p| p[3] > 0)
                    .count()
                    >= 160),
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
