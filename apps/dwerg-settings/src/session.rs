//! What is kept of a session for the next login: here it can be thrown away.

use std::{
    error::Error,
    fs, io,
    path::{Path, PathBuf},
    thread,
};

use async_channel::Sender;
use dwerg_protocol::saved::client::{
    dwerg_forgetting_v1::{self, DwergForgettingV1},
    dwerg_saved_session_v1::DwergSavedSessionV1,
};
use nd::prelude::*;
use wayland_client::{
    ConnectError, Connection, Dispatch, Proxy, QueueHandle, delegate_noop,
    globals::{BindError, GlobalListContents, registry_queue_init},
    protocol::wl_registry::WlRegistry,
};

use crate::{Model, News, prefs};

/// The setting that this belongs to.
pub const RESTORE: &str = "session.restore";

/// The row under that setting.
pub fn forget(model: &Entity<Model>, cx: &App) -> AnyElement {
    let help = model.read(cx).session_forgotten().map(|is_forgotten| match is_forgotten {
        Ok(()) => "Forgotten.".to_owned(),
        Err(_) => "It couldn’t be forgotten. Try again.".to_owned(),
    });
    let model = model.clone();
    let forget = button("forget-session", "Forget…").tooltip("Forget Saved Session").focusable().on_click(
        move |_: &ClickEvent, window, cx| {
            let model = model.clone();
            let body =
                "Windows that are closed lose their place. Those that are open when you log out are saved again.";
            window.confirm(cx, "Forget Saved Session?", Some(body.into()), "Forget", move |yes, cx| {
                if yes {
                    model.update(cx, |model, cx| model.forget_session(cx));
                }
            });
        },
    );
    prefs::row("forget-session-row".into(), "Forget Saved Session").help(help).control(forget).build(cx)
}

/// Has the session in this file thrown away, and tells what came of it.
pub(crate) fn forget_saved(file: Option<PathBuf>, news: Sender<News>) {
    let tells = news.clone();
    let run = move || {
        let done = throw_away(Connection::connect_to_env(), file.as_deref());
        let done = done.inspect_err(|error| tracing::error!("the saved session is still there: {error}"));
        tells.send_blocking(News::Forgotten(done.map_err(|error| error.to_string()))).ok();
    };
    if let Err(error) = thread::Builder::new().name("forget-session".into()).spawn(run) {
        news.try_send(News::Forgotten(Err(error.to_string()))).ok();
    }
}

/// The compositor writes the file, and may be about to, so it is the one to take it away. Where none does that it is a file
/// like any other.
fn throw_away(connection: Result<Connection, ConnectError>, file: Option<&Path>) -> Result<(), Box<dyn Error>> {
    match connection {
        Ok(connection) => {
            if let Some(is_gone) = ask(&connection)? {
                return if is_gone { Ok(()) } else { Err("the compositor could not take it away".into()) };
            }
        }
        Err(ConnectError::NoCompositor) => {}
        Err(error) => return Err(error.into()),
    }
    let Some(file) = file else { return Ok(()) };
    // What was no session is kept beside it.
    for file in [file, &file.with_extension("json.corrupt")] {
        match fs::remove_file(file) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            removed => removed?,
        }
    }
    Ok(())
}

/// Whether the compositor has forgotten it. None from one that keeps no sessions.
fn ask(connection: &Connection) -> Result<Option<bool>, Box<dyn Error>> {
    let (globals, mut queue) = registry_queue_init::<Answer>(connection)?;
    let handle = queue.handle();
    let saved: DwergSavedSessionV1 = match globals.bind(&handle, 1..=1, ()) {
        Err(BindError::NotPresent) => return Ok(None),
        saved => saved?,
    };
    saved.forget(&handle, ());
    let mut answer = Answer(None);
    while answer.0.is_none() {
        queue.blocking_dispatch(&mut answer)?;
    }
    Ok(answer.0)
}

struct Answer(Option<bool>);

