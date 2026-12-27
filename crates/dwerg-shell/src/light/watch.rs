//! A killed shell cannot run its quit handler. Only while the panel is boosted, a second process keeps
//! the original brightness and a pipe whose write end belongs to that shell alone.

use std::{
    io::{self, Read, Write},
    path::Path,
    process::{Child, Command, Stdio},
    time::Duration,
};

use dwerg_services::brightness::{Backlight, LIGHTS};

use super::PANEL;

pub(super) fn start(saved: u32) -> io::Result<Child> {
    Command::new(std::env::current_exe()?)
        .arg("--watch-backlight")
        .arg(saved.to_string())
        .env_remove("WAYLAND_SOCKET")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .spawn()
}

pub(super) fn finish(mut child: Child) {
    // A byte means the normal writer has already restored it. EOF alone means the shell died.
    if let Some(mut pipe) = child.stdin.take() {
        _ = pipe.write_all(&[1]);
    }
    _ = child.wait();
}

fn needed(mut pipe: impl Read) -> io::Result<bool> {
    let mut byte = [0];
    Ok(pipe.read(&mut byte)? == 0)
}

/// Restores a boosted Apple panel if the shell disappears before returning it to normal.
pub fn watch_backlight(saved: u32) -> anyhow::Result<()> {
    if needed(io::stdin().lock())? {
        // A SetBrightness sent just before the shell died may still be on its way.
        std::thread::sleep(Duration::from_millis(100));
        if let Some(light) = Backlight::find(Path::new(LIGHTS))
            && restore(&light, saved)?
        {
            async_io::block_on(light.set(saved))?;
        }
    }
    Ok(())
}

fn restore(light: &Backlight, saved: u32) -> io::Result<bool> {
    let max = light.at(1.);
    Ok(light.name() == PANEL && saved < max && light.now()? == max)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_broken_connection_and_an_unchanged_apple_panel_need_a_restore() -> anyhow::Result<()> {
        assert!(needed(&[][..])?);
        assert!(!needed(&[1][..])?);
        let all = tempfile::tempdir()?;
        let folder = all.path().join(PANEL);
        std::fs::create_dir(&folder)?;
        std::fs::write(folder.join("max_brightness"), "600")?;
        std::fs::write(folder.join("brightness"), "600")?;
        let panel = Backlight::find(all.path()).ok_or_else(|| anyhow::anyhow!("no panel"))?;
        assert!(restore(&panel, 321)?);
        assert!(!restore(&panel, 601)?);
        std::fs::write(folder.join("brightness"), "540")?;
        assert!(!restore(&panel, 321)?);
        std::fs::write(folder.join("brightness"), "600")?;
        std::fs::rename(folder, all.path().join("another-light"))?;
        let other = Backlight::find(all.path()).ok_or_else(|| anyhow::anyhow!("no other light"))?;
        assert!(!restore(&other, 321)?);
        Ok(())
    }
}
