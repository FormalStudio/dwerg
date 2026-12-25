//! After the session: the user's systemd is as it was before. It goes on when the user is logged in elsewhere as well, or
//! has programs that outlive a login, and the next desktop finds it.

use std::{io::ErrorKind, path::Path, time::Duration};

use zbus::Connection;

use crate::{
    Failure, autostart,
    environment::{Changes, DISPLAY, parse, undo},
    folder,
    systemd::{ManagerProxy, ServiceProxy, at_rest},
};

/// What the session has changed, in its folder.
pub const CHANGES: &str = "environment.json";

/// The last step of `dwerg-leader.service`, however the session ended.
pub fn restore() -> Result<(), Failure> {
    let folder = folder()?;
    async_io::block_on(async {
        let bus = Connection::session().await?;
        let manager = ManagerProxy::new(&bus).await?;
        environment(&manager, &folder).await?;
        leftovers(&bus, &manager).await?;
        autostart::forget(&manager).await
    })
}

/// Takes back what the session has set. Nothing the second time.
pub async fn environment(manager: &ManagerProxy<'_>, folder: &Path) -> Result<(), Failure> {
    let file = folder.join(CHANGES);
    let text = match std::fs::read(&file) {
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(()),
        text => text?,
    };
    let changes: Changes = serde_json::from_slice(&text)?;
    let (unset, set) = undo(changes, &parse(manager.environment().await?));
    manager.unset_and_set_environment(&unset, &set).await?;
    Ok(std::fs::remove_file(file)?)
}

/// Ends the services that were started for this session and are no part of it, like those the bus starts for whoever asks.
/// They have its environment, and the next desktop would get its answers from them.
async fn leftovers(bus: &Connection, manager: &ManagerProxy<'_>) -> Result<(), Failure> {
    let mut stopped = Vec::new();
    for (name, .., path, _, _, _) in manager.list_units_by_patterns(&["active", "activating"], &["*.service"]).await? {
        let service = ServiceProxy::builder(bus).path(path)?.build().await?;
        let environment = std::fs::read(format!("/proc/{}/environ", service.main_pid().await?)).unwrap_or_default();
        let ours = format!("WAYLAND_DISPLAY={DISPLAY}");
        if environment.split(|byte| *byte == 0).any(|one| one == ours.as_bytes())
            && manager.stop_unit(&name, "replace").await.is_ok()
        {
            stopped.push(name);
        }
    }
    let names: Vec<_> = stopped.iter().map(String::as_str).collect();
    if !names.is_empty() && !at_rest(manager, &names, Duration::from_secs(5)).await? {
        tracing::warn!("some of these are still there: {}", names.join(", "));
    }
    Ok(())
}
