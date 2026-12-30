//! The two buses, with one connection to each for the whole shell.

use std::{
    future::poll_fn,
    iter,
    pin::Pin,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    task::{Context, Poll, Waker},
    time::Duration,
};

use futures_lite::{Stream, future};
use zbus::{
    Connection, MatchRule, Message, MessageStream,
    connection::Builder,
    export::ordered_stream::{JoinMultiple, OrderedStreamExt},
    fdo::RequestNameFlags,
    message::Type,
};

const BUS: &str = "org.freedesktop.DBus";

/// How long somebody on a bus may take, which is the limit that D-Bus itself has.
const PATIENCE: Duration = Duration::from_secs(25);

type Kept = Mutex<Option<Connection>>;

/// The user's.
pub async fn session() -> zbus::Result<Connection> {
    static BUS: Kept = Mutex::new(None);
    kept(&BUS, Builder::session).await
}

/// The machine's.
pub async fn system() -> zbus::Result<Connection> {
    static BUS: Kept = Mutex::new(None);
    kept(&BUS, Builder::system).await
}

/// One of its own to the machine's, for what has to be somebody else there: BlueZ takes one agent from each.
pub(crate) async fn another_to_system() -> zbus::Result<Connection> {
    Builder::system()?.method_timeout(PATIENCE).build().await
}

/// One of its own that waits for as long as an answer takes: somebody types a password, or a firmware is written.
pub(crate) async fn patient_to_system() -> zbus::Result<Connection> {
    Builder::system()?.build().await
}

static NAMED: Kept = Mutex::new(None);

/// The one that has the shell's name on the user's bus, by which the portal knows the shell. None in any other program.
pub(crate) fn named() -> Option<Connection> {
    NAMED.lock().unwrap_or_else(PoisonError::into_inner).clone()
}

pub(crate) fn has_name(bus: &Connection) {
    NAMED.lock().unwrap_or_else(PoisonError::into_inner).replace(bus.clone());
}

/// The connection there is for as long as it holds, and then another one.
async fn kept(bus: &Kept, new: fn() -> zbus::Result<Builder<'static>>) -> zbus::Result<Connection> {
    let kept = || bus.lock().unwrap_or_else(PoisonError::into_inner);
    let there = kept().clone();
    if let Some(bus) = there {
        // Only a call says that the bus has gone.
        let answers = async { zbus::fdo::DBusProxy::new(&bus).await?.get_id().await };
        if answers.await.is_ok() {
            return Ok(bus);
        }
        *kept() = None;
    }
    let new = new()?.method_timeout(PATIENCE).build().await?;
    Ok(kept().get_or_insert(new).clone())
}

/// Has a name come to this connection when whoever has it ends, or at once when nobody does. Nobody can take it after that.
/// What is asked by the name can come before this returns, so everything that answers has to be there already.
pub(crate) async fn wait_for(bus: &Connection, name: &str) -> zbus::Result<()> {
    // The default takes the name from its owner, lets the next one take it from here, and does not wait.
    let flags = iter::empty::<RequestNameFlags>().collect();
    bus.request_name_with_flags(name, flags).await.map(drop)
}

/// What is kept of signals for somebody who is busy, by [`hear`].
pub(crate) trait Inbox: Send + 'static {
    /// Takes the next message, in the order of the bus. The rules are matched here once more by zbus, which knows no owner of
    /// a name: a message can be from anybody. What is kept has a limit in number and in size, whatever comes.
    fn put(&mut self, message: &Message);
}

struct Held<I> {
    inbox: I,
    waits: Option<Waker>,
    is_over: bool,
}

type Shared<I> = Arc<Mutex<Held<I>>>;

fn lock<I>(kept: &Shared<I>) -> MutexGuard<'_, Held<I>> {
    kept.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Signals that [`hear`] takes off a connection, for as long as this is there.
pub(crate) struct Heard<I> {
    kept: Shared<I>,
    _takes: zbus::Task<()>,
}

impl<I: Inbox> Heard<I> {
    /// Looks into the inbox, or changes what it waits for.
    pub(crate) fn with<T>(&self, does: impl FnOnce(&mut I) -> T) -> T {
        does(&mut lock(&self.kept).inbox)
    }

    /// The next of what `take` finds there, or nothing once the bus has gone. It loses none when it is dropped before that.
    pub(crate) async fn next_of<T>(&mut self, mut take: impl FnMut(&mut I) -> Option<T>) -> Option<T> {
        poll_fn(|context| self.poll_of(context, &mut take)).await
    }

