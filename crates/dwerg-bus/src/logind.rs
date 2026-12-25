//! logind: `loginctl lock-session` and what else asks for a lock comes as a signal of the session, and everybody can read
//! there whether it is locked.

use std::sync::atomic::Ordering;

use dwerg_comp::bus::{News, Teller};
use zbus::{Connection, export::ordered_stream::OrderedStreamExt, proxy, zvariant::OwnedObjectPath};

use crate::{Facts, first, woken};

#[proxy(
    interface = "org.freedesktop.login1.Manager",
    default_service = "org.freedesktop.login1",
    default_path = "/org/freedesktop/login1",
    gen_blocking = false
)]
trait Manager {
    fn get_session(&self, id: &str) -> zbus::Result<OwnedObjectPath>;
}

/// It has an `Unlock` too, which is not listened to: only who proves at the lock that it is them comes back in.
#[proxy(interface = "org.freedesktop.login1.Session", default_service = "org.freedesktop.login1", gen_blocking = false)]
trait Session {
    #[zbus(signal)]
    fn lock(&self) -> zbus::Result<()>;

    fn set_locked_hint(&self, locked: bool) -> zbus::Result<()>;
}

/// Passes on what the session `id` is asked, and says there whether it is locked. Ends when the bus does, or without an
/// error when the compositor has gone.
pub async fn serve(
    bus: &Connection,
    id: &str,
    facts: &Facts,
    teller: &Teller,
    mut works: impl FnMut(),
) -> zbus::Result<()> {
    let path = ManagerProxy::new(bus).await?.get_session(id).await?;
    let session = SessionProxy::builder(bus).path(path)?.build().await?;
    let mut asked = session.receive_lock().await?;
    works();
    let listens = async {
        while asked.next().await.is_some() {
            tracing::info!("logind asks for the lock");
            if !teller.tell(News::Lock) {
                return Ok(());
            }
        }
        Err(zbus::Error::InputOutput(std::sync::Arc::new(std::io::ErrorKind::BrokenPipe.into())))
    };
    let tells = async {
        // One that ran in this session before, and ended while it was locked, may have left it so.
        let mut told = None;
        loop {
            let locked = facts.locked.load(Ordering::Acquire);
            if told != Some(locked) {
                // It is only a hint, and a lock that is asked for is heard all the same.
                if let Err(error) = session.set_locked_hint(locked).await {
                    tracing::warn!("logind does not take whether the session is locked: {error}");
                }
                told = Some(locked);
            }
            woken(&facts.changed).await?;
        }
    };
    first(listens, tells).await
}
