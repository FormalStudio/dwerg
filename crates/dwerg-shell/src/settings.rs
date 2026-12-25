//! The user's settings file: read before the first surface, and followed on the thread of its watch.

use std::{
    future::poll_fn,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, PoisonError,
        mpsc::{Receiver, Sender, channel},
    },
    task::{Poll, Waker},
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
        while let Ok(settings) = from.recv() {
            // Only the newest counts.
            told(bridge.tell(&from.try_iter().last().unwrap_or(settings)));
        }
    };
    let thread = std::thread::Builder::new().name("gtk".into()).spawn(run);
    thread.inspect_err(|error| tracing::warn!("GTK's apps do not follow the settings: {error}")).ok().map(|_| to)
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
