//! `org.freedesktop.a11y.Manager`, by which a screen reader hears of keys and has some for itself. What it asks for goes when
//! its connection does.
//!
//! Whoever hears of every key knows all that the user types, so only the program with the name that Orca takes for this is
//! answered. Any program of the user can take that name while Orca does not run, which is why the compositor tells
//! nobody what is typed at the lock or into a field for a password ([`dwerg_comp::a11y::keys`]).

use std::sync::{Arc, PoisonError};

use dwerg_comp::{
    a11y::keys::{KeyEvent, Wants},
    bus::{News, Teller},
};
use zbus::{
    Connection,
    export::ordered_stream::OrderedStreamExt,
    fdo::{self, DBusProxy, RequestNameFlags},
    interface,
    message::Header,
    names::{BusName, UniqueName},
    object_server::SignalEmitter,
};

use crate::{
    Facts, first,
    names::{sender, take},
    wake, woken,
};

const NAME: &str = "org.freedesktop.a11y.Manager";
const PATH: &str = "/org/freedesktop/a11y/Manager";
const READER: &str = "org.gnome.Orca.KeyboardMonitor";

/// How many keys a screen reader can name. Orca names each of its commands once for each set of locks that can be on.
const MOST: usize = 8192;

/// How many keys wait for the bus at most.
const WAIT: usize = 256;

impl Facts {
    pub(crate) fn key(&self, event: KeyEvent) {
        let mut keys = self.keys.lock().unwrap_or_else(PoisonError::into_inner);
        if keys.len() < WAIT {
            keys.push(event);
            wake(&self.key);
        }
    }

    /// A screen reader has gone, or all of them have when no name is given.
    pub(crate) fn readers_leave(&self, name: Option<&UniqueName<'_>>, teller: &Teller) {
        let gone: Vec<_> = {
            let mut readers = self.readers.lock().unwrap_or_else(PoisonError::into_inner);
            readers.extract_if(.., |reader| name.is_none_or(|name| name.as_str() == reader.as_str())).collect()
        };
        for reader in gone {
            teller.tell(News::Keys(reader.to_string(), Wants::Nothing));
        }
    }

    fn knows(&self, name: &UniqueName<'_>) -> bool {
        self.readers
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .any(|reader| reader.as_str() == name.as_str())
    }
}

struct Monitor {
    facts: Arc<Facts>,
    teller: Teller,
}

impl Monitor {
    async fn wants(&self, bus: &Connection, header: &Header<'_>, wants: Wants) -> fdo::Result<()> {
        let name = sender(header)?;
        let owner = DBusProxy::new(bus).await?.get_name_owner(READER.try_into().map_err(zbus::Error::from)?).await;
        if !owner.is_ok_and(|owner| *owner == name) {
            return Err(fdo::Error::AccessDenied("only a screen reader hears of keys".into()));
        }
        if !self.facts.knows(&name) {
            self.facts.readers.lock().unwrap_or_else(PoisonError::into_inner).push(name.clone());
        }
        self.teller.tell(News::Keys(name.to_string(), wants));
        // Its end can have come meanwhile, and was told before this.
        if !self.facts.knows(&name) {
            self.teller.tell(News::Keys(name.to_string(), Wants::Nothing));
        }
        Ok(())
    }
}

#[interface(name = "org.freedesktop.a11y.KeyboardMonitor")]
impl Monitor {
    async fn grab_keyboard(
        &self,
        #[zbus(connection)] bus: &Connection,
        #[zbus(header)] header: Header<'_>,
    ) -> fdo::Result<()> {
        self.wants(bus, &header, Wants::Grab(true)).await
    }

    async fn ungrab_keyboard(
        &self,
        #[zbus(connection)] bus: &Connection,
        #[zbus(header)] header: Header<'_>,
    ) -> fdo::Result<()> {
        self.wants(bus, &header, Wants::Grab(false)).await
    }

    async fn watch_keyboard(
        &self,
        #[zbus(connection)] bus: &Connection,
        #[zbus(header)] header: Header<'_>,
    ) -> fdo::Result<()> {
        self.wants(bus, &header, Wants::All(true)).await
    }

    async fn unwatch_keyboard(
        &self,
        #[zbus(connection)] bus: &Connection,
        #[zbus(header)] header: Header<'_>,
    ) -> fdo::Result<()> {
        self.wants(bus, &header, Wants::All(false)).await
    }

    async fn set_key_grabs(
        &self,
        modifiers: Vec<u32>,
        keystrokes: Vec<(u32, u32)>,
        #[zbus(connection)] bus: &Connection,
        #[zbus(header)] header: Header<'_>,
    ) -> fdo::Result<()> {
        if modifiers.len().max(keystrokes.len()) > MOST {
            return Err(fdo::Error::LimitsExceeded(format!("no more than {MOST} keys")));
        }
        self.wants(bus, &header, Wants::Some { modifiers, strokes: keystrokes }).await
    }

    #[zbus(signal)]
    async fn key_event(
        emitter: &SignalEmitter<'_>,
        released: bool,
        state: u32,
        keysym: u32,
        unichar: u32,
        keycode: u16,
    ) -> zbus::Result<()>;
}

/// Answers to the name until the bus ends.
pub async fn serve(bus: &Connection, facts: &Arc<Facts>, teller: &Teller) -> zbus::Result<()> {
    let names = DBusProxy::new(bus).await?;
    let mut ends = names.receive_name_owner_changed_with_args(&[(2, "")]).await?;
    bus.object_server().at(PATH, Monitor { facts: facts.clone(), teller: teller.clone() }).await?;
    take(bus, NAME, &[RequestNameFlags::DoNotQueue]).await?;
    let leaves = async {
        while let Some(end) = ends.next().await {
            if let BusName::Unique(name) = end.args()?.name() {
                facts.readers_leave(Some(name), teller);
            }
        }
        Err(zbus::Error::InputOutput(Arc::new(std::io::ErrorKind::BrokenPipe.into())))
    };
    let tells = async {
        loop {
            woken(&facts.key).await?;
            let keys = std::mem::take(&mut *facts.keys.lock().unwrap_or_else(PoisonError::into_inner));
            for key in keys {
                for to in &key.to {
                    let to = BusName::try_from(to.as_str())?;
                    let emitter = SignalEmitter::new(bus, PATH)?.set_destination(to);
                    let KeyEvent { released, state, keysym, character, code, .. } = key;
                    Monitor::key_event(&emitter, released, state, keysym, character, code).await?;
                }
            }
        }
    };
    first(leaves, tells).await
}
