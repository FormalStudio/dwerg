//! A firmware update that can wait for Settings to reopen.
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
    mpsc::Sender,
};
use zbus::interface;

type Dict = std::collections::HashMap<&'static str, zbus::zvariant::Value<'static>>;
pub struct Dock {
    pub uri: String,
    pub installed: Sender<String>,
    pub ready: Arc<AtomicBool>,
    pub restart: bool,
}

#[interface(name = "org.freedesktop.fwupd")]
impl Dock {
    #[zbus(property)]
    fn daemon_version(&self) -> &str {
        "2.0"
    }

    fn get_devices(&self) -> Vec<Dict> {
        vec![Dict::from([
            ("DeviceId", "dock".into()),
            ("Name", "Thunderbolt Dock".into()),
            ("Version", "1.0".into()),
            ("Flags", 34_u64.into()),
            ("UpdateState", (if self.restart { 4_u32 } else { 0_u32 }).into()),
        ])]
    }

    fn get_upgrades(&self, _device: &str) -> Vec<Dict> {
        vec![Dict::from([
            ("Version", "2.0".into()),
            ("Description", "<p>Improves <em>charging</em>.</p><ul><li>Faster wake.</li></ul>".into()),
            ("Uri", self.uri.clone().into()),
        ])]
    }

    async fn install(
        &mut self,
        device: String,
        _file: zbus::zvariant::OwnedFd,
        _options: std::collections::HashMap<String, zbus::zvariant::OwnedValue>,
    ) {
        self.installed.send(device).unwrap();
        while !self.ready.load(Ordering::Acquire) {
            async_io::Timer::after(std::time::Duration::from_millis(10)).await;
        }
        self.restart = true;
    }
}
