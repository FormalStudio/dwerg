//! Whether the internet can be reached and whether it costs, by NetworkManager.

use std::{
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicBool, Ordering::SeqCst},
    },
    time::Duration,
};

use fs_dbus::{Watched, prop, watch};
use futures_lite::StreamExt;
use zbus::{Connection, MatchRule, message::Type};

use crate::network::{ROOT, SERVICE, properties};

/// `NM_STATE_CONNECTED_GLOBAL`.
const GLOBAL: u32 = 70;

/// What the way to the internet is like.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Link {
    /// Whether there is one.
    pub online: bool,
    /// Whether it is paid for by the byte, likely so, or nobody says that it is not.
    pub metered: bool,
}

impl Link {
    /// Where nobody says it. What costs money is not to begin because a service is missing or its bus is.
    pub const UNKNOWN: Self = Self { online: false, metered: true };

    /// Whether something that nobody waits for may be fetched.
    pub fn is_free(self) -> bool {
        self.online && !self.metered
    }
}

/// What is known of the way at this moment, for those who look before each request. Until somebody has said something of it,
/// it is not free.
#[derive(Clone, Debug, Default)]
pub struct Way(Arc<Known>);

#[derive(Debug, Default)]
struct Known {
    is_free: AtomicBool,
    is_heard: AtomicBool,
    is_back: AtomicBool,
}

impl Way {
    /// It is like this from now on.
    pub fn hear(&self, link: Link) {
        let was_free = self.0.is_free.swap(link.is_free(), SeqCst);
        let was_heard = self.0.is_heard.swap(true, SeqCst);
        if was_heard && !was_free && link.is_free() {
            self.0.is_back.store(true, SeqCst);
        }
    }

    /// Whether something that nobody waits for may be asked for now.
    pub fn is_free(&self) -> bool {
        self.0.is_free.load(SeqCst)
    }

    /// Whether it has become free again since this was last asked.
    pub fn is_back(&self) -> bool {
        self.0.is_back.swap(false, SeqCst)
    }
}

impl From<Link> for Way {
    fn from(link: Link) -> Self {
        let way = Self::default();
        way.hear(link);
        way
    }
}

/// Who hears of it, and what they heard last.
struct Told<F>(Option<Link>, F);

impl<F: FnMut(Link)> Told<F> {
    fn tell(told: &Mutex<Self>, link: Link) {
        let mut told = told.lock().unwrap_or_else(PoisonError::into_inner);
        if told.0.replace(link) != Some(link) {
            (told.1)(link);
        }
    }
}

struct Links<F>(Connection, Arc<Mutex<Told<F>>>);

impl<F: FnMut(Link)> Watched for Links<F> {
    type State = Link;
    type View = Link;
    const SERVICE: &'static str = SERVICE;
    const QUIET: Duration = Duration::from_millis(50);

    fn rule(&self) -> zbus::Result<MatchRule<'static>> {
        Ok(MatchRule::builder().msg_type(Type::Signal).sender(SERVICE)?.path(ROOT)?.build())
    }

    async fn read(&self) -> zbus::Result<Link> {
        let read = properties(&self.0, ROOT, SERVICE).await.map(|root| {
            // 2 is no and 4 a guess that it is not. 0 is that it is not known.
            let metered = !matches!(prop::<u32>(&root, "Metered"), Some(2 | 4));
            Link { online: prop::<u32>(&root, "State") == Some(GLOBAL), metered }
        });
        // The watch tries a read that failed again and says nothing of it, nor of one after it that is as it was before.
        Told::tell(&self.1, *read.as_ref().unwrap_or(&Link::UNKNOWN));
        read
    }

    fn view(&self, state: &Link) -> Link {
        *state
    }
}

/// Tells of it now and each time that it changes, until the bus has gone.
pub async fn follow(system: &Connection, hear: impl FnMut(Link)) {
    let told = Arc::new(Mutex::new(Told(None, hear)));
    let mut links = std::pin::pin!(watch(system.clone(), Links(system.clone(), told.clone())));
    while let Some(link) = links.next().await {
        Told::tell(&told, link.unwrap_or(Link::UNKNOWN));
    }
    Told::tell(&told, Link::UNKNOWN);
}
