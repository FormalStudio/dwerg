//! `org.freedesktop.impl.portal.Inhibit`: an app holds off the end of the session, sleep or idle, for as long as it wants
//! and is there. The list of who does is the one that apps outside a sandbox are in, and so the same counts for all.

use std::{
    collections::HashMap,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::{Duration, Instant},
};

use async_channel::{Receiver, Sender};
use async_io::Timer;
use dwerg_calls::signals::{Inbox, hear_from};
use futures_lite::future::or;
use zbus::{
    Connection, MatchRule, Message, ObjectServer,
    export::ordered_stream::OrderedStreamExt,
    fdo, interface,
    message::{Header, Type},
    object_server::SignalEmitter,
    zvariant::{DynamicType, ObjectPath, OwnedObjectPath, OwnedValue, Value},
};

use crate::{
    request::{Caller, End, FRONTEND, only_frontend},
    roles::{Role, only},
    sessions::Sessions,
    settings::PATH,
    shell::text,
};

/// The compositor's name for the screensaver, and its interface.
const SAVER: &str = "org.gnome.ScreenSaver";
const SAVER_PATH: &str = "/org/gnome/ScreenSaver";

/// Asks the compositor, which has the list of who holds something off.
async fn manager(
    bus: &Connection,
    method: &str,
    body: &(impl serde::Serialize + DynamicType),
) -> zbus::Result<Message> {
    let name = Role::Compositor.name();
    dwerg_calls::call(bus, name, ["/org/gnome/SessionManager", name, method], body).await
}

/// What is held, by the path of its request, with its number in the list.
#[derive(Clone, Default)]
struct Holds(Arc<Mutex<HashMap<OwnedObjectPath, u32>>>);

impl Holds {
    fn lock(&self) -> MutexGuard<'_, HashMap<OwnedObjectPath, u32>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    async fn end(&self, bus: &Connection, path: &OwnedObjectPath) -> zbus::Result<()> {
        let cookie = self.lock().remove(path);
        // The frontend can go before the object is there, and then the object is all that is left.
        match bus.object_server().remove::<Hold, _>(path).await {
            Ok(_) | Err(zbus::Error::InterfaceNotFound) => {}
            Err(error) => return Err(error),
        }
        if let Some(cookie) = cookie {
            manager(bus, "Uninhibit", &(cookie,)).await?;
        }
        Ok(())
    }
}

/// One of them, which the frontend closes when the app does or goes.
struct Hold {
    caller: Caller,
    path: OwnedObjectPath,
    holds: Holds,
}

#[interface(name = "org.freedesktop.impl.portal.Request")]
impl Hold {
    async fn close(&self, #[zbus(connection)] bus: &Connection, #[zbus(header)] header: Header<'_>) -> fdo::Result<()> {
        self.caller.only(&header)?;
        Ok(self.holds.end(bus, &self.path).await?)
    }
}

/// `session-state`, by its numbers.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Session {
    #[default]
    Running = 1,
    /// The user is asked whether it ends, and an app can still hold that up.
    QueryEnd = 2,
    Ending = 3,
}

/// How long the apps have to say that they have heard of [`Session::QueryEnd`].
const HEARS: Duration = Duration::from_secs(1);

/// An app that hears of the session. It owes an answer for as long as it has this.
#[derive(Default)]
struct Monitor {
    owes: Option<Sender<()>>,
}

#[derive(Default)]
struct Now {
    saver: bool,
    session: Session,
    /// Closed once no app owes an answer to the question any more, and until when that is waited for.
    answers: Option<(Receiver<()>, Instant)>,
    /// Who asked the question. The second is dropped once it has its answer, which nobody needs to be there for any more.
    asked: Option<(String, Sender<()>)>,
}

/// The interface.
#[derive(Clone, Default)]
pub(crate) struct Inhibit {
    holds: Holds,
    monitors: Sessions<Monitor>,
    now: Arc<Mutex<Now>>,
}

