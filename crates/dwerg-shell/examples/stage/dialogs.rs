//! Fixed requests on the real agents' channel. Only the test example has these callers.

use dwerg_services::{
    agents::{About, Check, Field, Kind, List, Process, Question, Row},
    machine::{
        Told,
        bluetooth::{Bluetooth, Device, Wants},
        network::{ConnectionState, Link, Security, SignalStrength, Snapshot, WifiNetwork},
    },
};
use dwerg_shell::{apps::Apps, dialogs::ask, machine::Machine, model::Desktop};
use dwerg_ui::gpui::{App, Entity};

fn question(case: &str) -> Question {
    let password = |label: &str| Field { label: label.into(), hidden: true, ..Field::default() };
    let check = |label: &str| Check { label: label.into(), on: false };
    let mut q = Question { cancel: Some("Cancel".into()), ..Question::default() };
    let device = "Lina’s Phone".to_owned();
    let (kind, title, message, yes) = match case {
        "unlock" | "wrong" => {
            q.fields.push(password("Password"));
            if case == "wrong" {
                q.note = Some("Incorrect password. Try again.".into());
            }
            (Kind::Unlock, "Unlock Login Keyring", "Enter your password to unlock the login keyring.", "Unlock")
        }
        "new" => {
            q.fields = vec![password("Password"), password("Confirm Password")];
            (Kind::NewPassword, "New Keyring Password", "Choose a password for “Personal”.", "Create")
        }
        "confirm" => (Kind::Confirm, "Allow Access?", "Allow access to the login keyring?", "Allow"),
        "wifi" | "enterprise" | "vpn" => {
            let name = match case {
                "wifi" => "Harbour",
                "enterprise" => "Campus",
                _ => "Office",
            };
            q.about = Some(About::Network {
                name: name.into(),
                ssid: (case == "wifi").then(|| name.into()),
                security: (case == "wifi").then_some(Security::WpaPsk),
                identity: (case != "wifi").then(|| "lina".into()),
                enterprise: case == "enterprise",
                retry: false,
            });
            q.fields.push(password("Password"));
            if case == "vpn" {
                q.fields.push(password("Group Password"));
            }
            q.checks.push(check("Save Password"));
            (if case == "vpn" { Kind::Vpn } else { Kind::Network }, "", "", "Connect")
        }
        "mount" => {
            q.caller = Some("org.example.Files".into());
            q.fields.push(password("Password"));
            q.lists.push(List {
                label: "Remember Password".into(),
                rows: ["Never", "Until Logout", "Forever"]
                    .map(|label| Row { label: label.into(), ..Row::default() })
                    .into(),
                taken: Some(0),
            });
            (Kind::Mount, "Unlock “Archive”", "This drive is encrypted.", "Unlock")
        }
        "busy" => {
            q.processes =
                vec![Process { name: "Files".into(), id: 2213 }, Process { name: "Text Editor".into(), id: 5071 }];
            (Kind::Busy, "Drive Is Busy", "Close these apps before ejecting “Archive”.", "Unmount Anyway")
        }
        "choose" => (Kind::Choose, "Connect to “Studio”?", "The server is asking to connect as a guest.", "Connect"),
        "file" => {
            let (file, size) = ("Coastline.jpg".into(), Some(4_600_000));
            q.about = Some(About::File { device, file, size, more: 0, code: None });
            q.checks.push(check("Accept all"));
            q.cancel = Some("Decline".into());
            (Kind::Receive, "", "", "Accept")
        }
        "quickshare" | "airdrop" => {
            let (file, size) = ("IMG_4352.jpg".into(), Some(3_200_000));
            let is_apple = case == "airdrop";
            let (more, code) = if is_apple { (0, None) } else { (19, Some("4831".into())) };
            q.about = Some(About::File { device, file, size, more, code });
            q.note = is_apple.then(|| "AirDrop does not verify this name".into());
            q.cancel = Some("Decline".into());
            (Kind::Receive, "", "", "Accept")
        }
        "service" => {
            q.about = Some(About::Service { device, service: "sound and calls" });
            q.checks.push(check("Always allow this device"));
            (Kind::Pairing, "", "", "Allow")
        }
        _ => {
            let wants = match case {
                "display" => {
                    q.cancel = None;
                    Wants::Type { code: "063182".into(), typed: 2 }
                }
                "code" => Wants::Confirm("063182".into()),
                "pin" => {
                    q.fields.push(password("PIN"));
                    Wants::Pin
                }
                "number" => {
                    q.fields.push(password("Code"));
                    Wants::Number
                }
                _ => Wants::Allow,
            };
            q.about = Some(About::Pairing { device, wants });
            (Kind::Pairing, "", "", if case == "display" { "Cancel" } else { "Pair" })
        }
    };
    Question { kind, title: title.into(), message: message.into(), choices: vec![yes.into()], ..q }
}

