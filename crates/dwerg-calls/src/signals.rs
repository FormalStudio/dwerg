//! Signals of a bus for somebody who is busy, and whose they are.
//!
//! A rule names who a signal has to be from, and the bus keeps to that for what is sent to everybody. Any program can also
//! send a signal to one connection alone, past every rule, and what the last owner of a name has sent can come after the name
//! has moved. So [`hear_from`] compares the sender of each message with who has the name at that place in the order of the
//! bus. It must never ask the bus for that: the answer would wait behind the signals.

use std::{
    future::poll_fn,
    pin::Pin,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    task::{Context, Poll, Waker},
};

use futures_lite::{Stream, future};
use zbus::{
    Connection, MatchRule, Message, MessageStream, OwnedMatchRule,
    export::ordered_stream::{JoinMultiple, OrderedStreamExt, Peekable},
    message::{Sequence, Type},
};

use crate::{BUS, owner};

/// What is kept of signals for somebody who is busy, by [`hear`].
pub trait Inbox: Send + 'static {
    /// Takes the next message, in the order of the bus. By [`hear`] it can be from anybody, and by [`hear_from`] not. What is
    /// kept has a limit in number and in size, whatever comes.
    fn put(&mut self, message: &Message);
}

struct Held<I> {
    inbox: I,
    /// Whose messages alone count.
    from: Option<Owner>,
    waits: Option<Waker>,
    is_over: bool,
}

type Shared<I> = Arc<Mutex<Held<I>>>;

fn lock<I>(kept: &Shared<I>) -> MutexGuard<'_, Held<I>> {
    kept.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Who has a name, as the bus says it between the signals.
struct Owner {
    name: String,
    /// Empty when nobody has it. Not known at first.
    now: Option<String>,
}

impl Owner {
    /// Takes in who has the name now, and says whether a message is from that one or from the bus.
    fn lets_in(&mut self, message: &Message) -> bool {
        if let Some((_, new)) = new_owner(message).filter(|(name, _)| *name == self.name) {
            self.now = Some(new);
            return true;
        }
        let header = message.header();
        let sender = header.sender().map(|sender| sender.as_str());
        sender.is_some_and(|sender| sender == BUS || self.now.as_deref() == Some(sender))
    }
}

/// Signals that [`hear`] takes off a connection, for as long as this is there.
pub struct Heard<I> {
    kept: Shared<I>,
    _takes: zbus::Task<()>,
}

impl<I: Inbox> Heard<I> {
    /// Looks into the inbox, or changes what it waits for.
    pub fn with<T>(&self, does: impl FnOnce(&mut I) -> T) -> T {
        does(&mut lock(&self.kept).inbox)
    }

    /// The next of what `take` finds there, or nothing once the bus has gone. It loses none when it is dropped before that.
    pub async fn next_of<T>(&mut self, mut take: impl FnMut(&mut I) -> Option<T>) -> Option<T> {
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
/// An inbox may merge or drop only what is superseded for the same subject. What one sender or one notification says never
/// decides what is kept of another. Where that cannot be, whoever reads asks again after exactly what was replaced.
///
/// What comes before this returns can be missing, so whoever wants to know what is there asks after it.
///
/// The future has no lifetime of its own: the compiler does not see that one with the rules in it can go to another thread.
pub fn hear<'a, I: Inbox>(
    bus: &Connection,
    rules: impl IntoIterator<Item = MatchRule<'a>>,
    inbox: I,
) -> future::Boxed<zbus::Result<Heard<I>>> {
    let rules = rules.into_iter().map(OwnedMatchRule::from).collect();
    Box::pin(hear_all(bus.clone(), rules, inbox, None))
}

/// The same of who has a name. The inbox gets what that connection sends, answers to calls among it if there is a rule for
/// them, and what the bus itself says: who has the name whenever that is another one ([`new_owner`]), and that a call could
/// not be answered.
pub fn hear_from<'a, I: Inbox>(
    bus: &Connection,
    name: &str,
    rules: impl IntoIterator<Item = MatchRule<'a>>,
    inbox: I,
) -> future::Boxed<zbus::Result<Heard<I>>> {
    let mut rules: Vec<_> = rules.into_iter().map(OwnedMatchRule::from).collect();
    let changes = owners(name).map(OwnedMatchRule::from);
    let (bus, name) = (bus.clone(), name.to_owned());
    Box::pin(async move {
        rules.push(changes?);
        let from = Owner { name: name.clone(), now: None };
        let heard = hear_all(bus.clone(), rules, inbox, Some(from)).await?;
        let now = owner(&bus, &name).await?.map(|owner| owner.to_string()).unwrap_or_default();
        // A change that was heard meanwhile is at least as new.
        if let Some(from) = &mut lock(&heard.kept).from {
            from.now.get_or_insert(now);
        }
        Ok(heard)
    })
}