impl Inhibit {
    fn now(&self) -> MutexGuard<'_, Now> {
        self.now.lock().unwrap_or_else(PoisonError::into_inner)
    }

    async fn tell(&self, bus: &Connection, path: &OwnedObjectPath) -> zbus::Result<()> {
        let state = {
            let now = self.now();
            HashMap::from([("screensaver-active", now.saver.into()), ("session-state", (now.session as u32).into())])
        };
        Self::state_changed(&SignalEmitter::new(bus, PATH)?, path.as_ref(), state).await
    }

    async fn tell_all(&self, bus: &Connection) -> zbus::Result<()> {
        let all: Vec<_> = self.monitors.lock().keys().cloned().collect();
        for path in all {
            self.tell(bus, &path).await?;
        }
        Ok(())
    }

    /// Does nothing when it is none of `from`.
    async fn turns(&self, bus: &Connection, from: &[Session], to: Session) -> zbus::Result<()> {
        {
            let mut now = self.now();
            if !from.contains(&now.session) {
                return Ok(());
            }
            (now.session, now.answers, now.asked) = (to, None, None);
            if to == Session::QueryEnd {
                let (owes, answers) = async_channel::bounded(1);
                self.monitors.lock().values_mut().for_each(|monitor| monitor.owes = Some(owes.clone()));
                now.answers = Some((answers, Instant::now() + HEARS));
            }
        }
        self.tell_all(bus).await
    }

    /// Sees to it that the question ends with whoever asks it now.
    fn asked_by(&self, bus: &Connection, asker: &str) {
        let has_answer = {
            let mut now = self.now();
            if now.session != Session::QueryEnd || now.asked.as_ref().is_some_and(|(before, _)| before == asker) {
                return;
            }
            let (asked, has_answer) = async_channel::bounded(1);
            now.asked = Some((asker.into(), asked));
            has_answer
        };
        let follows = self.clone().follow_asker(bus.clone(), asker.into(), has_answer);
        bus.executor().spawn(follows, "who asks for the end").detach();
    }

    /// Whoever asks can go without a word, or be the shell no longer, and then the session goes on.
    async fn follow_asker(self, bus: Connection, asker: String, has_answer: Receiver<()>) {
        let answered = async {
            has_answer.recv().await.ok();
            Ok(())
        };
        let ends = async {
            let names = fdo::DBusProxy::new(&bus).await?;
            let mut gone = names.receive_name_owner_changed_with_args(&[(0, Role::Shell.name()), (1, &asker)]).await?;
            // It can have gone before this listened.
            if dwerg_calls::owner(&bus, Role::Shell.name()).await?.is_some_and(|owner| *owner == *asker) {
                gone.next().await;
            }
            self.turns(&bus, &[Session::QueryEnd], Session::Running).await
        };
        if let Err(error) = or(answered, ends).await {
            tracing::error!("nobody sees whether the end of the session is still asked for: {error}");
        }
    }

    /// Ends all of it whenever the frontend goes.
    pub async fn follow_frontend(self, bus: Connection) {
        let ends = async {
            let names = fdo::DBusProxy::new(&bus).await?;
            let mut changes = names.receive_name_owner_changed_with_args(&[(0, FRONTEND)]).await?;
            while let Some(change) = changes.next().await {
                if change.args()?.old_owner.is_some() {
                    let all: Vec<_> = self.holds.lock().keys().cloned().collect();
                    for path in all {
                        self.holds.end(&bus, &path).await?;
                    }
                }
            }
            zbus::Result::Ok(())
        };
        let (ends, _) = futures_lite::future::zip(ends, self.monitors.clone().follow_frontend(bus.clone())).await;
        if let Err(error) = ends {
            tracing::error!("what apps hold off does not end with the frontend: {error}");
        }
    }

    /// Tells the apps that want to know whenever the screensaver or the lock comes or goes.
    pub async fn follow_saver(self, bus: Connection) {
        let tells = async {
            let rule = MatchRule::builder().msg_type(Type::Signal).sender(SAVER)?.path(SAVER_PATH)?;
            let rule = rule.interface(SAVER)?.member("ActiveChanged")?.build();
            let mut changes = hear_from(&bus, SAVER, [rule], IsActive::default()).await?;
            while let Some(is_active) = changes.next_of(|last| last.0.take()).await {
                self.now().saver = is_active;
                self.tell_all(&bus).await?;
            }
            zbus::Result::Ok(())
        };
        if let Err(error) = tells.await {
            tracing::error!("apps are not told of the screensaver: {error}");
        }
    }
}

/// Whether the screensaver is there, as it was said last.
#[derive(Default)]
struct IsActive(Option<bool>);

impl Inbox for IsActive {
    fn put(&mut self, message: &Message) {
        self.0 = message.body().deserialize().ok().or(self.0);
    }
}

/// The end of the session, for whoever ends it: the shell asks the user, and the compositor's process does it.
pub(crate) struct SessionEnd(pub Inhibit);

