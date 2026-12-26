//! What apps are told of the user's settings: dark or light, the accent, contrast and reduced motion. The rest, such as
//! the fonts, is GNOME's own keys, which the shell writes and GTK's backend reads.
//!
//! GTK's backend has dark and contrast as well, from those keys, and they can say something else for a while. So it is
//! asked from here and not by the portal itself, which would pass on what both say.

use std::{
    collections::HashMap,
    sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError},
};

use dwerg_settings::{Accent, Colour, Either, Scheme, Settings, Watch};
use zbus::{
    Connection, connection,
    export::ordered_stream::OrderedStreamExt,
    fdo, interface,
    object_server::SignalEmitter,
    proxy,
    proxy::CacheProperties,
    zvariant::{OwnedValue, Value},
};

use crate::{screencast::ScreenCast, screenshot::Screenshot};

const NAME: &str = "org.freedesktop.impl.portal.desktop.dwerg";
const PATH: &str = "/org/freedesktop/portal/desktop";
const APPEARANCE: &str = "org.freedesktop.appearance";

type Namespaces = HashMap<String, HashMap<String, OwnedValue>>;

#[proxy(
    interface = "org.freedesktop.impl.portal.Settings",
    default_service = "org.freedesktop.impl.portal.desktop.gtk",
    default_path = "/org/freedesktop/portal/desktop",
    gen_blocking = false
)]
trait Gtk {
    fn read_all(&self, namespaces: &[String]) -> zbus::Result<Namespaces>;
    fn read(&self, namespace: &str, key: &str) -> zbus::Result<OwnedValue>;
    #[zbus(signal)]
    fn setting_changed(&self, namespace: &str, key: &str, value: Value<'_>) -> zbus::Result<()>;
}

/// The keys of [`APPEARANCE`].
#[derive(Clone)]
struct Look {
    dark: bool,
    accent: (f64, f64, f64),
    reduced_motion: bool,
}

impl Look {
    fn of(settings: &Settings) -> Self {
        Self {
            dark: settings.appearance.style == Scheme::Dark,
            accent: rgb(&settings.appearance.accent),
            reduced_motion: settings.motion.reduced,
        }
    }

    fn keys(&self) -> [(&'static str, Value<'static>); 4] {
        [
            // Light is GNOME's, which is no preference: an app that is dark by itself, like one for films, stays so.
            ("color-scheme", u32::from(self.dark).into()),
            ("accent-color", self.accent.into()),
            // The setting for more of it is WP 4D.
            ("contrast", 0_u32.into()),
            ("reduced-motion", u32::from(self.reduced_motion).into()),
        ]
    }
}

/// The colours are libadwaita's.
fn rgb(accent: &Either<Accent, Colour>) -> (f64, f64, f64) {
    let [red, green, blue] = match accent {
        Either::That(colour) => {
            let [red, green, blue, _] = colour.rgba();
            [red, green, blue]
        }
        Either::This(accent) => match accent {
            // What the picture and the theme have is WP 2P.
            Accent::Blue | Accent::Wallpaper | Accent::Theme => [0x35, 0x84, 0xe4],
            Accent::Teal => [0x21, 0x90, 0xa4],
            Accent::Green => [0x3a, 0x94, 0x4a],
            Accent::Yellow => [0xc8, 0x88, 0x00],
            Accent::Orange => [0xed, 0x5b, 0x00],
            Accent::Red => [0xe6, 0x2d, 0x42],
            Accent::Pink => [0xd5, 0x61, 0x99],
            Accent::Purple => [0x91, 0x41, 0xac],
            Accent::Slate => [0x6f, 0x83, 0x96],
        },
    };
    let part = |of: u8| f64::from(of) / 255.;
    (part(red), part(green), part(blue))
}

/// Whether an app asks for our keys. A name can end in a star, and none at all is everything.
fn are_asked_for(namespaces: &[String]) -> bool {
    let is_ours = |name: &String| match name.strip_suffix('*') {
        Some(start) => APPEARANCE.starts_with(start),
        None => name.is_empty() || name == APPEARANCE,
    };
    namespaces.is_empty() || namespaces.iter().any(is_ours)
}

fn lock(now: &Mutex<Option<Look>>) -> MutexGuard<'_, Option<Look>> {
    now.lock().unwrap_or_else(PoisonError::into_inner)
}

struct Backend {
    /// Nothing is the defaults, for a user without a home.
    now: Arc<Mutex<Option<Look>>>,
    gtk: GtkProxy<'static>,
}

