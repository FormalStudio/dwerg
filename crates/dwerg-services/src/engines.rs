//! Input methods in the user's session. XKB layouts have their own list and never use an engine slot.

use std::process::Command;

use zbus::{Connection, Proxy, fdo::DBusProxy};

const FCITX: &str = "org.fcitx.Fcitx5";
type Method = (String, String, String, String, String, String, bool);

/// The framework in use and its engines, by their persistent id and display name.
#[derive(Debug, Default)]
pub struct Engines {
    /// None when the session uses XKB alone.
    pub framework: Option<&'static str>,
    /// The choices for the source menu.
    pub choices: Vec<(String, String)>,
}

async fn fcitx(bus: &Connection) -> zbus::Result<Proxy<'_>> {
    Proxy::new(bus, FCITX, "/controller", "org.fcitx.Fcitx.Controller1").await
}

impl Engines {
    /// Discovery may run the IBus client and belongs on a worker.
    pub fn read() -> Self {
        async_io::block_on(Self::discover()).unwrap_or_default()
    }

    async fn discover() -> zbus::Result<Self> {
        let bus = crate::bus::session().await?;
        let names = DBusProxy::new(&bus).await?.list_names().await?;
        let runs = |name| names.iter().any(|entry| entry.as_str() == name);
        if runs(FCITX) {
            let methods: Vec<Method> = fcitx(&bus).await?.call("AvailableInputMethods", &()).await?;
            let choices = methods
                .into_iter()
                .filter(|(id, ..)| !id.starts_with("keyboard-"))
                .map(|(id, label, ..)| (format!("fcitx5:{id}"), label))
                .collect();
            return Ok(Self { framework: Some("Fcitx 5"), choices });
        }
        if runs("org.freedesktop.IBus")
            || runs("org.freedesktop.portal.IBus")
            || std::env::var_os("IBUS_ADDRESS").is_some()
        {
            let output = Command::new("ibus").arg("list-engine").output()?;
            return Ok(Self::ibus(&String::from_utf8_lossy(&output.stdout)));
        }
        Ok(Self::default())
    }

    fn ibus(list: &str) -> Self {
        let choices = list
            .lines()
            .filter_map(|line| {
                let (id, label) = line.trim().split_once(" - ")?;
                (!id.starts_with("xkb:") && !id.is_empty()).then(|| (format!("ibus:{id}"), label.to_owned()))
            })
            .collect();
        Self { framework: Some("IBus"), choices }
    }
}

fn keyboard_engine<'a>(list: &'a str, layout: &str) -> Option<&'a str> {
    let prefix = format!("xkb:{layout}::");
    list.lines().filter_map(|line| line.trim().split_once(" - ")).map(|(id, _)| id).find(|id| id.starts_with(&prefix))
}

/// Follow the framework's own shortcuts, including changes made outside the shell.
/// The caller runs this on a worker and drops it when the source list changes.
pub async fn follow(framework: &str, mut changed: impl FnMut(String) -> bool) -> zbus::Result<()> {
    use futures_lite::StreamExt;
    if framework == "Fcitx 5" {
        // Controller1 signals changes of group, but not a switch within the group.
        let bus = crate::bus::session().await?;
        let proxy = fcitx(&bus).await?;
        loop {
            let id: String = proxy.call("CurrentInputMethod", &()).await?;
            // Only the bar can compare with its current choice. The shell can switch away and
            // the engine can switch back between two identical replies.
            if !changed(format!("fcitx5:{id}")) {
                break;
            }
            async_io::Timer::after(std::time::Duration::from_secs(1)).await;
        }
    } else if framework == "IBus" {
        let address = Command::new("ibus").arg("address").output()?;
        let address = String::from_utf8_lossy(&address.stdout);
        let bus = zbus::connection::Builder::address(address.trim())?.build().await?;
        let proxy = Proxy::new(&bus, "org.freedesktop.IBus", "/org/freedesktop/IBus", "org.freedesktop.IBus").await?;
        let mut signals = proxy.receive_signal("GlobalEngineChanged").await?;
        let current = Command::new("ibus").arg("engine").output()?;
        if current.status.success() && !changed(format!("ibus:{}", String::from_utf8_lossy(&current.stdout).trim())) {
            return Ok(());
        }
        while let Some(signal) = signals.next().await {
            if let Ok(id) = signal.body().deserialize::<String>()
                && !changed(format!("ibus:{id}"))
            {
                break;
            }
        }
    }
    Ok(())
}

/// Switches on a worker. Returning to a layout also takes the framework out of conversion mode.
pub async fn select(engine: &str, layout: &str) -> zbus::Result<()> {
    if let Some(id) = engine.strip_prefix("fcitx5:") {
        let bus = crate::bus::session().await?;
        let proxy = fcitx(&bus).await?;
        if id.is_empty() {
            let _: () = proxy.call("Deactivate", &()).await?;
        } else {
            let _: () = proxy.call("SetCurrentIM", &(id,)).await?;
        }
    } else if let Some(id) = engine.strip_prefix("ibus:") {
        let list;
        let id = if id.is_empty() {
            let output = Command::new("ibus").arg("list-engine").output()?;
            list = String::from_utf8_lossy(&output.stdout).into_owned();
            keyboard_engine(&list, layout)
                .ok_or_else(|| zbus::Error::Failure(format!("IBus has no keyboard for {layout}")))?
        } else {
            id
        };
        if id.starts_with('-') || !Command::new("ibus").args(["engine", id]).status()?.success() {
            return Err(zbus::Error::Failure("IBus did not switch input methods".into()));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ibus_lists_engines_once_beside_xkb() {
        let list = "Japanese\n  mozc-jp - Mozc\n  xkb:jp::jpn - Japanese\n  anthy - Anthy";
        assert_eq!(keyboard_engine(list, "jp"), Some("xkb:jp::jpn"));
        let engines = Engines::ibus(list);
        assert_eq!(engines.choices, [("ibus:mozc-jp".into(), "Mozc".into()), ("ibus:anthy".into(), "Anthy".into())]);
    }
}
