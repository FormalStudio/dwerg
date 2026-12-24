#![allow(non_upper_case_globals, non_camel_case_types, unused, clippy::all)]
use smithay::reexports::wayland_server;
use smithay::reexports::wayland_server::protocol::*;

pub mod __interfaces {
    use smithay::reexports::wayland_server::protocol::__interfaces::*;
    wayland_scanner::generate_interfaces!("../protocol/dwerg-shell-spike-v1.xml");
}
use self::__interfaces::*;

wayland_scanner::generate_server_code!("../protocol/dwerg-shell-spike-v1.xml");
