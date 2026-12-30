use crate::x11::client::x11_app;
use dwerg_comp::control::Command;
use dwerg_test::Desk;
use std::time::Duration;
use x11rb::protocol::xproto::{ChangeWindowAttributesAux, ConnectionExt as _};

#[test]
fn callback_limit() {
    for mode in ["native-own", "native-wait", "native-free", "x11-own", "x11-free"] {
        let desk = Desk::start(&["320x200@100"]);
        let mut client = desk.connect();
        let native = mode.starts_with("native").then(|| client.window("steam_app_123", (160, 100), 0xff000000));
        let x = native.is_none().then(|| {
            let app = x11_app(&desk);
            let window = app.window("limit.exe", (0, 0, 160, 100), 0);
            app.show(window);
            desk.until("mapped", |r| !r.windows.is_empty());
            (app, window)
        });
        desk.advance(Duration::from_secs(1));
        client.sync();
        let start = desk.report().now;
        let mut heard = client.heard.frames;
        let mut presses = vec![];
        for step in 0..500u32 {
            if step % 47 == 1 {
                desk.control(&Command::Key { code: 30, pressed: step / 47 % 2 == 0 });
                presses.push(start + u64::from(step) * 1_000_000);
            }
            let draw = if mode.ends_with("own") {
                step % 20 == 0
            } else if mode.ends_with("wait") {
                step == 0 || client.heard.frames != heard
            } else {
                step % 5 == 0
            };
            if draw {
                heard = client.heard.frames;
                let color = 0xff000001 + step * 7919;
                if let Some(window) = &native {
                    client.draw(&window.surface, (160, 100), color);
                }
                if let Some((app, w)) = &x {
                    app.connection
                        .change_window_attributes(
                            *w,
                            &ChangeWindowAttributesAux::new().background_pixel(color & 0xffffff),
                        )
                        .unwrap();
                    app.connection.clear_area(false, *w, 0, 0, 0, 0).unwrap();
                    app.sync();
                }
            }
            desk.advance(Duration::from_millis(1));
            client.sync();
        }
        desk.advance(Duration::from_millis(50));
        let frames: Vec<_> = desk
            .report()
            .frames
            .into_iter()
            .filter(|f| f.seen_at > start && f.commits.iter().any(|(role, _)| role.is_none()))
            .map(|f| f.seen_at)
            .collect();
        let mut delay: Vec<_> =
            presses.iter().filter_map(|t| frames.iter().find(|f| *f > t).map(|f| (f - t) / 1000)).collect();
        delay.sort_unstable();
        let mut gaps: Vec<_> = frames.windows(2).map(|p| (p[1] - p[0]) / 1000).collect();
        gaps.sort_unstable();
        println!(
            "limit {mode} frames={} gap median/max us={:?}/{:?} input median/max us={:?}/{:?}",
            frames.len(),
            gaps.get(gaps.len() / 2),
            gaps.last(),
            delay.get(delay.len() / 2),
            delay.last()
        );
        assert!(frames.len() > 8);
    }
}