    fn poll_of<T>(&self, context: &Context<'_>, take: impl FnOnce(&mut I) -> Option<T>) -> Poll<Option<T>> {
        let mut kept = lock(&self.kept);
        if let Some(found) = take(&mut kept.inbox) {
            return Poll::Ready(Some(found));
        }
        if kept.is_over {
            return Poll::Ready(None);
        }
        kept.waits = Some(context.waker().clone());
        Poll::Pending
    }
}

/// Hears signals for as long as this is there, however long whoever reads them is busy.
///
/// zbus has one task that reads a connection. When a stream of it is full, that task waits until there is room, and the
/// answers to calls come by the same task. So whoever has a stream and waits for an answer waits for ever once more signals
/// come before it than the stream holds. One task takes them from here and never waits for its reader: what there is no room
/// for is merged or dropped by the [`Inbox`].
///
/// All rules of one reader go into one call. The streams are joined by the position in which the connection received each
/// message, and only then does the task take them. Two calls have no order between them, and none can be made of it later.
///
/// What only the last of matters is merged to one. What must not be lost, as an end, a press or somebody who leaves, has its
/// place in the order and a limit that an honest sender does not reach. Past the limit the inbox says so, and its reader looks
/// at what is there now or gives up what it does, and says that.
///
/// What comes before this returns can be missing, so whoever wants to know what is there asks after it.
pub(crate) async fn hear<'a, I: Inbox>(
    bus: &Connection,
    rules: impl IntoIterator<Item = MatchRule<'a>>,
    inbox: I,
) -> zbus::Result<Heard<I>> {
    let mut all = JoinMultiple(Vec::new());
    for rule in rules {
        // The streams before this one fill up meanwhile, and would hold up the answer to it.
        let empties = async {
            while OrderedStreamExt::next(&mut all).await.is_some() {}
            future::pending().await
        };
        let stream = future::or(MessageStream::for_match_rule(rule, bus, None), empties).await?;
        all.0.push(stream.peekable());
    }
    let kept = Arc::new(Mutex::new(Held { inbox, waits: None, is_over: false }));
    let ends = Ends(kept.clone());
    let takes = async move {
        let mut last = None;
        while let Some(message) = OrderedStreamExt::next(&mut all).await {
            // The end comes after an error.
            let Ok(message) = message else { continue };
            // One that two of the rules match comes twice.
            if last.replace(message.recv_position()) == Some(message.recv_position()) {
                continue;
            }
            let mut kept = lock(&ends.0);
            kept.inbox.put(&message);
            let waits = kept.waits.take();
            drop(kept);
            if let Some(waits) = waits {
                waits.wake();
            }
        }
    };
    Ok(Heard { kept, _takes: bus.executor().spawn(takes, "takes signals off the bus") })
}

/// Tells whoever reads that nothing comes any more, whatever has ended the task.
struct Ends<I>(Shared<I>);

impl<I> Drop for Ends<I> {
    fn drop(&mut self) {
        let mut kept = lock(&self.0);
        kept.is_over = true;
        let waits = kept.waits.take();
        drop(kept);
        if let Some(waits) = waits {
            waits.wake();
        }
    }
}

/// An inbox for whoever looks again after each change: however many there are, one waits.
pub(crate) struct Again<F> {
    is_due: bool,
    matters: F,
}

impl<F: FnMut(&Message) -> bool + Send + 'static> Again<F> {
    /// After each message that this is true of.
    pub(crate) fn when(matters: F) -> Self {
        Self { is_due: false, matters }
    }
}

impl<F: FnMut(&Message) -> bool + Send + 'static> Inbox for Again<F> {
    fn put(&mut self, message: &Message) {
        self.is_due = self.is_due || (self.matters)(message);
    }
}

impl<F: FnMut(&Message) -> bool + Send + 'static> Stream for Heard<Again<F>> {
    type Item = ();

    fn poll_next(self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<Option<()>> {
        self.poll_of(context, |inbox| std::mem::take(&mut inbox.is_due).then_some(()))
    }
}

/// The rule for each change of who has a name.
pub(crate) fn owners(name: &str) -> zbus::Result<MatchRule<'_>> {
    let rule = MatchRule::builder().msg_type(Type::Signal).sender(BUS)?.interface(BUS)?;
    Ok(rule.member("NameOwnerChanged")?.arg(0, name)?.build())
}

