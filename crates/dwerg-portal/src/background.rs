//! `org.freedesktop.impl.portal.Background`: an app goes on without a window, and is started at login. The frontend remembers
//! what the user has said of it, and writes the file that starts it.

use std::collections::HashMap;

use zbus::{
    Connection, fdo, interface,
    message::Header,
    zvariant::{ObjectPath, OwnedValue},
};

use crate::request::{Results, done, only_frontend};

/// The user has nothing against it.
const ALLOW: u32 = 1;

pub(crate) struct Background;

#[interface(name = "org.freedesktop.impl.portal.Background")]
impl Background {
    /// Which sandboxed apps have windows. The frontend ends one that the user has forbidden this and that is not said to have
    /// any, and leaves all alone after an error. What a window says of itself is not always the id of its sandbox, so nothing
    /// is said until the compositor can tell.
    async fn get_app_state(&self) -> fdo::Result<HashMap<String, OwnedValue>> {
        Err(fdo::Error::Failed("it is not known which apps have windows".into()))
    }

    /// An app has no window any more. Like GNOME's, this lets it go on without a question.
    async fn notify_background(
        &self,
        _handle: ObjectPath<'_>,
        _app_id: String,
        _name: String,
        #[zbus(connection)] bus: &Connection,
        #[zbus(header)] header: Header<'_>,
    ) -> fdo::Result<(u32, Results)> {
        only_frontend(bus, &header).await?;
        Ok(done([("result", ALLOW.into())])?)
    }

    #[zbus(property(emits_changed_signal = "const"), name = "version")]
    fn version(&self) -> u32 {
        1
    }
}
