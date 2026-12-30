//! The role protocol between shell and compositor, generated from `protocol/dwerg-shell-v1.xml`: `server` for the
//! compositor, `client` for the shell. Must never know what either side does with a message, Smithay or GPUI.
//!
//! The XML says what each message means, `docs/PROTOCOL.md` how each role behaves. Both belong to the core owner
//! (`docs/ROADMAP.md`), and PROTOCOL.md says how to ask for a change.

/// The version of the global this code was generated for.
pub const VERSION: u32 = 13;

// The macros below read these files without telling Cargo, which would not build again after a change to one.
const _: [&str; 9] = [
    include_str!("../../../protocol/dwerg-obstruction-v1.xml"),
    include_str!("../../../protocol/dwerg-shell-v1.xml"),
    include_str!("../../../protocol/dwerg-drag-items-v1.xml"),
    include_str!("../../../protocol/dwerg-open-origin-v1.xml"),
    include_str!("../../../protocol/dwerg-test-v1.xml"),
    include_str!("../../../protocol/dwerg-share-v1.xml"),
    include_str!("../../../protocol/xx-hotkey-v1.xml"),
    include_str!("../../../protocol/xdg-session-management-v1.xml"),
    include_str!("../../../protocol/dwerg-saved-session-v1.xml"),
];

/// The compositor's side.
#[cfg(feature = "server")]
#[allow(missing_docs, non_camel_case_types, non_upper_case_globals, unused, clippy::all)]
pub mod server {
    use wayland_protocols::ext::image_capture_source::v1::server::ext_image_capture_source_v1;
    use wayland_protocols::xdg::shell::server::xdg_popup;
    use wayland_server::{self, protocol::*};

    pub mod __interfaces {
        use wayland_protocols::ext::image_capture_source::v1::server::__interfaces::*;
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
    use wayland_protocols::ext::image_capture_source::v1::client::ext_image_capture_source_v1;
    use wayland_protocols::xdg::shell::client::xdg_popup;

    pub mod __interfaces {
        use wayland_client::protocol::__interfaces::*;
        use wayland_protocols::ext::image_capture_source::v1::client::__interfaces::*;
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

/// Overlap reports for a client's own toplevel.
#[allow(missing_docs, non_camel_case_types, non_upper_case_globals, unused, clippy::all)]
pub mod obstruction {
    /// The compositor's side.
    #[cfg(feature = "server")]
    pub mod server {
        use wayland_server::{self, protocol::*};

        pub mod __interfaces {
            use wayland_server::protocol::__interfaces::*;
            wayland_scanner::generate_interfaces!("../../protocol/dwerg-obstruction-v1.xml");
        }
        use self::__interfaces::*;

        wayland_scanner::generate_server_code!("../../protocol/dwerg-obstruction-v1.xml");
    }

    /// An app's side, for the tests.
    #[cfg(feature = "client")]
    pub mod client {
        use wayland_client::{self, protocol::*};

        pub mod __interfaces {
            use wayland_client::protocol::__interfaces::*;
            wayland_scanner::generate_interfaces!("../../protocol/dwerg-obstruction-v1.xml");
        }
        use self::__interfaces::*;

        wayland_scanner::generate_client_code!("../../protocol/dwerg-obstruction-v1.xml");
    }
}

/// `xx-hotkey-v1` of wayland-protocols, which has it among the experimental ones and its crate not at all.
#[allow(missing_docs, non_camel_case_types, non_upper_case_globals, unused, clippy::all)]
pub mod hotkey {
    /// The compositor's side.
    #[cfg(feature = "server")]
    pub mod server {
        use wayland_server::{self, protocol::*};

        pub mod __interfaces {
            use wayland_server::protocol::__interfaces::*;
            wayland_scanner::generate_interfaces!("../../protocol/xx-hotkey-v1.xml");
        }
        use self::__interfaces::*;

        wayland_scanner::generate_server_code!("../../protocol/xx-hotkey-v1.xml");
    }

    /// An app's side, for the tests.
    #[cfg(feature = "client")]
    pub mod client {
        use wayland_client::{self, protocol::*};

        pub mod __interfaces {
            use wayland_client::protocol::__interfaces::*;
            wayland_scanner::generate_interfaces!("../../protocol/xx-hotkey-v1.xml");
        }
        use self::__interfaces::*;

        wayland_scanner::generate_client_code!("../../protocol/xx-hotkey-v1.xml");
    }
}

/// What the portal may show an app, from `protocol/dwerg-share-v1.xml`.
#[allow(missing_docs, non_camel_case_types, non_upper_case_globals, unused, clippy::all)]
pub mod share {
    /// The compositor's side.
    #[cfg(feature = "server")]
    pub mod server {
        use wayland_protocols::ext::image_capture_source::v1::server::ext_image_capture_source_v1;
        use wayland_server::{self, protocol::*};

        pub mod __interfaces {
            use wayland_protocols::ext::image_capture_source::v1::server::__interfaces::*;
            use wayland_server::protocol::__interfaces::*;
            wayland_scanner::generate_interfaces!("../../protocol/dwerg-share-v1.xml");
        }
        use self::__interfaces::*;

        wayland_scanner::generate_server_code!("../../protocol/dwerg-share-v1.xml");
    }

    /// The portal's side.
    #[cfg(feature = "client")]
    pub mod client {
        use wayland_client::{self, protocol::*};
        use wayland_protocols::ext::image_capture_source::v1::client::ext_image_capture_source_v1;