/// A name, and who has it now or nobody, when this says that it is somebody else.
pub(crate) fn owner(message: &Message) -> Option<(String, String)> {
    let header = message.header();
    if header.sender()?.as_str() != BUS || header.member()?.as_str() != "NameOwnerChanged" {
        return None;
    }
    let (name, _, new): (String, String, String) = message.body().deserialize().ok()?;
    Some((name, new))
}

/// Has the bus start a service that nobody has asked for yet. Without one there is nobody to follow, which is no mistake.
pub(crate) async fn start(bus: &Connection, name: &str) {
    let started = async {
        let bus = zbus::fdo::DBusProxy::new(bus).await?;
        bus.start_service_by_name(name.try_into()?, 0).await?;
        zbus::Result::Ok(())
    };
    if let Err(error) = started.await {
        tracing::debug!("{name} is not started: {}", name_of(&error));
    }
}

/// What may be written down of an error. The rest is somebody's text, which can have the name of a network in it.
pub fn name_of(error: &zbus::Error) -> String {
    match error {
        zbus::Error::MethodError(name, ..) => name.to_string(),
        zbus::Error::FDO(error) => zbus::DBusError::name(&**error).to_string(),
        zbus::Error::InputOutput(error) => error.kind().to_string(),
        _ => "it does not say what is wrong".into(),
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "a test ends at the first thing that is wrong")]
pub(crate) mod tests {
    use std::{
        io::{BufRead, BufReader},
        process::{Child, Command, Stdio},
    };

    use futures_lite::{
        StreamExt,
        future::{or, poll_once},
    };
    use zbus::zvariant::DynamicType;

    use super::*;

    /// Runs a test on a bus of its own, which it gets the address of. One that waits for ever fails.
    pub(crate) fn private<T>(test: impl AsyncFnOnce(&str) -> T) -> T {
        struct Bus(Child);
        impl Drop for Bus {
            fn drop(&mut self) {
                let _ = self.0.kill();
                let _ = self.0.wait();
            }
        }
        #[allow(clippy::disallowed_methods, reason = "this process has nothing to protect what it starts from")]
        let mut bus = Bus(Command::new("dbus-daemon")
            .args(["--session", "--nofork", "--print-address"])
            .stdout(Stdio::piped())
            .spawn()
            .unwrap());
        let mut address = String::new();
        BufReader::new(bus.0.stdout.take().unwrap()).read_line(&mut address).unwrap();
        async_io::block_on(or(test(address.trim()), async {
            async_io::Timer::after(Duration::from_secs(8)).await;
            panic!("it still waits");
        }))
    }

    /// Runs a test against a service that sends 200 signals before each of its answers.
    pub(crate) fn flooded<T>(
        name: &str,
        [path, interface, member]: [&str; 3],
        body: &(impl serde::Serialize + DynamicType),
        answers: impl Fn(&Message) -> Message,
        test: impl AsyncFnOnce(&Connection) -> T,
    ) -> T {
        private(async |address| {
            let connect = async || Builder::address(address).unwrap().build().await.unwrap();
            let (service, bus) = (connect().await, connect().await);
            let mut calls = MessageStream::from(&service);
            service.request_name(name).await.unwrap();
            let serves = async {
                while let Some(Ok(call)) = StreamExt::next(&mut calls).await {
                    if call.message_type() == Type::MethodCall {
                        for _ in 0..200 {
                            service.emit_signal(None::<()>, path, interface, member, body).await.unwrap();
                        }
                        service.send(&answers(&call)).await.unwrap();
                    }
                }
                panic!("the bus is gone");
            };
            or(test(&bus), serves).await
        })
    }

    /// An answer to a call.
    pub(crate) fn answer(call: &Message, body: &(impl serde::Serialize + DynamicType)) -> Message {
        Message::method_return(&call.header()).unwrap().build(body).unwrap()
    }

    /// One that says nothing.
    pub(crate) fn nothing(call: &Message) -> Message {
        answer(call, &())
    }

    /// A signal as an inbox gets it, from somebody.
    pub(crate) fn signal(
        from: &str,
        [path, interface, member]: [&str; 3],
        body: &(impl serde::Serialize + DynamicType),
    ) -> Message {
        Message::signal(path, interface, member).unwrap().sender(from).unwrap().build(body).unwrap()
    }