impl Dispatch<WlRegistry, GlobalListContents> for Answer {
    fn event(
        _: &mut Self,
        _: &WlRegistry,
        _: <WlRegistry as Proxy>::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

delegate_noop!(Answer: DwergSavedSessionV1);

impl Dispatch<DwergForgettingV1, ()> for Answer {
    fn event(
        answer: &mut Self,
        _: &DwergForgettingV1,
        event: dwerg_forgetting_v1::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        answer.0 = Some(matches!(event, dwerg_forgetting_v1::Event::Done));
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, reason = "a test ends at the first thing that is wrong")]

    use std::{os::unix::net::UnixStream, sync::Arc, time::Duration};

    use dwerg_protocol::saved::server::{
        dwerg_forgetting_v1::{self, DwergForgettingV1},
        dwerg_saved_session_v1::{self, DwergSavedSessionV1},
    };
    use wayland_server::{Client, DataInit, Dispatch, Display, DisplayHandle, GlobalDispatch, New};

    use super::*;

    /// A compositor that can do nothing else.
    #[derive(Default)]
    struct Fake {
        asked: Option<DwergForgettingV1>,
    }

    impl GlobalDispatch<DwergSavedSessionV1, ()> for Fake {
        fn bind(
            _: &mut Self,
            _: &DisplayHandle,
            _: &Client,
            new: New<DwergSavedSessionV1>,
            (): &(),
            init: &mut DataInit<'_, Self>,
        ) {
            init.init(new, ());
        }
    }

    impl Dispatch<DwergSavedSessionV1, ()> for Fake {
        fn request(
            fake: &mut Self,
            _: &Client,
            _: &DwergSavedSessionV1,
            request: dwerg_saved_session_v1::Request,
            (): &(),
            _: &DisplayHandle,
            init: &mut DataInit<'_, Self>,
        ) {
            if let dwerg_saved_session_v1::Request::Forget { id } = request {
                fake.asked = Some(init.init(id, ()));
            }
        }
    }

    impl Dispatch<DwergForgettingV1, ()> for Fake {
        fn request(
            _: &mut Self,
            _: &Client,
            _: &DwergForgettingV1,
            _: dwerg_forgetting_v1::Request,
            (): &(),
            _: &DisplayHandle,
            _: &mut DataInit<'_, Self>,
        ) {
        }
    }

    /// What comes of the wish, and whether the file is there after it, with a compositor that answers this or knows of no
    /// sessions.
    fn forget(answer: Option<bool>) -> (bool, bool) {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("session.json");
        fs::write(&file, "{}").unwrap();
        let (ours, theirs) = UnixStream::pair().unwrap();
        let mut display = Display::<Fake>::new().unwrap();
        if answer.is_some() {
            display.handle().create_global::<Fake, DwergSavedSessionV1, ()>(1, ());
        }
        display.handle().insert_client(theirs, Arc::new(())).unwrap();
        let of = file.clone();
        let asks = thread::spawn(move || throw_away(Ok(Connection::from_socket(ours).unwrap()), Some(&of)).is_ok());
        let mut fake = Fake::default();
        while !asks.is_finished() {
            display.dispatch_clients(&mut fake).unwrap();
            if let Some(asked) = fake.asked.take() {
                // Nobody but the compositor has touched it, and nothing is said before it answers.
                thread::sleep(Duration::from_millis(50));
                assert!(file.exists() && !asks.is_finished());
                if answer == Some(true) { asked.done() } else { asked.failed() }
            }
            display.flush_clients().unwrap();
            thread::sleep(Duration::from_millis(1));
        }
        (asks.join().unwrap(), file.exists())
    }

    #[test]
    fn the_compositor_is_the_one_that_forgets() {
        // The compositor here leaves the file, which shows that nobody else took it.
        assert_eq!(forget(Some(true)), (true, true));
        assert_eq!(forget(Some(false)), (false, true));
        assert_eq!(forget(None), (true, false), "nobody writes it");
    }
}