#[allow(clippy::expect_used, reason = "a missing answer fails the scene")]
pub(super) fn show(case: String, desktop: Entity<Desktop>, machine: Entity<Machine>, apps: Entity<Apps>, cx: &mut App) {
    machine.update(cx, |machine, cx| {
        let phone = Device { alias: "Lina’s Phone".into(), icon: "phone".into(), ..Device::default() };
        machine.hear(Told::Bluetooth(Bluetooth { devices: vec![phone], ..Bluetooth::default() }), cx);
        let network = WifiNetwork {
            device: Default::default(),
            ssid: "Harbour".into(),
            signal: SignalStrength::from_percent(84),
            security: Security::Wpa2Psk,
            known: true,
            hidden: false,
            visible: true,
            state: ConnectionState::Connecting,
            bssid: String::new(),
            frequency: None,
            max_bitrate: None,
            link: Link::default(),
        };
        machine.hear(
            Told::Network(Some(Snapshot { wifi_enabled: true, devices: Vec::new(), networks: vec![network] })),
            cx,
        );
    });
    let (_, asker) = ask::listen(desktop.clone(), machine, apps, cx);
    cx.spawn(async move |cx| {
        let mut prompt = question(&case);
        if case == "confirm" {
            let app = "org.example.Notes";
            while !desktop.read_with(cx, |desk, _| desk.recent().any(|(_, window)| window.app_id == app)) {
                cx.background_executor().timer(std::time::Duration::from_millis(20)).await;
            }
            prompt.caller = Some(app.into());
        }
        let retry = if case == "wrong" {
            let mut first = asker.ask(question("unlock"));
            if !first.answer().await.is_some_and(|answer| answer.values[0].as_str() == "asdf") {
                return;
            }
            let folder = std::env::var("XDG_DATA_HOME").expect("stage folder");
            let path = std::path::Path::new(&folder).join("retry");
            while !path.exists() {
                cx.background_executor().timer(std::time::Duration::from_millis(20)).await;
            }
            prompt.replaces = Some(first.id);
            Some(first)
        } else {
            None
        };
        let mut pending = asker.ask(prompt.clone());
        drop(retry);
        let answer = pending.answer().await;
        let correct = if case == "display" {
            answer.is_none()
        } else {
            answer.is_some_and(|answer| {
                let expected = match case.as_str() {
                    "number" => "12",
                    "wifi" => "asdfasdf",
                    _ => "asdf",
                };
                answer.choice == 0
                    && answer.values.len() == prompt.fields.len()
                    && answer.values.iter().all(|value| value.as_str() == expected)
                    && answer.checks == vec![false; prompt.checks.len()]
                    && answer.lists == prompt.lists.iter().map(|list| list.taken).collect::<Vec<_>>()
            })
        };
        if correct {
            let folder = std::env::var("XDG_DATA_HOME").expect("stage folder");
            std::fs::write(std::path::Path::new(&folder).join("answered"), &case).expect("the answer");
        }
    })
    .detach();
}