    /// Somebody has a name now, or nobody.
    pub(crate) fn owned(name: &str, by: &str) -> Message {
        signal(BUS, ["/org/freedesktop/DBus", BUS, "NameOwnerChanged"], &(name, "", by))
    }

    /// A connection that does nothing but what [`steps`] has it do.
    pub(crate) async fn by_hand(address: &str) -> Connection {
        Builder::address(address).unwrap().internal_executor(false).build().await.unwrap()
    }

    /// Does the work of a connection of [`by_hand`] one step at a time, with a look at `does` after each. So whatever can come
    /// before something else there does so in one of a few rounds.
    pub(crate) async fn steps<T>(bus: &Connection, does: impl Future<Output = T>) -> T {
        let mut does = std::pin::pin!(does);
        loop {
            if let Some(done) = poll_once(does.as_mut()).await {
                return done;
            }
            let idle = async { _ = async_io::Timer::after(Duration::from_millis(1)).await };
            or(bus.executor().tick(), idle).await;
        }
    }

    /// Waits until the bus has told everybody that this one has left.
    pub(crate) async fn left(bus: &Connection, who: &str) {
        let names = zbus::fdo::DBusProxy::new(bus).await.unwrap();
        while names.name_has_owner(who.try_into().unwrap()).await.unwrap() {
            async_io::Timer::after(Duration::from_millis(1)).await;
        }
    }

    /// A call to the service of [`flooded`], which is over once that has answered.
    pub(crate) async fn ask(bus: &Connection, name: &str) {
        bus.call_method(Some(name), "/", None::<&str>, "Ask", &()).await.unwrap();
    }

    struct All(Vec<String>);

    impl Inbox for All {
        fn put(&mut self, message: &Message) {
            self.0.push(message.header().member().unwrap().to_string());
        }
    }

    #[test]
    fn signals_of_several_rules_come_once_and_in_the_order_of_the_bus() {
        private(async |address| {
            let service = Builder::address(address).unwrap().build().await.unwrap();
            for _ in 0..12 {
                let bus = by_hand(address).await;
                let rule = |member| {
                    let rule = MatchRule::builder().msg_type(Type::Signal).interface("org.example").unwrap();
                    rule.member(member).unwrap().build()
                };
                let all = MatchRule::builder().msg_type(Type::Signal).interface("org.example").unwrap().build();
                let rules = [rule("A"), rule("B"), rule("C"), all];
                let mut heard = steps(&bus, hear(&bus, rules, All(Vec::new()))).await.unwrap();
                for member in ["C", "A", "B", "A", "C"] {
                    service.emit_signal(None::<()>, "/", "org.example", member, &()).await.unwrap();
                }
                let five = heard.next_of(|all| (all.0.len() >= 5).then(|| std::mem::take(&mut all.0)));
                assert_eq!(steps(&bus, five).await.unwrap(), ["C", "A", "B", "A", "C"]);
            }
        });
    }

    #[test]
    fn a_flood_holds_up_no_subscription() {
        private(async |address| {
            let connect = async || Builder::address(address).unwrap().build().await.unwrap();
            let (service, bus) = (connect().await, connect().await);
            let floods = async {
                loop {
                    for _ in 0..200 {
                        service.emit_signal(None::<()>, "/", "org.example", "A", &()).await.unwrap();
                    }
                    async_io::Timer::after(Duration::from_millis(1)).await;
                }
            };
            let hears = async {
                for _ in 0..20 {
                    let rules = ["A", "B", "C", "D"].map(|member| {
                        let rule = MatchRule::builder().msg_type(Type::Signal).interface("org.example").unwrap();
                        rule.member(member).unwrap().build()
                    });
                    let mut heard = hear(&bus, rules, Again::when(|_| true)).await.unwrap();
                    heard.next().await.unwrap();
                }
            };
            or(hears, floods).await;
        });
    }

    #[test]
    fn a_bus_that_goes_ends_what_is_heard() {
        private(async |address| {
            let bus = Builder::address(address).unwrap().build().await.unwrap();
            let mut heard = hear(&bus, [owners("org.example").unwrap()], Again::when(|_| true)).await.unwrap();
            bus.request_name("org.example").await.unwrap();
            assert_eq!(heard.next().await, Some(()));
            bus.close().await.unwrap();
            assert_eq!(heard.next().await, None);
        });
    }
}
