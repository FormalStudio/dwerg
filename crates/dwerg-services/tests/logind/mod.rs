//! A logind that ends no machine.

use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};

use zbus::{Connection, connection::Builder, fdo, interface};

#[derive(Clone, Default)]
pub struct Logind {
    heard: Arc<Mutex<Vec<String>>>,
    /// Something holds up whatever is asked for.
    pub is_held: Arc<AtomicBool>,
}

impl Logind {
    pub async fn on(&self, address: &str) -> Connection {
        let builder = Builder::address(address).unwrap().name("org.freedesktop.login1").unwrap();
        builder.serve_at("/org/freedesktop/login1", self.clone()).unwrap().build().await.unwrap()
    }

    /// What it was asked to do.
    pub fn heard(&self) -> Vec<String> {
        self.heard.lock().unwrap().clone()
    }

    fn hears(&self, what: &str, interactive: bool) -> fdo::Result<()> {
        self.heard.lock().unwrap().push(format!("{what} {interactive}"));
        if self.is_held.load(Ordering::Relaxed) {
            return Err(fdo::Error::AccessDenied("there is an inhibitor".into()));
        }
        Ok(())
    }
}

#[interface(name = "org.freedesktop.login1.Manager")]
impl Logind {
    fn can_reboot(&self) -> &str {
        "yes"
    }

    fn can_power_off(&self) -> &str {
        if self.is_held.load(Ordering::Relaxed) { "challenge" } else { "yes" }
    }

    fn reboot(&self, interactive: bool) -> fdo::Result<()> {
        self.hears("restart", interactive)
    }

    fn power_off(&self, interactive: bool) -> fdo::Result<()> {
        self.hears("power off", interactive)
    }
}
