use std::{collections::HashMap, time::Duration};

use async_channel::Sender;
use zbus::{
    Connection, connection,
    fdo::{RequestNameFlags, RequestNameReply},
    interface,
    zvariant::{OwnedValue, Value},
};

const NAME: &str = "org.dwerg.Store";
const PATH: &str = "/org/dwerg/Store";

struct Application(Sender<super::News>);

#[interface(name = "org.freedesktop.Application")]
impl Application {
    fn activate(&self, _platform: HashMap<String, OwnedValue>) {
        self.0.try_send(super::News::Activate).ok();
    }
}

pub async fn begin(send: Sender<super::News>) -> zbus::Result<Option<Connection>> {
    let bus = connection::Builder::session()?.method_timeout(Duration::from_secs(3));
    let bus = bus.serve_at(PATH, Application(send))?.build().await?;
    match bus.request_name_with_flags(NAME, RequestNameFlags::DoNotQueue.into()).await {
        Ok(RequestNameReply::PrimaryOwner | RequestNameReply::AlreadyOwner) => Ok(Some(bus)),
        Ok(_) | Err(zbus::Error::NameTaken) => {
            let platform = HashMap::<&str, Value<'_>>::new();
            bus.call_method(Some(NAME), PATH, Some("org.freedesktop.Application"), "Activate", &(platform,)).await?;
            Ok(None)
        }
        Err(error) => Err(error),
    }
}

#[cfg(test)]
mod tests {
    #[test]
    #[allow(clippy::unwrap_used, reason = "a missing bus or activation fails the test")]
    fn second_start_activates_the_owner() {
        if std::env::var_os("STORE_PRIVATE_BUS").is_none() {
            assert!(
                std::process::Command::new("dbus-run-session")
                    .arg("--")
                    .arg(std::env::current_exe().unwrap())
                    .args(["--exact", "instance::tests::second_start_activates_the_owner"])
                    .env("STORE_PRIVATE_BUS", "1")
                    .status()
                    .unwrap()
                    .success()
            );
            return;
        }
        let (send, receive) = async_channel::unbounded();
        let _owner = async_io::block_on(super::begin(send.clone())).unwrap().unwrap();
        assert!(async_io::block_on(super::begin(send)).unwrap().is_none());
        assert!(matches!(receive.try_recv(), Ok(crate::News::Activate)));
    }
}
