//! The proxy, with a `dconf` of the test's own.
#![allow(clippy::unwrap_used, reason = "a test ends at the first thing that is wrong")]

mod players;

use std::{fs, io::ErrorKind, os::unix::fs::PermissionsExt};

use async_io::block_on;
use dwerg_services::proxy::{self, Proxy, ProxyMode, ProxyServer, ProxyStore};
use futures_lite::future::or;
use players::Bus;

#[test]
fn a_proxy_is_written_read_and_followed() {
    let bus = Bus::start();
    let program = bus.folder.path().join("dconf");
    let kept = bus.folder.path().join("kept");
    let kept = kept.display();
    let text = format!("#!/bin/sh\ncase $1 in\ndump) cat '{kept}' 2>/dev/null || :;;\nload) cat > '{kept}';;\nesac\n");
    fs::write(&program, text).unwrap();
    fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).unwrap();
    let store = ProxyStore::with(program);
    block_on(async {
        let (user, dconf) = (bus.connect().await, bus.connect().await);
        let (hears, heard) = async_channel::unbounded();
        let follows = async {
            proxy::follow(&user, &store, |now| hears.try_send(now).unwrap()).await.unwrap();
            panic!("the bus has gone");
        };
        let test = async {
            assert_eq!(heard.recv().await.unwrap(), Proxy::default());
            let wrong = Proxy { mode: ProxyMode::Manual, ..Proxy::default() };
            assert_eq!(proxy::write(&store, wrong).await.unwrap_err().kind(), ErrorKind::InvalidInput);
            let https = ProxyServer { host: "proxy.example.org".into(), port: 3128 };
            let new = Proxy { mode: ProxyMode::Manual, https, ..Proxy::default() };
            proxy::write(&store, new.clone()).await.unwrap();
            assert_eq!(proxy::read(&store).await.unwrap(), new);
            let (path, name) = ("/ca/desrt/dconf/Writer/user", "ca.desrt.dconf.Writer");
            let body = ("/system/proxy/", vec!["mode", "https/host"], "tag");
            dconf.emit_signal(None::<&str>, path, name, "Notify", &body).await.unwrap();
            assert_eq!(heard.recv().await.unwrap(), new);
        };
        or(test, follows).await;
    });
}
