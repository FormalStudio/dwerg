//! Use the shell's capture permission. A missing window never falls back to the screen.
use super::{Tool, output, surface};
use anyhow::{Context as _, Result, ensure};
use dwerg_film::{Ask, Packet, Region, matroska, send};
use dwerg_ui::gpui::{AppContext, Context};
use rustix::time::{ClockId, clock_gettime};
use std::{
    fs::File,
    path::PathBuf,
    process::{Child, ChildStdin, Command, Stdio},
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

    /// The PulseAudio sources of what is to be heard.
    fn devices(self, stop: &AtomicBool) -> Result<Vec<String>> {
        let mut devices = Vec::new();
        for (enabled, kind) in [(self.system, "get-default-sink"), (self.mic, "get-default-source")] {
            if !enabled {
                continue;
            }
            let result = output_before_stop(Command::new("pactl").arg(kind), stop)?;
            let device = std::str::from_utf8(&result.stdout)?.trim();
            ensure!(result.status.success() && !device.is_empty(), "no default audio device");
            devices.push(if kind == "get-default-sink" {
                format!("{device}.monitor")
            } else {
                ensure!(!device.ends_with(".monitor"), "no microphone selected");
                device.to_owned()
            });
        }
        Ok(devices)
    }
}

/// What FFmpeg is told of the sound, after the video as its first input. The video begins at zero. The sound has its times
/// from the clock on the wall, and `begin` is what that said when the video began.
fn sound(devices: &[String], begin: Duration) -> Vec<String> {
    let mut all: Vec<String> = Vec::new();
    let mut add = |arguments: &[&str]| all.extend(arguments.iter().map(ToString::to_string));
    if devices.is_empty() {
        add(&["-an"]);
        return all;
    }
    // FFmpeg would begin each input at zero, and the sound begins later than the video.
    add(&["-copyts"]);
    for device in devices {
        add(&["-itsoffset", &format!("-{}.{:06}", begin.as_secs(), begin.subsec_micros())]);
        add(&["-f", "pulse", "-name", "Dwerg Recorder", "-fragment_size", "3840", "-i", device]);
    }
    add(&["-map", "0:v"]);
    if devices.len() > 1 {
        add(&["-filter_complex", "[1:a][2:a]amix=inputs=2:duration=shortest[mix]", "-map", "[mix]"]);
    } else {
        add(&["-map", "1:a"]);
    }
    // The live sound sources never reach EOF on their own.
    add(&["-shortest", "-c:a", "aac", "-b:a", "192k"]);
    all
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
        let Some(shot) = self.shots.first() else { return };
        let Some(rect) = shot.selection() else { return };
        let output = shot.request.output;
        let window = shot.window().map(|(id, _)| id);
        // A window and a display are filmed whole, at whatever size they have by then.
        let region = (window.is_none() && rect != shot.request.room).then(|| Region {
            display: shot.request.name.clone(),
            rect: [rect.left(), rect.top(), rect.size.width, rect.size.height].map(f64::from),
        });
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
            let (connection, globals, shm) = source.context("no capture connection")?;
            let desktop = desktop.context("recording needs a newer compositor")?;
            let wake = surface::wake_gpui;
            encode(&stop, audio, Ask { connection, globals, shm, desktop, output, window, region, wake })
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

/// FFmpeg, which puts the packets and the sound into the file.
struct Writer {
    child: Child,
    input: Option<ChildStdin>,
    /// When the first packet was shown.
    begin: Duration,
}

impl Writer {
    fn start(devices: &[String], first: &Packet, to: File) -> Result<Self> {
        let head = matroska::head(first).context("the film does not say how to decode it")?;
        let mut command = Command::new("ffmpeg");
        // The first packet says everything, and more of them are late on a desktop that does not move.
        command.args(["-nostdin", "-loglevel", "error", "-probesize", "32", "-fpsprobesize", "0"]);
        command.args(["-f", "matroska", "-i", "pipe:0"]);
        command.args(sound(devices, first.at + behind()));
        command.args(["-c:v", "copy", "-movflags", "frag_keyframe+empty_moov", "-f", "mp4", "pipe:1"]);
        let mut child = command.env_remove("WAYLAND_SOCKET").stdin(Stdio::piped()).stdout(to).spawn()?;
        let input = child.stdin.take();
        let mut writer = Self { child, input, begin: first.at };
        let input = writer.input.as_mut().context("missing encoder input")?;
        rustix::fs::fcntl_setfl(&*input, rustix::fs::OFlags::NONBLOCK)?;
        // What is filmed while it opens the sound waits here. Without the room it only stops the film for that long.
        rustix::pipe::fcntl_setpipe_size(&*input, 1 << 20).ok();
        send(input, &head)?;
        Ok(writer)
    }

    fn write(&mut self, packet: &Packet) -> Result<()> {
        let input = self.input.as_mut().context("the encoder is at its end")?;
        send(input, &matroska::block(packet, packet.at.saturating_sub(self.begin)))
    }

    fn finish(mut self) -> Result<std::process::ExitStatus> {
        self.input = None;
        wait_for_exit(&mut self.child, None)
    }
}

impl Drop for Writer {
    fn drop(&mut self) {
        self.child.kill().ok();
        self.child.wait().ok();
    }
}

/// What the time of a packet has less than the clock on the wall.
fn behind() -> Duration {
    let [wall, start] = [ClockId::Realtime, ClockId::Monotonic].map(|clock| {
        let now = clock_gettime(clock);
        Duration::new(now.tv_sec.unsigned_abs(), now.tv_nsec as u32)
    });
    wall.saturating_sub(start)
}

fn encode(stop: &AtomicBool, audio: Audio, ask: Ask) -> Result<Option<PathBuf>> {
    let devices = match audio.devices(stop) {
        _ if stop.load(Ordering::Acquire) => return Ok(None),
        devices => devices?,
    };
    let folder = output::folder("VIDEOS", "Videos", "Screencasts")?;
    std::fs::create_dir_all(&folder)?;
    let temp = tempfile::Builder::new().prefix(".recording-").tempfile_in(&folder)?;
    let mut writer = None;
    dwerg_film::film(ask, stop, |packet| {
        if writer.is_none() {
            writer = Some(Writer::start(&devices, &packet, temp.reopen()?)?);
        }
        writer.as_mut().map_or(Ok(()), |writer| writer.write(&packet))
    })?;
    let Some(writer) = writer else { return Ok(None) };
    let status = writer.finish()?;
    ensure!(status.success(), "video encoder exited with {status}");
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
