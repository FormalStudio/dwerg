//! Whether the internet can be reached and whether it costs, by NetworkManager.

use std::time::Duration;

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
    /// Whether it is paid for by the byte, or likely so.
    pub metered: bool,
}

impl Link {
    /// Where nobody says it: a machine without NetworkManager has its network by other means.
    pub const UNKNOWN: Self = Self { online: true, metered: false };

    /// Whether something that nobody waits for may be fetched.
    pub fn is_free(self) -> bool {
        self.online && !self.metered
    }
}

struct Links(Connection);

impl Watched for Links {
    type State = Link;
    type View = Link;
    const SERVICE: &'static str = SERVICE;
    const QUIET: Duration = Duration::from_millis(50);

    fn rule(&self) -> zbus::Result<MatchRule<'static>> {
        Ok(MatchRule::builder().msg_type(Type::Signal).sender(SERVICE)?.path(ROOT)?.build())
    }

    async fn read(&self) -> zbus::Result<Link> {
        let root = properties(&self.0, ROOT, SERVICE).await?;
        // 1 is yes and 3 a guess that it is.
        let metered = matches!(prop::<u32>(&root, "Metered"), Some(1 | 3));
        Ok(Link { online: prop::<u32>(&root, "State") == Some(GLOBAL), metered })
    }

    fn view(&self, state: &Link) -> Link {
        *state
    }
}

/// Tells of it now and each time that it changes, until the bus has gone.
pub async fn follow(system: &Connection, mut hear: impl FnMut(Link)) {
    let mut links = std::pin::pin!(watch(system.clone(), Links(system.clone())));
    while let Some(link) = links.next().await {
        hear(link.unwrap_or(Link::UNKNOWN));
    }
}