async fn hear_all<I: Inbox>(
    bus: Connection,
    rules: Vec<OwnedMatchRule>,
    inbox: I,
    from: Option<Owner>,
) -> zbus::Result<Heard<I>> {
    let kept = Arc::new(Mutex::new(Held { inbox, from, waits: None, is_over: false }));
    let mut puts = Puts { kept: kept.clone(), last: None };
    let mut all = JoinMultiple(Vec::new());
    for rule in rules {
        // The streams before this one fill up meanwhile, and would hold up the answer to it.
        let takes = async {
            puts.all_of(&mut all).await;
            future::pending().await
        };
        let stream = future::or(MessageStream::for_match_rule(rule, &bus, None), takes).await?;
        all.0.push(stream.peekable());
    }
    let takes = async move { puts.all_of(&mut all).await };
    Ok(Heard { kept, _takes: bus.executor().spawn(takes, "takes signals off the bus") })
}

type Streams = JoinMultiple<Vec<Peekable<MessageStream>>>;

/// What puts messages into an inbox. It tells whoever reads that nothing comes any more, whatever has ended it.
struct Puts<I> {
    kept: Shared<I>,
    last: Option<Sequence>,
}

impl<I: Inbox> Puts<I> {
    async fn all_of(&mut self, all: &mut Streams) {
        while let Some(message) = OrderedStreamExt::next(all).await {
            // The end comes after an error.
            let Ok(message) = message else { continue };
            // One that two of the rules match comes twice. While there are not all of the rules yet, one of the newest can come
            // after others that it was before.
            let at = message.recv_position();
            if self.last.is_some_and(|last| at <= last) {
                continue;
            }
            self.last = Some(at);
            let mut kept = lock(&self.kept);
            if kept.from.as_mut().is_some_and(|from| !from.lets_in(&message)) {
                continue;
            }
            kept.inbox.put(&message);
            let waits = kept.waits.take();
            drop(kept);
            if let Some(waits) = waits {
                waits.wake();
            }
        }
    }
}

impl<I> Drop for Puts<I> {
    fn drop(&mut self) {
        let mut kept = lock(&self.kept);
        kept.is_over = true;
        let waits = kept.waits.take();
        drop(kept);
        if let Some(waits) = waits {
            waits.wake();
        }
    }
}

/// An inbox for whoever looks again after each change: however many there are, one waits.
pub struct Again<F> {
    is_due: bool,
    matters: F,
}

impl<F: FnMut(&Message) -> bool + Send + 'static> Again<F> {
    /// After each message that this is true of.
    pub fn when(matters: F) -> Self {
        Self { is_due: false, matters }
    }

    /// Whether to look again now, which is said once.
    pub fn take(&mut self) -> bool {
        std::mem::take(&mut self.is_due)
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
        self.poll_of(context, |inbox| inbox.take().then_some(()))
    }
}

/// The rule for each change of who has a name.
pub fn owners(name: &str) -> zbus::Result<MatchRule<'_>> {
    let rule = MatchRule::builder().msg_type(Type::Signal).sender(BUS)?.interface(BUS)?;
    Ok(rule.member("NameOwnerChanged")?.arg(0, name)?.build())
}

/// A name, and who has it now or nobody, when this says that it is somebody else.
pub fn new_owner(message: &Message) -> Option<(String, String)> {
    let header = message.header();
    if header.sender()?.as_str() != BUS || header.member()?.as_str() != "NameOwnerChanged" {
        return None;
    }
    let (name, _, new): (String, String, String) = message.body().deserialize().ok()?;
    Some((name, new))
}