#[interface(name = "org.dwerg.Portal.SessionEnd")]
impl SessionEnd {
    /// The user is asked. Returns once every app that follows the session has heard of it, or after a second.
    async fn asks(&self, #[zbus(connection)] bus: &Connection, #[zbus(header)] header: Header<'_>) -> fdo::Result<()> {
        only(bus, &header, &[Role::Shell]).await?;
        self.0.turns(bus, &[Session::Running], Session::QueryEnd).await?;
        if let Some(asker) = header.sender() {
            self.0.asked_by(bus, asker);
        }
        let answers = self.0.now().answers.clone();
        if let Some((answers, until)) = answers {
            let heard = async {
                answers.recv().await.ok();
            };
            let late = async {
                Timer::at(until).await;
            };
            or(heard, late).await;
        }
        Ok(())
    }

    /// It does not end after all: the user takes the question back, or the machine refuses to go off.
    async fn stays(&self, #[zbus(connection)] bus: &Connection, #[zbus(header)] header: Header<'_>) -> fdo::Result<()> {
        // What the compositor has begun is not the shell's to take back.
        let from: &[_] = match only(bus, &header, &[Role::Shell, Role::Compositor]).await? {
            Role::Shell => &[Session::QueryEnd],
            Role::Compositor => &[Session::QueryEnd, Session::Ending],
        };
        self.0.turns(bus, from, Session::Running).await?;
        Ok(())
    }

    /// It ends now.
    async fn ends(&self, #[zbus(connection)] bus: &Connection, #[zbus(header)] header: Header<'_>) -> fdo::Result<()> {
        only(bus, &header, &[Role::Compositor]).await?;
        self.0.turns(bus, &[Session::Running, Session::QueryEnd], Session::Ending).await?;
        Ok(())
    }
}

#[interface(name = "org.freedesktop.impl.portal.Inhibit")]
impl Inhibit {
    #[allow(clippy::too_many_arguments, reason = "they are the interface's")]
    async fn inhibit(
        &self,
        handle: OwnedObjectPath,
        app_id: String,
        _window: String,
        flags: u32,
        options: HashMap<String, OwnedValue>,
        #[zbus(object_server)] server: &ObjectServer,
        #[zbus(connection)] bus: &Connection,
        #[zbus(header)] header: Header<'_>,
    ) -> fdo::Result<()> {
        let caller = only_frontend(bus, &header).await?;
        // The flags of both have the same meaning.
        let held = manager(bus, "Inhibit", &(&app_id, 0_u32, &text(&options, "reason"), flags)).await?;
        self.holds.lock().insert(handle.clone(), held.body().deserialize()?);
        let hold = Hold { caller: caller.clone(), path: handle.clone(), holds: self.holds.clone() };
        server.at(&handle, hold).await?;
        // One that went before this was there has ended nothing of it, and nobody else can.
        if !caller.is_frontend(bus).await.unwrap_or_default() {
            self.holds.end(bus, &handle).await?;
            return Err(fdo::Error::Failed("who has asked is not there any more".into()));
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments, reason = "they are the interface's")]
    async fn create_monitor(
        &self,
        _handle: ObjectPath<'_>,
        session_handle: OwnedObjectPath,
        _app_id: String,
        _window: String,
        #[zbus(object_server)] server: &ObjectServer,
        #[zbus(connection)] bus: &Connection,
        #[zbus(header)] header: Header<'_>,
    ) -> fdo::Result<u32> {
        let caller = only_frontend(bus, &header).await?;
        if !self.monitors.create(server, caller, session_handle.clone(), Monitor::default()).await? {
            return Ok(End::Failed as u32);
        }
        // The app is told how it is now as soon as it can know the session.
        let (own, bus_of_it) = (self.clone(), bus.clone());
        let tells = async move {
            let told = async {
                let active = dwerg_calls::call(&bus_of_it, SAVER, [SAVER_PATH, SAVER, "GetActive"], &()).await?;
                own.now().saver = active.body().deserialize()?;
                own.tell(&bus_of_it, &session_handle).await
            };
            if let Err(error) = told.await {
                tracing::error!("an app is not told of the session: {error}");
            }
        };
        bus.executor().spawn(tells, "the session as it is").detach();
        Ok(End::Done as u32)
    }

    /// The app has heard of the question, and holds the end up by now if it wants to.
    async fn query_end_response(
        &self,
        session_handle: OwnedObjectPath,
        #[zbus(connection)] bus: &Connection,
        #[zbus(header)] header: Header<'_>,
    ) -> fdo::Result<()> {
        only_frontend(bus, &header).await?;
        if let Some(monitor) = self.monitors.lock().get_mut(&session_handle) {
            monitor.owes = None;
        }
        Ok(())
    }

    #[zbus(signal)]
    async fn state_changed(
        to: &SignalEmitter<'_>,
        session_handle: ObjectPath<'_>,
        state: HashMap<&str, Value<'_>>,
    ) -> zbus::Result<()>;
}
