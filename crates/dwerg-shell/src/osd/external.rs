//! Each output owns one DDC worker. A slow monitor never holds up a second display or the shell.
use std::{path::PathBuf, time::Duration};

use dwerg_services::brightness::ddc::Monitor;
use dwerg_ui::gpui::{AppContext, Context, Task};

use super::Osd;

pub(super) struct Pending {
    name: String,
    steps: Vec<bool>,
    level: Option<(u32, u32)>,
    /// A later volume key or lock transition supersedes pending feedback.
    pub(super) show: bool,
    _worker: Task<()>,
}

fn step((now, max): (u32, u32), up: bool) -> (u32, u32) {
    let by = ((max + 10) / 20).max(1);
    (if up { (now + by).min(max) } else { now.saturating_sub(by) }, max)
}

impl Osd {
    pub(crate) fn external(&mut self, name: String, root: Option<PathBuf>, up: bool, cx: &mut Context<Self>) {
        if let Some(job) = &mut self.monitor
            && job.name == name
        {
            if let Some(level) = job.level {
                let (now, max) = step(level, up);
                job.level = Some((now, max));
                self.brightness(f64::from(now) / f64::from(max), cx);
            } else {
                job.steps.push(up);
                job.show = true;
            }
            return;
        }

        let connector = name.clone();
        let worker = cx.spawn(async move |this, cx| {
            let probe = cx
                .background_spawn(async move {
                    let monitor = match root {
                        Some(root) => Monitor::find_in(&connector, &root.join("drm"), &root.join("ddcutil")),
                        None => Monitor::find(&connector),
                    }?;
                    // A monitor waking from standby may need another read. Keep the
                    // same identity and the queued key presses across the retry.
                    for delay in [0, 50, 150] {
                        std::thread::sleep(Duration::from_millis(delay));
                        if let Some(level) = monitor.read() {
                            return Some((monitor, level));
                        }
                    }
                    None
                })
                .await;
            let Some((monitor, initial)) = probe else {
                this.update(cx, |osd, _| osd.monitor = None).ok();
                return;
            };
            let Ok(Some(mut target)) = this.update(cx, |osd, cx| {
                let job = osd.monitor.as_mut()?;
                let level = job.steps.drain(..).fold(initial, step);
                job.level = Some(level);
                if job.show {
                    osd.brightness(f64::from(level.0) / f64::from(level.1), cx);
                }
                Some(level)
            }) else {
                return;
            };
            let mut attempts = 0;
            loop {
                let device = monitor.clone();
                let actual = cx
                    .background_spawn(async move {
                        device.write(target.0);
                        device.read()
                    })
                    .await;
                attempts += 1;
                let Ok(Some(latest)) = this.update(cx, |osd, _| {
                    let latest = osd.monitor.as_ref()?.level?;
                    if actual == Some(latest) || (latest == target && attempts >= 12) {
                        osd.monitor = None;
                        return None;
                    }
                    Some(latest)
                }) else {
                    break;
                };
                if latest == target {
                    let delay = (50u64 << (attempts - 1)).min(2000);
                    cx.background_executor().timer(Duration::from_millis(delay)).await;
                }
                let Ok(Some(next)) = this.update(cx, |osd, _| osd.monitor.as_ref()?.level) else { break };
                if next != target {
                    attempts = 0;
                }
                target = next;
            }
        });
        self.monitor = Some(Pending { name, steps: vec![up], level: None, show: true, _worker: worker });
    }
}
