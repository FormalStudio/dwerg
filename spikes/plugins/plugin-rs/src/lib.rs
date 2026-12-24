//! What a plugin author writes is `indicator.rs`. The rest is what an SDK would hold.

#[cfg(feature = "component")]
mod component;
#[cfg(feature = "core")]
mod core;
#[cfg_attr(feature = "hostile", path = "hostile.rs")]
mod indicator;
#[cfg(not(any(feature = "component", feature = "core")))]
pub mod program;

use proto::{Event, HostCall, Node};

pub use indicator::Indicator as ThePlugin;

pub trait Host {
    fn call(&mut self, call: HostCall) -> u32;
}

pub trait Plugin {
    fn start(settings: &str, host: &mut dyn Host) -> Self;
    fn handle(&mut self, event: Event, host: &mut dyn Host);
    fn view(&self) -> Node;
}
