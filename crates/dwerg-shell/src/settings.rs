//! The user's settings file: read before the first surface, and followed on the thread of its watch.

use std::{
    future::poll_fn,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, PoisonError,
        mpsc::{Receiver, RecvTimeoutError, Sender, channel},
    },
    task::{Poll, Waker},
    time::Duration,
};

use dwerg_settings::{Bridge, Mistake, Settings, Watch};
use dwerg_ui::gpui::{App, Entity};

use crate::Shell;

/// What the watch has handed over and nobody has taken. Only the newest counts.
#[derive(Default)]
struct Newest {
    settings: Option<Settings>,
    waits: Option<Waker>,
}

/// The changes of the file from when it was read.
#[derive(Default)]
pub struct Changes {
    newest: Arc<Mutex<Newest>>,
    watch: Option<Watch>,
}

/// Reads the user's settings, with the default of each one that the file does not say or has a mistake in. In a session
/// of Dwerg's, GTK's apps hear of them and of each change. `kept` is where a wrong one is taken from.
pub fn read(file: &Path, kept: Option<PathBuf>) -> (Settings, Changes) {
    let name = file.display().to_string();
    let tell = move |mistakes: &[Mistake]| mistakes.iter().for_each(|mistake| tracing::error!("{name}: {mistake}"));
    let newest = Arc::<Mutex<Newest>>::default();
    let gtk = gtk();
    let changed = {
        let (tell, newest, gtk) = (tell.clone(), newest.clone(), gtk.clone());
        move |settings: Settings, mistakes: Vec<Mistake>| {
            tell(&mistakes);
            if let Some(gtk) = &gtk {
                gtk.send(settings.clone()).ok();
            }
            let mut newest = newest.lock().unwrap_or_else(PoisonError::into_inner);
            newest.settings = Some(settings);
            if let Some(waits) = newest.waits.take() {
                waits.wake();
            }
        }
    };
    let (settings, mistakes, watch) = Watch::start(file, kept, changed);
    tell(&mistakes);
    if let Some(gtk) = gtk {
        gtk.send(settings.clone()).ok();
    }
    let watch = watch.inspect_err(|error| tracing::error!("the settings are not followed: {error}")).ok();
    (settings, Changes { newest, watch })
}

/// A thread that tells GTK's apps, since each time takes as long as `dconf` does. It ends at once outside of a session.
fn gtk() -> Option<Sender<Settings>> {
    let (to, from): (_, Receiver<Settings>) = channel();
    let run = move || {
        let told = |done: std::io::Result<()>| {
            done.unwrap_or_else(|error| tracing::warn!("GTK's apps do not follow the settings: {error}"));
        };
        let mut bridge = match Bridge::start(|name| std::env::var_os(name)) {
            Ok(Some(bridge)) => bridge,
            Ok(None) => return,
            Err(error) => return told(Err(error)),
        };
        let qt = dwerg_theme::qt::Writer::start(|name| std::env::var_os(name));
        let qt = qt.unwrap_or_else(|error| {
            tracing::warn!("Qt's apps do not follow the settings: {error}");
            None
        });
        let mut last = None;
        let mut palette = None;
        hand_over(&from, AGAIN, SELDOM, |settings| {
            let mut is_done = true;
            if let Some(qt) = &qt {
                let installed =
                    dwerg_theme::qt::Installed::find(Path::new("/"), std::env::var_os("QT_PLUGIN_PATH").as_deref());
                let done = qt.tell(&crate::look::for_qt(settings), installed);
                is_done = done.is_ok();
                done.unwrap_or_else(|error| tracing::warn!("Qt's apps do not follow all settings: {error}"));
            }
            if last.as_ref() != Some(&settings.appearance) {
                palette = crate::look::application_colors(&settings.appearance);
                last = Some(settings.appearance.clone());
            }
            let theme = palette.as_ref().map(|(css, colors)| (css.as_str(), colors.as_str()));
            bridge.tell_themed(settings, theme).map_err(|error| told(Err(error)))?;
            if is_done { Ok(()) } else { Err(()) }
        });
    };
    let thread = std::thread::Builder::new().name("gtk".into()).spawn(run);
    thread.inspect_err(|error| tracing::warn!("GTK's apps do not follow the settings: {error}")).ok().map(|_| to)
}

