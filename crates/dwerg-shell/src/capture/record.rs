//! Use the shell's capture permission. A missing window never falls back to the screen.
use super::{Tool, crop, freeze, output, surface};
use anyhow::{Context as _, Result, ensure};
use dwerg_ui::gpui::{AppContext, Context};
use image::RgbaImage;
use std::{
    io::Write,
    path::PathBuf,
    process::{Command, Stdio},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

impl Tool {
    pub(crate) fn recording(&self) -> bool {
        self.stop.is_some()
    }

    pub(super) fn record(&mut self, cx: &mut Context<Self>) {
        let Some(shot) = self.shot.as_ref() else { return };
        let Some(rect) = shot.selection() else { return };
        let dimensions = shot.pixels.dimensions();
        let region = crop(rect, shot.request.room, dimensions);
        let name = shot.request.name.clone();
        let output = shot.request.output;
        let window = shot.window().map(|(id, _)| id);
        let desktop = self.desktop.read(cx).capture_desktop();
        let source = surface::capture_source(cx);
        let stop = Arc::new(AtomicBool::new(false));
        self.stop = Some((stop.clone(), output));
        self.video = false;
        self.desktop.update(cx, |model, cx| {
            model.recording = Some(stop.clone());
            cx.notify();
        });
        self.finish(false, cx);
        let notices = self.notices.clone();
        let worker = cx.background_spawn(async move {
            async_io::Timer::after(Duration::from_millis(350)).await;
            let source = source.context("no capture connection")?;
            encode(&stop, || {
                let (screen, _) = freeze::take(
                    source.clone(),
                    &name,
                    desktop.clone(),
                    Vec::new(),
                    freeze::Purpose::Video(output, window),
                )?;
                if window.is_some() {
                    return Ok(screen);
                }
                ensure!(screen.dimensions() == dimensions, "display changed");
                let [x, y, w, h] = region;
                if (w, h) == dimensions {
                    return Ok(screen);
                }
                Ok(image::imageops::crop_imm(&screen, x, y, w, h).to_image())
            })
        });
        cx.spawn(async move |tool, cx| {
            let result = worker.await;
            tool.update(cx, |tool, cx| {
                tool.stop = None;
                tool.desktop.update(cx, |model, cx| {
                    model.recording = None;
                    cx.notify();
                });
                if let Err(error) = &result {
                    tracing::warn!("recording: {error:#}");
                }
                if !matches!(result, Ok(None)) {
                    notices.update(cx, |n, cx| n.recording(result.ok().flatten(), cx));
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }
}

impl Drop for Tool {
    fn drop(&mut self) {
        if let Some((stop, _)) = &self.stop {
            stop.store(true, Ordering::Release);
        }
    }
}

fn encode(stop: &AtomicBool, mut capture: impl FnMut() -> Result<RgbaImage>) -> Result<Option<PathBuf>> {
    if stop.load(Ordering::Acquire) {
        return Ok(None);
    }
    let mut image = capture()?;
    let size = image.dimensions();
    let folder = output::folder("VIDEOS", "Videos", "Screencasts")?;
    std::fs::create_dir_all(&folder)?;
    let temp = tempfile::Builder::new().prefix(".recording-").tempfile_in(&folder)?;
    let mut child = Command::new("ffmpeg")
        .args([
            "-nostdin",
            "-loglevel",
            "error",
            "-f",
            "rawvideo",
            "-pixel_format",
            "rgba",
            "-video_size",
            &format!("{}x{}", size.0, size.1),
            "-framerate",
            "30",
            "-use_wallclock_as_timestamps",
            "1",
            "-i",
            "pipe:0",
            "-an",
            "-vf",
            "pad=ceil(iw/2)*2:ceil(ih/2)*2",
            "-c:v",
            "libx264",
            "-preset",
            "ultrafast",
            "-crf",
            "20",
            "-pix_fmt",
            "yuv420p",
            "-fps_mode",
            "vfr",
            "-movflags",
            "frag_keyframe+empty_moov",
            "-f",
            "mp4",
            "pipe:1",
        ])
        .env_remove("WAYLAND_SOCKET")
        .stdin(Stdio::piped())
        .stdout(temp.reopen()?)
        .spawn()?;
    let mut input = child.stdin.take().context("missing encoder input")?;
    let mut written = false;
    while !stop.load(Ordering::Acquire) {
        let until = Instant::now() + Duration::from_secs_f64(1. / 30.);
        if input.write_all(image.as_raw()).is_err() {
            break;
        }
        written = true;
        std::thread::sleep(until.saturating_duration_since(Instant::now()));
        if stop.load(Ordering::Acquire) {
            break;
        }
        match capture() {
            Ok(next) if next.dimensions() == size => image = next,
            _ => break,
        }
    }
    drop(input);
    let status = child.wait()?;
    if !written && stop.load(Ordering::Acquire) {
        return Ok(None);
    }
    ensure!(written && status.success(), "video encoder exited with {status}");
    let name = dwerg_services::clock::now().format("Recording %Y-%m-%d at %H.%M.%S%.3f").to_string();
    let path = folder.join(format!("{name}.mp4"));
    temp.persist_noclobber(&path)?;
    Ok(Some(path))
}
