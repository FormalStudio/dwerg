//! Samples use the same renderer as the lock cover. No session or idle state changes.
use super::View;
use crate::{
    Model,
    control::{Now, Set, pictures},
};
use nd::{components::media::ImageSource, prelude::*};
use std::{
    io::Write,
    process::{Command, Stdio},
    sync::atomic::{AtomicU64, Ordering},
    time::Duration,
};
use toml::Value;

pub(super) const STYLE: &str = "power.screensaver-style";

#[derive(Default, Clone, PartialEq)]
struct Request {
    kind: String,
    text: String,
    still: bool,
    face: u8,
}

// Keep the full request below the renderer’s 1 KiB stdin limit even for four-byte glyphs.
fn lettering(value: &str) -> String {
    value.chars().take(128).collect()
}

impl Request {
    fn read(model: &Model) -> Self {
        let value = |key| model.now(key).and_then(Value::as_str).unwrap_or_default();
        let kind = value(STYLE).to_owned();
        let text = match kind.as_str() {
            "ascii" => lettering(value("power.screensaver-text")),
            "clock" => value("clock.format").to_owned(),
            _ => String::new(),
        };
        Self { kind, text, still: model.now("motion.reduced").and_then(Value::as_bool) == Some(true), face: 0 }
    }

    fn render(&self) -> Option<ImageSource> {
        let mut path = std::env::current_exe().ok()?.with_file_name("dwerg");
        if cfg!(debug_assertions) && !path.exists() {
            path.set_file_name("dwerg-desk");
        }
        let mut child = Command::new(path)
            .arg("--dwerg-saver-preview")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .ok()?;
        let play = if self.face != 0 && !self.still { "play" } else { "still" };
        let sent = child
            .stdin
            .take()
            .is_some_and(|mut input| write!(input, "{}\n{}\n{}\n{}", self.kind, self.face, play, self.text).is_ok());
        let output = child.wait_with_output().ok()?;
        if !sent || !output.status.success() || output.stdout.is_empty() {
            return None;
        }
        static NEXT: AtomicU64 = AtomicU64::new(0);
        Some(ImageSource::bytes(format!("saver-{}", NEXT.fetch_add(1, Ordering::Relaxed)), output.stdout))
    }
}

#[derive(Default)]
pub(super) struct Preview {
    wanted: Option<Request>,
    generation: u64,
    image: Option<ImageSource>,
    waiting: bool,
}

impl View {
    pub(super) fn watch_saver(&mut self, visible: bool, cx: &mut Context<Self>) {
        let mut request = visible.then(|| Request::read(self.model.read(cx)));
        if let (Some(next), Some(previous)) = (&mut request, &self.saver.wanted) {
            next.face = previous.face;
            if next == previous {
                return;
            }
            next.face = 0;
        }
        if self.saver.wanted != request {
            self.saver.image = None;
            self.saver.wanted = request;
            self.sample_saver(cx);
        }
    }

    fn sample_saver(&mut self, cx: &mut Context<Self>) {
        self.saver.generation += 1;
        self.saver.waiting = false;
        let Some(request) = self.saver.wanted.clone().filter(|r| r.kind != "blank") else { return };
        let generation = self.saver.generation;
        self.saver.waiting = true;
        let this = cx.weak_entity();
        nd::system::after(Duration::from_millis(120), move |cx| {
            if this.update(cx, |v, _| v.saver.generation) != Some(generation) {
                return;
            }
            let clock = request.kind == "clock";
            nd::system::spawn(async move { request.render() }, move |result, cx| {
                let _ = this.update(cx, |v, cx| {
                    if v.saver.generation == generation {
                        if clock && result.is_some() {
                            let next = cx.weak_entity();
                            let seconds = std::time::SystemTime::now()
                                .duration_since(std::time::UNIX_EPOCH)
                                .unwrap_or_default()
                                .as_secs();
                            nd::system::after(Duration::from_secs(60 - seconds % 60), move |cx| {
                                let _ = next.update(cx, |v, cx| {
                                    if generation == v.saver.generation {
                                        v.sample_saver(cx);
                                    }
                                });
                            });
                        }
                        v.saver.image = result;
                        v.saver.waiting = false;
                        cx.notify();
                    }
                });
            });
        });
    }

    pub(super) fn saver_screen(&self, narrow: bool, cx: &Context<Self>) -> AnyElement {
        let kind = self.saver.wanted.as_ref().map_or("blank", |r| r.kind.as_str());
        let width = if narrow { 320. } else { 360. };
        let mut screen = h_flex()
            .relative()
            .justify_center()
            .items_center()
            .w(px(width))
            .max_w_full()
            .h(px(width * 0.5625))
            .rounded(px(12.))
            .bg(rgb(0));
        if let Some(source) = self.saver.image.clone() {
            let portion = match kind {
                "clock" => 0.34,
                "ribbons" => 0.84,
                _ => 0.76,
            };
            screen = screen.child(
                image(source)
                    .alt("Screensaver preview")
                    .contain()
                    .w(px(width * portion))
                    .max_w_full()
                    .h(px(width * 0.30)),
            );
        } else if !self.saver.waiting && kind != "blank" {
            screen = screen.child(text("Preview unavailable").text_color(rgb(0xcccccc)));
        }
        if matches!(kind, "ascii" | "ribbons") {
            let change = button("preview-saver", "Shuffle Preview")
                .tab_stop(!self.saver.waiting)
                .disabled(self.saver.waiting)
                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                    if let Some(r) = &mut this.saver.wanted {
                        r.face = r.face.wrapping_add(1).max(1);
                    }
                    this.sample_saver(cx);
                    cx.notify();
                }));
            screen = screen.child(
                div()
                    .absolute()
                    .right(px(10.))
                    .bottom(px(10.))
                    .rounded(px(9.))
                    .bg(cx.theme().surface.base)
                    .child(change),
            );
        }
        h_flex().w_full().justify_center().child(screen).into_any_element()
    }
}

pub(super) fn gallery(now: &Now<'_>, narrow: bool, set: &Set, _model: &Entity<Model>, cx: &App) -> AnyElement {
    pictures(now, if narrow { 52. } else { 72. }, set, cx, |style| {
        let tile = h_flex()
            .size_full()
            .relative()
            .overflow_hidden()
            .justify_center()
            .items_center()
            .rounded(px(9.))
            .bg(rgb(0));
        // Fixed examples rendered by --dwerg-saver-preview with face zero.
        static ASCII: std::sync::LazyLock<std::sync::Arc<[u8]>> =
            std::sync::LazyLock::new(|| include_bytes!("ascii.png").as_slice().into());
        static WAVES: std::sync::LazyLock<std::sync::Arc<[u8]>> =
            std::sync::LazyLock::new(|| include_bytes!("ribbons.png").as_slice().into());
        match style {
            "ascii" => tile.child(
                image(ImageSource::bytes("saver-ascii", ASCII.clone())).still().contain().w(relative(0.74)).h_full(),
            ),
            "clock" => tile.child(text("10:09").text_color(rgb(0xffffff)).text_size(px(20.))),
            "ribbons" => {
                tile.child(image(ImageSource::bytes("saver-ribbons", WAVES.clone())).still().contain().size_full())
            }
            _ => tile,
        }
    })
}

#[cfg(test)]
mod tests {
    #[test]
    fn screensaver_preview_keeps_whole_characters_in_a_bounded_request() {
        let words = "界🌊".repeat(20000);
        let sample = super::lettering(&words);
        assert_eq!(sample, "界🌊".repeat(64));
        assert!(format!("ascii\n255\nplay\n{sample}").len() < 1024);
    }
}
