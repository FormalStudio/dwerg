//! Who sees which global.

use dwerg_test::{Client, Desk, Role};

const PRIVILEGED: &str = "dwerg_test_privileged_v1";
const ROLES: &str = "dwerg_shell_v1";
const SANDBOX: &str = "wp_security_context_manager_v1";

#[test]
fn a_global_is_announced_only_to_who_may_use_it() {
    let desk = Desk::start(&["640x480"]);
    let sees = |client: Option<Client>| {
        let client = client.map_or_else(|| desk.connect(), |client| desk.connect_as(client));
        [ROLES, PRIVILEGED, SANDBOX, "wl_compositor"].map(|interface| client.sees(interface))
    };
    assert_eq!(sees(Some(Client::Shell)), [true, true, true, true]);
    assert_eq!(sees(Some(Client::Lock)), [true, false, false, true]);
    assert_eq!(sees(None), [false, false, true, true]);
    assert_eq!(sees(Some(Client::Sandboxed)), [false, false, false, true]);
}

#[test]
fn a_wrong_request_ends_that_client_only() {
    let mut desk = Desk::start(&["640x480"]);
    let mut good = desk.connect_as(Client::Shell);
    let mut bad = desk.connect_as(Client::Shell);
    let panel = bad.surface(Role::Panel, "", Some(0), (0, 32));
    panel.role.set_size(-1, 32);
    assert_eq!(bad.error(), ("dwerg_surface_v1".into(), 1));

    let mut lock = desk.connect_as(Client::Lock);
    let surface = lock.compositor.create_surface(&lock.handle, ());
    let shell = lock.shell.as_ref().unwrap();
    shell.get_surface(&surface, Role::Panel, String::new(), Some(&lock.outputs[0]), &lock.handle, ());
    assert_eq!(lock.error(), ("dwerg_shell_v1".into(), 1));

    good.surface(Role::Panel, "", Some(0), (0, 32));
    assert!(desk.is_alive());
}
