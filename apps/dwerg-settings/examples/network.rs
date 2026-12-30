//! The installer and the network controls with fixed inputs for the headless desk pictures.

#![allow(clippy::unwrap_used, reason = "a missing picture fixture ends the example")]

#[allow(dead_code, reason = "the example uses only network rows")]
#[path = "../src/prefs.rs"]
mod prefs;
#[path = "../src/proxy.rs"]
mod proxy;
#[allow(dead_code, reason = "the example holds the hotspot state still")]
#[path = "../src/network/sharing.rs"]
mod sharing;

use dwerg_services::{
    hotspot::{Hotspot, HotspotError, Protection, Running},
    machine::network::{NetworkManager, WifiNetwork},
    proxy::{Proxy, ProxyMode, ProxyServer, ProxyStore},
};
use dwerg_setup::wifi::{JoinError, Step};
use dwerg_setup_ui::wifi_join::{self as join, Form, Method, Profile, Trust};
use nd::prelude::*;
use sharing::{Fields, Sharing};
use std::rc::Rc;

struct Picture {
    scene: String,
    networks: Vec<WifiNetwork>,
    form: Entity<Form>,
    hotspot: Entity<Sharing>,
    proxy: Entity<proxy::Draft>,
}

impl Render for Picture {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let scene = self.scene.as_str();
        let mut title = "Wi-Fi";
        let content = if scene.starts_with("proxy") {
            title = "Network Proxy";
            self.proxy.update(cx, |draft, cx| draft.page(true, cx))
        } else {
            let mut parts = Vec::new();
            if scene.starts_with("hotspot") {
                title = "Network";
                let row = self.hotspot.update(cx, |s, cx| s.row(cx));
                parts.push(prefs::group(None).rows([row]).build(cx));
            } else if scene == "list" {
                parts.push(join::list(&self.networks, |_, _, _| {}, cx));
            } else {
                if scene != "hidden" {
                    let network =
                        if matches!(scene, "password" | "failure" | "progress") { "Harbour" } else { "Campus" };
                    parts.push(prefs::group(None).rows([prefs::row("network".into(), network).build(cx)]).build(cx));
                }
                if scene == "progress" {
                    parts.push(join::progress(Step::Authenticating, true, |_, _| {}));
                } else {
                    let error = (scene == "failure").then(|| join::failure(JoinError::WrongPassword));
                    parts.push(self.form.update(cx, |f, cx| f.view(error, Rc::new(|_, _, _| {}), cx)));
                }
            }
            prefs::page("wifi-example".into(), true, parts)
        };
        scaffold().toolbar(toolbar().title(title)).content(content)
    }
}

fn main() -> nd::Result<()> {
    Application::new(nd::manifest!()).run(|cx| {
        let scene = std::env::args().nth(1).unwrap();
        let networks = async_io::block_on(async {
            let bus = zbus::Connection::system().await.unwrap();
            NetworkManager::connect(&bus, None).await.unwrap().snapshot().await.unwrap().networks
        });
        let name = match scene.as_str() {
            "hidden" => "",
            "enterprise" | "tls" | "ttls" | "saved" => "Campus",
            _ => "Harbour",
        };
        let saved = match scene.as_str() {
            "tls" => Some(Profile {
                method: Method::Tls,
                trust: Trust::File,
                identity: "mira".into(),
                ca: "/fixtures/campus.pem".into(),
                certificate: "/fixtures/mira.pem".into(),
                key: "/fixtures/mira.key".into(),
                ..Profile::default()
            }),
            "ttls" => Some(Profile {
                method: Method::Ttls,
                trust: Trust::Unchecked,
                identity: "mira".into(),
                ..Profile::default()
            }),
            "saved" => {
                Some(Profile { identity: "mira".into(), server: "campus.example.org".into(), ..Profile::default() })
            }
            _ => None,
        };
        let password =
            cx.new(|_| TextFieldState::default().with_text(if scene == "password" { "passphrase" } else { "" }));
        let form = Form::new(networks.iter().find(|n| n.ssid == name), saved, password, cx);
        let mode = match scene.as_str() {
            "proxy-auto" | "proxy-invalid" => ProxyMode::Automatic,
            "proxy-manual" => ProxyMode::Manual,
            _ => ProxyMode::Off,
        };
        let server = |port| ProxyServer { host: "proxy.example.org".into(), port };
        let proxy = proxy::Draft::new(
            Proxy {
                mode,
                script: if scene == "proxy-invalid" {
                    "example.org".into()
                } else {
                    "https://example.org/proxy.pac".into()
                },
                http: server(8080),
                https: server(8443),
                socks: server(1080),
                ..Proxy::default()
            },
            ProxyStore::default(),
            cx,
        );
        let hotspot = cx.new(|cx| {
            let running = (scene.starts_with("hotspot-on")).then(|| Running {
                name: "Mira’s Laptop".into(),
                interface: "wlan0".into(),
                clients: Some(2),
            });
            let fields = matches!(scene.as_str(), "hotspot-on" | "hotspot-on-revealed" | "hotspot-setup").then(|| {
                Fields::new(
                    Some(Hotspot {
                        name: "Mira’s Laptop".into(),
                        password: "evening swim".to_owned().into(),
                        protection: Protection::Wpa2,
                    }),
                    cx,
                )
            });
            let blocked = (scene == "hotspot-unsupported").then(|| sharing::why(HotspotError::NoAccessPoint));
            Sharing {
                running,
                fields,
                blocked,
                only_wifi: scene == "hotspot-wifi",
                checked: true,
                ..Sharing::default()
            }
        });
        if scene == "hotspot-on-revealed" {
            hotspot.update(cx, Sharing::reveal);
        }
        let options = WindowOptions::main("main").title("Network").size(size(px(560.), px(760.)));
        cx.open_window(options, |_, cx| cx.new(|_| Picture { scene, networks, form, hotspot, proxy }));
    })
}
