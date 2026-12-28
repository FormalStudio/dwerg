//! Use the shell's capture permission. A missing window never falls back to the screen.
use super::{Tool, crop, freeze, output, surface};
use anyhow::{Context as _, Result, ensure};
use dwerg_ui::gpui::{AppContext, Context};
use image::RgbaImage;
use std::{
    io::{self, Write},
    path::PathBuf,
    process::{Child, Command, Stdio},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

#[derive(Default, Clone, Copy)]
pub(super) struct Audio {
    pub system: bool,
    pub mic: bool,
}

impl Audio {
    pub fn toggle(&mut self, mic: bool) {
        let enabled = if mic { &mut self.mic } else { &mut self.system };
        *enabled = !*enabled;
    }

    fn configure(self, command: &mut Command, stop: &AtomicBool) -> Result<()> {
        if !self.system && !self.mic {
            command.arg("-an");
            return Ok(());
        }
        for (enabled, kind) in [(self.system, "get-default-sink"), (self.mic, "get-default-source")] {
            if !enabled {
                continue;
            }
            let result = output_before_stop(Command::new("pactl").arg(kind), stop)?;
            let device = std::str::from_utf8(&result.stdout)?.trim();
            ensure!(result.status.success() && !device.is_empty(), "no default audio device");
            let source = if kind == "get-default-sink" {
                format!("{device}.monitor")
            } else {
                ensure!(!device.ends_with(".monitor"), "no microphone selected");
                device.to_owned()
            };
            command.args(["-f", "pulse", "-name", "Dwerg Recorder", "-fragment_size", "3840", "-i", &source]);
        }
        command.args(["-map", "0:v"]);
        if self.system && self.mic {
            command.args(["-filter_complex", "[1:a][2:a]amix=inputs=2:duration=shortest[mix]", "-map", "[mix]"]);
        } else {
            command.args(["-map", "1:a"]);
        }
        // The live sound sources never reach EOF on their own.
        command.args(["-shortest", "-c:a", "aac", "-b:a", "192k"]);
        Ok(())
    }
}

fn output_before_stop(command: &mut Command, stop: &AtomicBool) -> Result<std::process::Output> {
    ensure!(!stop.load(Ordering::Acquire), "cancelled");
    let mut child = command.env_remove("WAYLAND_SOCKET").stdin(Stdio::null()).stdout(Stdio::piped()).spawn()?;
    wait_for_exit(&mut child, Some(stop))?;
    Ok(child.wait_with_output()?)
}

fn wait_for_exit(child: &mut Child, cancel: Option<&AtomicBool>) -> Result<std::process::ExitStatus> {
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        if let Some(status) = child.try_wait()? {
            return Ok(status);
        }
        if Instant::now() >= deadline || cancel.is_some_and(|stop| stop.load(Ordering::Acquire)) {
            child.kill().ok();
            child.wait().ok();
            anyhow::bail!("recording helper cancelled or timed out");
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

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
        let audio = std::mem::take(&mut self.audio);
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
            encode(&stop, audio, || {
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

// A stalled audio source may stop FFmpeg draining the video pipe. Bound each frame
// so a stop or lock cannot leave the microphone running indefinitely.
fn send_frame(input: &mut std::process::ChildStdin, mut bytes: &[u8]) -> Result<()> {
    use rustix::event::{PollFd, PollFlags, poll};
    let limit = Instant::now() + Duration::from_secs(2);
    while !bytes.is_empty() {
        match input.write(bytes) {
            Ok(0) => anyhow::bail!("encoder closed its input"),
            Ok(n) => bytes = &bytes[n..],
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                let left = limit.saturating_duration_since(Instant::now()).try_into()?;
                ensure!(poll(&mut [PollFd::new(&*input, PollFlags::OUT)], Some(&left))? > 0, "encoder stalled");
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e.into()),
        }
    }
    Ok(())
}

fn encode(stop: &AtomicBool, audio: Audio, mut capture: impl FnMut() -> Result<RgbaImage>) -> Result<Option<PathBuf>> {
    if stop.load(Ordering::Acquire) {
        return Ok(None);
    }
    let mut image = capture()?;
    let size = image.dimensions();
    let folder = output::folder("VIDEOS", "Videos", "Screencasts")?;
    std::fs::create_dir_all(&folder)?;
    let temp = tempfile::Builder::new().prefix(".recording-").tempfile_in(&folder)?;
    let mut command = Command::new("ffmpeg");
    command.args([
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
    ]);
    if let Err(error) = audio.configure(&mut command, stop) {
        if stop.load(Ordering::Acquire) {
            return Ok(None);
        }
        return Err(error);
    }
    if stop.load(Ordering::Acquire) {
        return Ok(None);
    }
    let mut child = command
        .args([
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
    if let Err(error) = rustix::fs::fcntl_setfl(&input, rustix::fs::OFlags::NONBLOCK) {
        child.kill().ok();
        child.wait().ok();
        return Err(error.into());
    }
    let mut written = false;
    while !stop.load(Ordering::Acquire) {
        let until = Instant::now() + Duration::from_secs_f64(1. / 30.);
        if let Err(error) = send_frame(&mut input, image.as_raw()) {
            child.kill().ok();
            child.wait().ok();
            return Err(error);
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
    let status = wait_for_exit(&mut child, None)?;
    if !written && stop.load(Ordering::Acquire) {
        return Ok(None);
    }
    ensure!(written && status.success(), "video encoder exited with {status}");
    let name = dwerg_services::clock::now().format("Recording %Y-%m-%d at %H.%M.%S%.3f").to_string();
    let path = folder.join(format!("{name}.mp4"));
    temp.persist_noclobber(&path)?;
    Ok(Some(path))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stop_interrupts_stalled_audio_discovery() {
        let stop = AtomicBool::new(false);
        std::thread::scope(|scope| {
            scope.spawn(|| {
                std::thread::sleep(Duration::from_millis(50));
                stop.store(true, Ordering::Release);
            });
            let start = Instant::now();
            assert!(output_before_stop(Command::new("sleep").arg("15"), &stop).is_err());
            assert!(start.elapsed() < Duration::from_secs(2));
        });
    }
}
