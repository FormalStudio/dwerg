//! The frontend of the portal, as far as it tells which apps have no window.
#![allow(clippy::unwrap_used, reason = "a test ends at the first thing that is wrong")]

use std::collections::HashMap;

use zbus::{
    Connection,
    connection::Builder,
    interface,
    zvariant::{OwnedValue, Value},
};

const PATH: &str = "/org/freedesktop/background/monitor";

/// What it says of an app, by the names it has for that.
type Told = Vec<HashMap<String, OwnedValue>>;

fn told(apps: &[&[(&str, &str)]]) -> Told {
    let value = |text: &str| OwnedValue::try_from(Value::from(text)).unwrap();
    apps.iter().map(|app| app.iter().map(|(key, text)| ((*key).to_owned(), value(text))).collect()).collect()
}

struct Object(Told);

#[interface(name = "org.freedesktop.background.Monitor")]
impl Object {
    #[zbus(property)]
    fn background_apps(&self) -> Told {
        let copy = |(key, value): (&String, &OwnedValue)| (key.clone(), value.try_clone().unwrap());
        self.0.iter().map(|app| app.iter().map(copy).collect()).collect()
    }
}

pub struct Monitor(pub Connection);

impl Monitor {
    pub async fn start(address: &str, apps: &[&[(&str, &str)]]) -> Self {
        let bus = Builder::address(address).unwrap().serve_at(PATH, Object(told(apps))).unwrap();
        Self(bus.name("org.freedesktop.background.Monitor").unwrap().build().await.unwrap())
    }

    pub async fn tell(&self, apps: &[&[(&str, &str)]]) {
        let object = self.0.object_server().interface::<_, Object>(PATH).await.unwrap();
        object.get_mut().await.0 = told(apps);
        object.get().await.background_apps_changed(object.signal_emitter()).await.unwrap();
    }
}
