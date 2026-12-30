//! Exercise the actual GPUI press and release path, including the repeat bit
//! that a semantic action alone cannot simulate.
use super::*;
use gpui::{KeyDownEvent, KeyUpEvent, MouseButton, MouseDownEvent, MouseUpEvent, PlatformInput};

#[derive(Clone, Copy, Debug)]
enum Press {
    DoubleClick,
    HeldEnter,
    DownOn(&'static str),
    FingerOn(&'static str),
    EarlyTap,
    Covered,
    Interrupted,
    ReleaseEnter,
}

fn across_questions(narrow: bool, build: bool, press: Press) -> bool {
    let (mut cx, host, window, news) = desktop(narrow);
    let id = window.id();
    let handle = host.window_handle(id).unwrap();
    let News::Loaded(catalog) = news.recv_blocking().unwrap() else { unreachable!() };
    let (backend, engine) = support::recorded(catalog.clone());
    let first = if build {
        let mut recipe = support::recipe("spotify");
        if let Question::Build(scripts) = &mut recipe {
            scripts[0].files[0].1 = "line=value\n".repeat(120);
        }
        recipe
    } else {
        Question::Built(vec![support::built()])
    };
    let mut next = support::built();
    next.package = "next-package".into();
    *engine.questions.lock().unwrap() = vec![first, Question::Built(vec![next])];
    let (send, events) = async_channel::unbounded();
    let settle = |cx: &mut HeadlessAppContext| {
        for _ in 0..6 {
            cx.run_until_parked();
            cx.update_window(handle, |_, window, cx| window.simulate_next_frame(cx)).unwrap();
            cx.update(|cx| {
                host.pump(cx);
                host.draw(cx);
            });
        }
    };
    let input = |cx: &mut HeadlessAppContext, event| {
        cx.update_window(handle, |_, window, cx| window.dispatch_event(event, cx)).unwrap();
        settle(cx);
    };
    let open = |cx: &mut HeadlessAppContext| {
        cx.update(|cx| host.update(cx, |app| window.root().read(app).question().map(|(id, _)| id)))
    };
    let focus = |cx: &mut HeadlessAppContext, name: &str| {
        cx.update(|cx| {
            host.update(cx, |app| {
                let node = app.node_with_id(id, name).unwrap().0;
                assert!(app.focus(id, node));
            })
        });
        settle(cx);
    };
    cx.update(|cx| {
        host.update(cx, |app| {
            window.root().update(app, |view, cx| {
                view.send = send;
                view.loading = false;
                view.catalog = async_io::block_on(backend.load());
                view.store = backend;
                let spotify = catalog.get(&AppId("com.spotify.Client".into())).unwrap();
                view.begin(Change::Install(spotify.name.clone(), spotify.offers[1].clone()), cx);
                next_review(view, &events, cx);
            })
        })
    });
    settle(&mut cx);
    let advance = |cx: &mut HeadlessAppContext, ms| {
        cx.advance_clock(Duration::from_millis(ms));
        settle(cx);
    };
    advance(&mut cx, 500);
    if build {
        input(
            &mut cx,
            PlatformInput::Scroll(gpui::ScrollEvent {
                position: gpui::point(gpui::px(180.), gpui::px(300.)),
                delta: gpui::ScrollDelta::Pixels(gpui::point(gpui::px(0.), gpui::px(-90000.))),
                ..Default::default()
            }),
        );
    }
    let control = if let Press::DownOn(name) | Press::FingerOn(name) = press { name } else { "approve" };
    let bounds =
        |cx: &mut HeadlessAppContext| cx.update(|cx| host.update(cx, |app| app.bounds_of(id, control).unwrap()));
    let from = bounds(&mut cx);
    let x = from.origin.x + 30.;
    let y = from.origin.y + from.size.height * 0.6;
    let position = gpui::point(gpui::px(x), gpui::px(y));
    let button = MouseButton::Left;
    let modifiers = gpui::Modifiers::default();
    let down = |click_count| {
        PlatformInput::MouseDown(MouseDownEvent { button, position, modifiers, click_count, first_mouse: false })
    };
    let up = |click_count| PlatformInput::MouseUp(MouseUpEvent { button, position, modifiers, click_count });
    let enter = |is_held| {
        PlatformInput::KeyDown(KeyDownEvent {
            keystroke: gpui::Keystroke::parse("enter").unwrap(),
            is_held,
            prefer_character_input: false,
        })
    };
    let release = || PlatformInput::KeyUp(KeyUpEvent { keystroke: gpui::Keystroke::parse("enter").unwrap() });
    let finger = |phase| {
        PlatformInput::Touch(gpui::TouchEvent {
            id: gpui::TouchId(1),
            phase,
            position,
            predicted_position: None,
            force: None,
        })
    };
    let cover = |cx: &mut HeadlessAppContext| {
        use gpui::AppContext as _;
        let other =
            cx.open_window(gpui::size(gpui::px(1040.), gpui::px(760.)), |_, cx| cx.new(|_| gpui::Empty)).unwrap();
        cx.update_window(other.into(), |_, w, _| w.activate_window()).unwrap();
        settle(cx);
        cx.update_window(handle, |_, w, _| assert!(!w.is_window_active())).unwrap();
    };
    let one = open(&mut cx).unwrap();
    match press {
        Press::DoubleClick | Press::EarlyTap | Press::Covered | Press::Interrupted | Press::ReleaseEnter => {
            input(&mut cx, down(1));
            input(&mut cx, up(1));
            if matches!(press, Press::Covered) {
                cover(&mut cx);
            }
        }
        Press::HeldEnter => {
            focus(&mut cx, "approve");
            input(&mut cx, enter(false));
        }
        Press::FingerOn(_) => input(&mut cx, finger(gpui::TouchPhase::Started)),
        Press::DownOn(_) => input(&mut cx, down(1)),
    }
    cx.update(|cx| {
        host.update(cx, |app| {
            window.root().update(app, |view, cx| {
                if matches!(press, Press::DownOn(_) | Press::FingerOn(_) | Press::HeldEnter) && view.reviewing() {
                    // A separate answer replaces the list without an intervening frame.
                    view.answer_to(one, true);
                }
                assert!(!view.reviewing(), "first answer failed for {press:?}");
                next_review(view, &events, cx);
            });
        })
    });
    settle(&mut cx);
    let two = open(&mut cx).unwrap();
    assert_ne!(one, two);
    cx.update(|cx| {
        host.update(cx, |app| {
            assert_eq!(app.focused(id), Some(app.node_with_id(id, "decline").unwrap().0));
        })
    });
    if !matches!(press, Press::HeldEnter) {
        let to = bounds(&mut cx);
        assert!(x > to.origin.x && x < to.origin.x + to.size.width);
        assert!(y > to.origin.y && y < to.origin.y + to.size.height);
    }
    match press {
        Press::DoubleClick => {
            advance(&mut cx, 210);
            input(&mut cx, down(2));
            input(&mut cx, up(2));
            if open(&mut cx) != Some(two) {
                return false;
            }
            // Nor does a click that starts while disabled and ends while enabled.
            advance(&mut cx, 289);
            input(&mut cx, down(1));
            advance(&mut cx, 1);
            input(&mut cx, up(1));
        }
        Press::HeldEnter => {
            advance(&mut cx, 600);
            input(&mut cx, enter(true));
            if open(&mut cx) != Some(two) {
                return false;
            }
            focus(&mut cx, "approve");
            input(&mut cx, enter(true));
            input(&mut cx, release());
        }
        Press::ReleaseEnter => {
            advance(&mut cx, 500);
            focus(&mut cx, "approve");
            input(&mut cx, enter(false));
            if open(&mut cx) != Some(two) {
                return false;
            }
            input(&mut cx, release());
            return open(&mut cx).is_none();
        }
        Press::EarlyTap => {
            advance(&mut cx, 300);
            input(&mut cx, finger(gpui::TouchPhase::Started));
            advance(&mut cx, 260);
            input(&mut cx, finger(gpui::TouchPhase::Ended));
        }
        Press::FingerOn(name) => {
            advance(&mut cx, if name == "approve" { 510 } else { 100 });
            input(&mut cx, finger(gpui::TouchPhase::Ended));
        }
        Press::Covered | Press::Interrupted => {
            if matches!(press, Press::Interrupted) {
                advance(&mut cx, 600);
                input(&mut cx, down(1));
                cover(&mut cx);
            }
            advance(&mut cx, 800);
            cx.update_window(handle, |_, w, _| w.activate_window()).unwrap();
            settle(&mut cx);
            if matches!(press, Press::Interrupted) {
                advance(&mut cx, 510);
                input(&mut cx, up(1));
            } else {
                advance(&mut cx, 210);
                input(&mut cx, down(2));
                input(&mut cx, up(2));
                advance(&mut cx, 290);
            }
        }
        Press::DownOn(_) => {
            advance(&mut cx, 600);
            input(&mut cx, up(1));
        }
    }
    if open(&mut cx) != Some(two) {
        return false;
    }
    assert!(!engine.calls.lock().unwrap().iter().any(|call| call == "install spotify"));
    // A fresh press works with reduced motion on.
    if matches!(press, Press::HeldEnter) {
        input(&mut cx, enter(false));
        input(&mut cx, release());
    } else if matches!(press, Press::EarlyTap | Press::FingerOn(_)) {
        input(&mut cx, finger(gpui::TouchPhase::Started));
        input(&mut cx, finger(gpui::TouchPhase::Ended));
    } else {
        input(&mut cx, down(1));
        input(&mut cx, up(1));
    }
    assert!(open(&mut cx).is_none());
    true
}

#[test]
fn each_review_needs_its_own_press() {
    let mut failures = Vec::new();
    for narrow in [false, true] {
        for build in [false, true] {
            let mut cases = vec![Press::DoubleClick, Press::HeldEnter];
            if !build {
                cases.extend([
                    Press::DownOn("approve"),
                    Press::DownOn("decline"),
                    Press::FingerOn("approve"),
                    Press::FingerOn("decline"),
                    Press::EarlyTap,
                    Press::Covered,
                    Press::Interrupted,
                    Press::ReleaseEnter,
                ]);
            }
            for press in cases {
                if !across_questions(narrow, build, press) {
                    failures.push((narrow, build, press));
                }
            }
        }
    }
    assert!(failures.is_empty(), "answered the next question: {failures:?}");
}