impl Backend {
    fn keys(&self) -> [(&'static str, Value<'static>); 4] {
        lock(&self.now).get_or_insert_with(|| Look::of(&Settings::default())).keys()
    }
}

#[interface(name = "org.freedesktop.impl.portal.Settings")]
impl Backend {
    async fn read_all(&self, namespaces: Vec<String>) -> fdo::Result<Namespaces> {
        let mut all = self.gtk.read_all(&namespaces).await.unwrap_or_else(|error| {
            tracing::warn!("GTK's backend does not say what is set: {error}");
            Namespaces::new()
        });
        all.remove(APPEARANCE);
        if are_asked_for(&namespaces) {
            let ours = self.keys().into_iter().map(|(key, value)| Ok((key.to_owned(), value.try_to_owned()?)));
            all.insert(APPEARANCE.into(), ours.collect::<zbus::zvariant::Result<_>>().map_err(zbus::Error::from)?);
        }
        Ok(all)
    }

    async fn read(&self, namespace: &str, key: &str) -> fdo::Result<OwnedValue> {
        if namespace != APPEARANCE {
            return Ok(self.gtk.read(namespace, key).await?);
        }
        let ours = self.keys().into_iter().find(|(name, _)| *name == key);
        let (_, value) = ours.ok_or_else(|| fdo::Error::Failed(format!("there is no {namespace} {key}")))?;
        Ok(value.try_to_owned().map_err(zbus::Error::from)?)
    }

    #[zbus(signal)]
    async fn setting_changed(to: &SignalEmitter<'_>, namespace: &str, key: &str, value: Value<'_>) -> zbus::Result<()>;

    #[zbus(property(emits_changed_signal = "const"), name = "version")]
    fn version(&self) -> u32 {
        1
    }
}

async fn tell(bus: &Connection, before: &Look, now: &Look) -> zbus::Result<()> {
    let to = SignalEmitter::new(bus, PATH)?;
    for ((key, value), _) in now.keys().into_iter().zip(before.keys()).filter(|(now, before)| now != before) {
        Backend::setting_changed(&to, APPEARANCE, key, value).await?;
    }
    Ok(())
}

/// Answers for as long as the bus is there.
pub async fn serve() -> zbus::Result<()> {
    let variable = |name: &str| std::env::var_os(name);
    let now = Arc::<Mutex<Option<Look>>>::default();
    let apps = Arc::<OnceLock<Connection>>::default();
    let changed = {
        let (now, apps) = (now.clone(), apps.clone());
        move |settings: Settings, _| {
            let new = Look::of(&settings);
            let before = lock(&now).replace(new.clone());
            // Without a bus yet nobody has asked for what was before.
            if let (Some(bus), Some(before)) = (apps.get(), before) {
                let told = async_io::block_on(tell(bus, &before, &new));
                told.unwrap_or_else(|error| tracing::error!("apps are not told of a change: {error}"));
            }
        }
    };
    let watch = dwerg_settings::user_file(variable)
        .map(|file| Watch::start(&file, dwerg_settings::kept_file(variable), changed))
        .map(|(settings, _, watch)| {
            // The watch may have seen a newer one by now.
            lock(&now).get_or_insert_with(|| Look::of(&settings));
            watch
        });
    if let Some(Err(error)) = &watch {
        tracing::error!("the settings are not followed: {error}");
    }

    crate::screenshot::clean_up();
    let bus = connection::Builder::session()?.build().await?;
    let gtk = GtkProxy::builder(&bus).cache_properties(CacheProperties::No).build().await?;
    let mut others = gtk.receive_setting_changed().await?;
    bus.object_server().at(PATH, Backend { now, gtk }).await?;
    bus.object_server().at(PATH, Screenshot).await?;
    let casts = ScreenCast::default();
    bus.object_server().at(PATH, casts.clone()).await?;
    bus.executor().spawn(casts.follow_frontend(bus.clone()), "the frontend").detach();
    // It is set only here.
    let _ = apps.set(bus.clone());
    bus.request_name(NAME).await?;
    let to = SignalEmitter::new(&bus, PATH)?;
    while let Some(signal) = others.next().await {
        let SettingChangedArgs { namespace, key, value, .. } = signal.args()?;
        if namespace != APPEARANCE {
            Backend::setting_changed(&to, namespace, key, value).await?;
        }
    }
    Ok(())
}
