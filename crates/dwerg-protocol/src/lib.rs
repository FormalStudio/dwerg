//! The role protocol between shell and compositor, generated from `protocol/dwerg-shell-v1.xml`: `server` for the
//! compositor, `client` for the shell. Must never know what either side does with a message, Smithay or GPUI.
//!
//! The XML says what each message means, `docs/PROTOCOL.md` how each role behaves. Both belong to the core owner
//! (`docs/ROADMAP.md`), and PROTOCOL.md says how to ask for a change.

/// The version of the global this code was generated for.
pub const VERSION: u32 = 1;

// The macros below read these files without telling Cargo, which would not build again after a change to one.
const _: [&str; 2] =
    [include_str!("../../../protocol/dwerg-shell-v1.xml"), include_str!("../../../protocol/dwerg-test-v1.xml")];

/// The compositor's side.
#[cfg(feature = "server")]
#[allow(missing_docs, non_camel_case_types, non_upper_case_globals, unused, clippy::all)]
pub mod server {
    use wayland_protocols::xdg::shell::server::xdg_popup;
    use wayland_server::{self, protocol::*};

    pub mod __interfaces {
        use wayland_protocols::xdg::shell::server::__interfaces::*;
        use wayland_server::protocol::__interfaces::*;
        wayland_scanner::generate_interfaces!("../../protocol/dwerg-shell-v1.xml");
    }
    use self::__interfaces::*;

    wayland_scanner::generate_server_code!("../../protocol/dwerg-shell-v1.xml");
}

/// The shell's side.
#[cfg(feature = "client")]
#[allow(missing_docs, non_camel_case_types, non_upper_case_globals, unused, clippy::all)]
pub mod client {
    use wayland_client::{self, protocol::*};
    use wayland_protocols::xdg::shell::client::xdg_popup;

    pub mod __interfaces {
        use wayland_client::protocol::__interfaces::*;
        use wayland_protocols::xdg::shell::client::__interfaces::*;
        wayland_scanner::generate_interfaces!("../../protocol/dwerg-shell-v1.xml");
    }
    use self::__interfaces::*;

    wayland_scanner::generate_client_code!("../../protocol/dwerg-shell-v1.xml");
}

/// The global that tests of the filter by client look for, from `protocol/dwerg-test-v1.xml`.
#[cfg(feature = "test")]
#[allow(missing_docs, non_camel_case_types, non_upper_case_globals, unused, clippy::all)]
pub mod test {
    use wayland_server;

    pub mod __interfaces {
        wayland_scanner::generate_interfaces!("../../protocol/dwerg-test-v1.xml");
    }
    use self::__interfaces::*;

    wayland_scanner::generate_server_code!("../../protocol/dwerg-test-v1.xml");
}
