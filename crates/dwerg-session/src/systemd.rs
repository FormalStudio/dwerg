//! The user's systemd and GDM, as far as the session needs them.

use std::time::Duration;

use zbus::{
    Connection, Result, proxy,
    zvariant::{OwnedObjectPath, Value},
};

/// Name, description, three states, the unit it follows, its path, and a job with its kind and path.
pub type ListedUnit = (String, String, String, String, String, String, OwnedObjectPath, u32, String, OwnedObjectPath);

#[proxy(
    interface = "org.freedesktop.systemd1.Manager",
    default_service = "org.freedesktop.systemd1",
    default_path = "/org/freedesktop/systemd1",
    gen_blocking = false
)]
pub trait Manager {
    fn kill_unit(&self, name: &str, whom: &str, signal: i32) -> Result<()>;
    fn load_unit(&self, name: &str) -> Result<OwnedObjectPath>;
    fn list_units_by_patterns(&self, states: &[&str], patterns: &[&str]) -> Result<Vec<ListedUnit>>;
    fn list_units_by_names(&self, names: &[&str]) -> Result<Vec<ListedUnit>>;
    fn reload(&self) -> Result<()>;
    fn reset_failed_unit(&self, name: &str) -> Result<()>;
    fn restart_unit(&self, name: &str, mode: &str) -> Result<OwnedObjectPath>;
    fn set_environment(&self, assignments: &[String]) -> Result<()>;
    fn set_unit_properties(&self, name: &str, runtime: bool, properties: &[(&str, Value<'_>)]) -> Result<()>;
    fn start_unit(&self, name: &str, mode: &str) -> Result<OwnedObjectPath>;
    fn stop_unit(&self, name: &str, mode: &str) -> Result<OwnedObjectPath>;
    fn subscribe(&self) -> Result<()>;
    fn unset_and_set_environment(&self, names: &[String], assignments: &[String]) -> Result<()>;
    #[zbus(signal)]
    fn job_removed(&self, id: u32, job: OwnedObjectPath, unit: String, result: String) -> Result<()>;
    #[zbus(property(emits_changed_signal = "false"))]
    fn environment(&self) -> Result<Vec<String>>;
}

#[proxy(
    interface = "org.freedesktop.systemd1.Unit",
    default_service = "org.freedesktop.systemd1",
    gen_blocking = false
)]
pub trait Unit {
    #[zbus(property)]
    fn active_state(&self) -> Result<String>;
    #[zbus(property(emits_changed_signal = "false"))]
    fn triggered_by(&self) -> Result<Vec<String>>;
}

#[proxy(
    interface = "org.freedesktop.systemd1.Service",
    default_service = "org.freedesktop.systemd1",
    gen_blocking = false
)]
pub trait Service {
    #[zbus(property(emits_changed_signal = "false"), name = "MainPID")]
    fn main_pid(&self) -> Result<u32>;
    #[zbus(property(emits_changed_signal = "false"))]
    fn bus_name(&self) -> Result<String>;
    #[zbus(property(emits_changed_signal = "false"), name = "Type")]
    fn kind(&self) -> Result<String>;
}

/// Of GDM 51. Each call is taken for the login that the calling process belongs to.
#[proxy(
    interface = "org.gnome.DisplayManager.Manager",
    default_service = "org.gnome.DisplayManager",
    default_path = "/org/gnome/DisplayManager/Manager",
    gen_blocking = false
)]
pub trait LoginScreen {
    fn register_display(&self) -> Result<()>;
    fn register_session(&self) -> Result<()>;
}

pub async fn unit(bus: &Connection, manager: &ManagerProxy<'_>, name: &str) -> Result<UnitProxy<'static>> {
    UnitProxy::builder(bus).path(manager.load_unit(name).await?)?.build().await
}

/// Waits, for so long at most, until none of these units runs, starts or stops. Whether that is so.
pub async fn at_rest(manager: &ManagerProxy<'_>, names: &[&str], most: Duration) -> Result<bool> {
    const STEP: Duration = Duration::from_millis(50);
    let states = ["active", "activating", "deactivating", "reloading"];
    let mut waited = Duration::ZERO;
    while !manager.list_units_by_patterns(&states, names).await?.is_empty() {
        if waited >= most {
            return Ok(false);
        }
        async_io::Timer::after(STEP).await;
        waited += STEP;
    }
    Ok(true)
}