/// When what went wrong is tried again for the first time. Each time after that takes twice as long, up to [`SELDOM`].
const AGAIN: Duration = Duration::from_secs(10);
const SELDOM: Duration = Duration::from_secs(60 * 60);

/// Gives each of the settings to `tell` until nobody sends any more, and those that it fails with again and again until it does
/// not or there are others.
fn hand_over<T>(from: &Receiver<T>, again: Duration, seldom: Duration, mut tell: impl FnMut(&T) -> Result<(), ()>) {
    let mut failed: Option<(T, Duration)> = None;
    loop {
        let next = match &failed {
            Some((_, pause)) => from.recv_timeout(*pause),
            None => from.recv().map_err(|_| RecvTimeoutError::Disconnected),
        };
        let (settings, pause) = match (next, failed.take()) {
            // Only the newest counts.
            (Ok(next), _) => (from.try_iter().last().unwrap_or(next), again),
            (Err(RecvTimeoutError::Timeout), Some((settings, pause))) => (settings, (pause * 2).min(seldom)),
            (Err(_), _) => return,
        };
        failed = tell(&settings).err().map(|()| (settings, pause));
    }
}

impl Changes {
    async fn next(&self) -> Settings {
        poll_fn(|context| {
            let mut newest = self.newest.lock().unwrap_or_else(PoisonError::into_inner);
            match newest.settings.take() {
                Some(settings) => Poll::Ready(settings),
                None => {
                    newest.waits = Some(context.waker().clone());
                    Poll::Pending
                }
            }
        })
        .await
    }

    /// Hands each of them to the shell for as long as that is there.
    pub fn reach(self, shell: &Entity<Shell>, cx: &mut App) {
        if self.watch.is_none() {
            return;
        }
        let shell = shell.downgrade();
        cx.spawn(async move |cx| {
            loop {
                let settings = self.next().await;
                if shell.update(cx, |shell, cx| shell.set_settings(settings, cx)).is_err() {
                    return;
                }
            }
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use super::*;

    #[test]
    fn what_went_wrong_is_tried_again_until_it_does_not_or_there_is_something_newer() {
        let (to, from) = channel();
        let (heard, told) = channel();
        let thread = std::thread::spawn(move || {
            let mut fails = 3;
            hand_over(&from, Duration::from_millis(50), Duration::from_millis(100), |one: &u8| {
                heard.send((*one, Instant::now())).unwrap();
                fails -= i32::from(*one == 1);
                if *one == 2 || *one == 1 && fails >= 0 { Err(()) } else { Ok(()) }
            });
        });
        let next = || told.recv_timeout(Duration::from_secs(20)).unwrap();
        to.send(1).unwrap();
        let times = [next(), next(), next(), next()].map(|(one, at)| {
            assert_eq!(one, 1);
            at
        });
        let pauses = [50, 100, 100].map(Duration::from_millis);
        assert!(times.windows(2).zip(pauses).all(|(times, pause)| times[1] - times[0] >= pause), "{times:?}");
        assert_eq!(told.recv_timeout(Duration::from_millis(300)), Err(RecvTimeoutError::Timeout), "it is done");
        // The newer one takes the place of the one that waits.
        to.send(2).unwrap();
        assert_eq!((next().0, next().0), (2, 2));
        to.send(3).unwrap();
        assert_eq!(told.iter().map(|(one, _)| one).find(|one| *one != 2), Some(3));
        assert_eq!(told.recv_timeout(Duration::from_millis(300)), Err(RecvTimeoutError::Timeout));
        drop(to);
        thread.join().unwrap();
        assert!(told.recv().is_err());
    }
}
