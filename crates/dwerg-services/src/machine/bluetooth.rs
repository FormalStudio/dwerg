//! Bluetooth, by BlueZ. The address of a device says whose it is, and goes into no log.

pub use fs_bluez::state::{Device, DeviceState};
use fs_bluez::{Bluez, state::AdapterState};
use futures_lite::future;
use zbus::Connection;

/// What there is of it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Bluetooth {
    /// Whether the machine has an adapter.
    pub exists: bool,
    /// Whether that is on.
    pub is_on: bool,
    /// Whether it is on its way there or off.
    pub turns: bool,
    /// The devices that the user has paired, those in use first and then by name.
    pub devices: Vec<Device>,
}

/// The connection to it, for what is to be done.
#[derive(Clone)]
pub struct Control(Bluez);

fn now(bluez: &Bluez) -> Bluetooth {
    let state = bluez.state();
    let Some(adapter) = state.default_adapter().cloned() else { return Bluetooth::default() };
    let mut devices = state.devices_of(&adapter.path);
    devices.retain(|device| device.paired);
    devices.sort_by_key(|device| (!device.connected, device.label().to_lowercase()));
    // It changes all the time, and nobody shows it.
    devices.iter_mut().for_each(|device| device.rssi = None);
    let turns = matches!(adapter.state, AdapterState::Enabling | AdapterState::Disabling);
    Bluetooth { exists: true, is_on: adapter.powered, turns, devices }
}

/// Tells of it now and each time that it changes, until the bus ends. `begin` is given what it is used by.
pub async fn follow(
    bus: &Connection,
    begin: impl FnOnce(Control),
    mut hear: impl FnMut(Bluetooth),
) -> fs_bluez::Result<()> {
    let (bluez, events, monitor) = Bluez::connect(bus).await?;
    begin(Control(bluez.clone()));
    let tells = async {
        let mut told = None;
        loop {
            let now = now(&bluez);
            if told.as_ref() != Some(&now) {
                told = Some(now.clone());
                hear(now);
            }
            if events.recv().await.is_err() {
                return;
            }
            // One change of a device is several events.
            while events.try_recv().is_ok() {}
        }
    };
    future::or(monitor.run(), tells).await;
    Ok(())
}

impl Control {
    /// Turns the adapter on or off.
    pub async fn turn(&self, on: bool) -> fs_bluez::Result<()> {
        let Some(adapter) = self.0.state().default_adapter().map(|adapter| adapter.path.clone()) else { return Ok(()) };
        self.0.set_powered(&adapter, on).await
    }

    /// Connects a device or ends that.
    pub async fn connect(&self, device: &Device, on: bool) -> fs_bluez::Result<()> {
        match on {
            true => self.0.connect_device(device.address).await,
            false => self.0.disconnect_device(device.address).await,
        }
    }
}