        pub mod __interfaces {
            use wayland_client::protocol::__interfaces::*;
            use wayland_protocols::ext::image_capture_source::v1::client::__interfaces::*;
            wayland_scanner::generate_interfaces!("../../protocol/dwerg-share-v1.xml");
        }
        use self::__interfaces::*;

        wayland_scanner::generate_client_code!("../../protocol/dwerg-share-v1.xml");
    }
}

/// The place a window opens from, in the surface that started it.
#[allow(missing_docs, non_camel_case_types, non_upper_case_globals, unused, clippy::all)]
pub mod origin {
    /// The compositor's side.
    #[cfg(feature = "server")]
    pub mod server {
        use wayland_server::{self, protocol::*};

        pub mod __interfaces {
            use wayland_server::protocol::__interfaces::*;
            wayland_scanner::generate_interfaces!("../../protocol/dwerg-open-origin-v1.xml");
        }
        use self::__interfaces::*;

        wayland_scanner::generate_server_code!("../../protocol/dwerg-open-origin-v1.xml");
    }

    /// An app's side.
    #[cfg(feature = "client")]
    pub mod client {
        use wayland_client::{self, protocol::*};

        pub mod __interfaces {
            use wayland_client::protocol::__interfaces::*;
            wayland_scanner::generate_interfaces!("../../protocol/dwerg-open-origin-v1.xml");
        }
        use self::__interfaces::*;

        wayland_scanner::generate_client_code!("../../protocol/dwerg-open-origin-v1.xml");
    }
}

/// What is said of the things in a drag between apps, from `protocol/dwerg-drag-items-v1.xml`. Every app can use it.
#[allow(missing_docs, non_camel_case_types, non_upper_case_globals, unused, clippy::all)]
pub mod items {
    /// The compositor's side.
    #[cfg(feature = "server")]
    pub mod server {
        use wayland_server::{self, protocol::*};

        pub mod __interfaces {
            use wayland_server::protocol::__interfaces::*;
            wayland_scanner::generate_interfaces!("../../protocol/dwerg-drag-items-v1.xml");
        }
        use self::__interfaces::*;

        wayland_scanner::generate_server_code!("../../protocol/dwerg-drag-items-v1.xml");
    }

    /// An app's side.
    #[cfg(feature = "client")]
    pub mod client {
        use wayland_client::{self, protocol::*};

        pub mod __interfaces {
            use wayland_client::protocol::__interfaces::*;
            wayland_scanner::generate_interfaces!("../../protocol/dwerg-drag-items-v1.xml");
        }
        use self::__interfaces::*;

        wayland_scanner::generate_client_code!("../../protocol/dwerg-drag-items-v1.xml");
    }
}

/// `xdg-session-management-v1` of wayland-protocols, whose crate has the file and no module for it.
#[allow(missing_docs, non_camel_case_types, non_upper_case_globals, unused, clippy::all)]
pub mod session {
    /// The compositor's side.
    #[cfg(feature = "server")]
    pub mod server {
        use wayland_protocols::xdg::shell::server::xdg_toplevel;
        use wayland_server::{self, protocol::*};

        pub mod __interfaces {
            use wayland_protocols::xdg::shell::server::__interfaces::*;
            use wayland_server::protocol::__interfaces::*;
            wayland_scanner::generate_interfaces!("../../protocol/xdg-session-management-v1.xml");
        }
        use self::__interfaces::*;

        wayland_scanner::generate_server_code!("../../protocol/xdg-session-management-v1.xml");
    }

    /// An app's side, for the tests.
    #[cfg(feature = "client")]
    pub mod client {
        use wayland_client::{self, protocol::*};
        use wayland_protocols::xdg::shell::client::xdg_toplevel;

        pub mod __interfaces {
            use wayland_client::protocol::__interfaces::*;
            use wayland_protocols::xdg::shell::client::__interfaces::*;
            wayland_scanner::generate_interfaces!("../../protocol/xdg-session-management-v1.xml");
        }
        use self::__interfaces::*;

        wayland_scanner::generate_client_code!("../../protocol/xdg-session-management-v1.xml");
    }
}

/// What is kept of a session for the next login, from `protocol/dwerg-saved-session-v1.xml`.
#[allow(missing_docs, non_camel_case_types, non_upper_case_globals, unused, clippy::all)]
pub mod saved {
    /// The compositor's side.
    #[cfg(feature = "server")]
    pub mod server {
        use wayland_server::{self, protocol::*};

        pub mod __interfaces {
            use wayland_server::protocol::__interfaces::*;
            wayland_scanner::generate_interfaces!("../../protocol/dwerg-saved-session-v1.xml");
        }
        use self::__interfaces::*;

        wayland_scanner::generate_server_code!("../../protocol/dwerg-saved-session-v1.xml");
    }

    /// The side of the Settings app.
    #[cfg(feature = "client")]
    pub mod client {
        use wayland_client::{self, protocol::*};

        pub mod __interfaces {
            use wayland_client::protocol::__interfaces::*;
            wayland_scanner::generate_interfaces!("../../protocol/dwerg-saved-session-v1.xml");
        }
        use self::__interfaces::*;

        wayland_scanner::generate_client_code!("../../protocol/dwerg-saved-session-v1.xml");
    }
}
