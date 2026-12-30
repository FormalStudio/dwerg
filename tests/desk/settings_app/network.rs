//! The same wireless networks on the installer, the Settings page and the sign-in row.
use super::*;
use crate::quick::fake::WIFI;
use zbus::zvariant::ObjectPath;

const GROUP: &str = "settings/network";

fn nearby() -> (Fake, String) {
    let machine = Fake::start();
    machine.wifi();
    machine.wifi_can(0x40);
    let mut guest = String::new();
    for (name, strength, security, mhz) in
        [("Harbour", 92, 0x100, 5180_u32), ("Campus", 76, 0x200, 6055), ("Guest", 48, 0, 2412)]
    {
        let path = machine.network(name, strength, security, name == "Guest");
        machine.put(
            &path,
            "org.freedesktop.NetworkManager.AccessPoint",
            HashMap::from([("Frequency".into(), mhz.into())]),
        );
        if name == "Guest" {
            guest = path;
        }
    }
    (machine, guest)
}

#[test]
fn network_pictures() {
    let (machine, _) = nearby();
    for scene in [
        "list",
        "password",
        "enterprise",
        "tls",
        "ttls",
        "saved",
        "hidden",
        "progress",
        "failure",
        "hotspot-off",
        "hotspot-on",
        "hotspot-on-revealed",
        "hotspot-setup",
        "hotspot-unsupported",
        "hotspot-wifi",
        "proxy-off",
        "proxy-auto",
        "proxy-manual",
        "proxy-invalid",
    ] {
        let folder = tempfile::tempdir().unwrap();
        fs::create_dir(folder.path().join("dwerg")).unwrap();
        let mut system = Fprintd::start("", 0, &[]);
        system.address.clone_from(&machine.address);
        let desk = Desk::start(&["560x760"]);
        let toml = "[[windows.rule]]\napp = 'org.dwerg.Settings'\nstate = 'maximised'";
        desk.control(&control::Command::Settings { toml: toml.into() });
        let app = Settings::with(desk, folder, system, 0, &format!("wifi:{scene}"), "light", "motion.reduced = true");
        golden!(GROUP, scene, app.picture());
    }
}

struct Browser(std::sync::mpsc::Sender<String>);

#[interface(name = "org.freedesktop.portal.OpenURI")]
impl Browser {
    #[zbus(name = "OpenURI")]
    fn open_uri(
        &self,
        _parent: &str,
        uri: &str,
        _options: HashMap<String, OwnedValue>,
    ) -> zbus::zvariant::OwnedObjectPath {
        self.0.send(uri.to_owned()).unwrap();
        zbus::zvariant::OwnedObjectPath::try_from("/request").unwrap()
    }
}

#[test]
fn network_pictures_sign_in() {
    let (machine, guest) = nearby();
    let path = ObjectPath::try_from(guest).unwrap();
    machine.put(
        WIFI,
        "org.freedesktop.NetworkManager.Device.Wireless",
        HashMap::from([("ActiveAccessPoint".into(), OwnedValue::try_from(Value::from(path)).unwrap())]),
    );
    block_on(async {
        let bus = connection::Builder::address(&*machine.address).unwrap().build().await.unwrap();
        let name = "org.freedesktop.NetworkManager";
        let reply = bus
            .call_method(
                Some(name),
                "/org/freedesktop/NetworkManager/Settings",
                Some("org.freedesktop.NetworkManager.Settings"),
                "ListConnections",
                &(),
            )
            .await
            .unwrap();
        let profiles: Vec<zbus::zvariant::OwnedObjectPath> = reply.body().deserialize().unwrap();
        let args = (&profiles[0], ObjectPath::try_from(WIFI).unwrap(), ObjectPath::try_from("/").unwrap());
        let reply = bus
            .call_method(Some(name), "/org/freedesktop/NetworkManager", Some(name), "ActivateConnection", &args)
            .await
            .unwrap();
        let active: zbus::zvariant::OwnedObjectPath = reply.body().deserialize().unwrap();
        let id = active.as_str().rsplit('/').next().unwrap().parse().unwrap();
        machine.reaches(2, Some((id, "Guest")));
    });
    let (app, _pipewire) = Settings::open_on_machine(DESKTOP, &machine, "network", "light");
    let (send, received) = std::sync::mpsc::channel();
    block_on(app._portal.object_server().at("/org/freedesktop/portal/desktop", Browser(send))).unwrap();
    app.desk.until("the sign-in button is shown", |_| {
        let [red, _, blue, _] = app.desk.capture(1).at(412, 254);
        blue.saturating_sub(red) > 125
    });
    let row = app.without_its_scroll_bar();
    golden!(GROUP, "portal", row);
    app.desk.control(&control::Command::Pointer { x: 443., y: 254. });
    app.desk.frame();
    app.press([443., 254.]);
    let until = Instant::now() + Duration::from_secs(3);
    app.desk.until("the browser is asked to open the sign-in page", |_| {
        if let Ok(url) = received.try_recv() {
            assert_eq!(url, "http://check.example.org/");
            return true;
        }
        if Instant::now() >= until {
            let path = dwerg_test::root().join("artifacts/after-sign-in.png");
            golden::write(&path, &app.desk.capture(1)).unwrap();
            panic!("the portal received no URL after Sign In");
        }
        false
    });
}

#[test]
fn paired_and_network_details() {
    for style in ["light", "dark"] {
        for (page, scene) in [("bluetooth", "bluetooth"), ("network", "wifi"), ("network", "wired")] {
            let machine = Fake::start();
            let at = match scene {
                "bluetooth" => {
                    machine.bluetooth(true);
                    machine.stranger(3, Some("Keyboard"));
                    machine.device(2, "Earbuds", "audio-headset", true, Some(60));
                    let device = format!("{}/dev_AA_BB_CC_DD_EE_02", crate::quick::fake::ADAPTER);
                    machine.put(
                        &device,
                        "org.bluez.Device1",
                        HashMap::from([
                            ("Modalias".into(), Value::from("bluetooth:v004cp200f").try_to_owned().unwrap()),
                            ("Trusted".into(), true.into()),
                        ]),
                    );
                    [440., 218.]
                }
                "wifi" => {
                    machine.wifi();
                    machine.network("Harbour", 85, 0x100, true);
                    machine.connected_profile(WIFI);
                    [440., 218.]
                }
                _ => {
                    machine.wired(100);
                    machine.wired_profile();
                    machine.connected_profile(crate::quick::fake::WIRED);
                    [440., 135.]
                }
            };
            let (app, _pipewire) = Settings::open_on_machine(DESKTOP, &machine, page, style);
            std::thread::sleep(Duration::from_secs(2));
            app.picture();
            app.press(at);
            std::thread::sleep(Duration::from_secs(1));
            golden::check("settings/device-details", &format!("{scene}-{style}"), &app.without_its_scroll_bar())
                .unwrap();
            if page == "network" {
                app.desk.control(&control::Command::Pointer { x: 492., y: 501. });
                app.desk.frame();
                app.desk.wheel(0., 40.);
                app.desk.control(&control::Command::Pointer { x: 1., y: 1. });
                app.desk.frame();
                std::thread::sleep(Duration::from_secs(1));
                golden::check(
                    "settings/device-details",
                    &format!("{scene}-configuration-{style}"),
                    &app.without_its_scroll_bar(),
                )
                .unwrap();
            }
        }
    }
}
