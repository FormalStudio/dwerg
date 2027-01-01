//! Navigation, keyboard submission and the lifetime of a Wi-Fi draft.
use nd::test::SemanticAction;

use super::*;

#[nd::test]
fn network_forms_focus_the_first_field(cx: &mut TestApp) {
    let mut app = Settings::open(cx);
    app.hear(networks(vec![network("Campus", 80, Security::Wpa2Eap, false)]));
    app.page(Page::Network);
    let id = app.window.id();
    for (open, first) in [("network-hidden-join", "wifi-name"), ("network-Campus", "network-identity")] {
        assert!(app.cx.focus_id(id, open));
        app.press(open);
        assert_eq!(app.cx.focused(id), Some(app.node(first).unwrap().id), "{open}");
        app.press("wifi-join-stop");
    }
}

#[nd::test]
fn the_enterprise_form_needs_a_fresh_submit_after_an_incomplete_one(cx: &mut TestApp) {
    let mut app = Settings::open(cx);
    app.hear(networks(vec![network("Campus", 80, Security::Wpa2Eap, false)]));
    app.page(Page::Network);
    app.press("network-Campus");
    assert!(app.node("wifi-method").is_some());
    assert!(app.node("wifi-server").is_some());
    app.type_in("network-identity", "mira");
    app.type_in(PASSWORD, "office password");
    let field = app.node(PASSWORD).unwrap();
    app.cx.emit(field.id, TextSubmitted { text: "office password".into() });
    app.cx.run_until_idle();
    assert!(!app.node("wifi-join").unwrap().enabled);
    app.type_in("wifi-server", "example.org");
    assert!(app.node("wifi-join").unwrap().enabled);
    app.press("wifi-join-stop");
    assert!(app.node("network-Campus").is_some() && app.count() == 0);
    app.press("network-hidden-join");
    assert!(app.node("wifi-name").is_some());
    assert!(app.node(PASSWORD).unwrap().value.unwrap_or_default().is_empty());
    app.page(Page::Appearance);
    app.page(Page::Network);
    assert!(app.node("wifi-name").is_none());
}

#[nd::test]
fn a_personal_network_accepts_return_and_forgets_the_reveal_choice(cx: &mut TestApp) {
    let mut app = Settings::open(cx);
    app.hear(networks(vec![network("Home", 90, Security::Wpa2Psk, false)]));
    app.page(Page::Network);
    app.press("network-Home");
    app.type_in(PASSWORD, "correct horse");
    app.press("network-password-reveal");
    let field = app.node(PASSWORD).unwrap();
    assert_eq!(field.value.as_deref(), Some("correct horse"));
    app.cx.emit(field.id, TextSubmitted { text: "correct horse".into() });
    app.cx.run_until_idle();
    let (number, ask) = app.asked();
    assert!(matches!(ask, Ask::Join(_,Some(value)) if *value=="correct horse"));
    app.hear(News::Done(number, Err(Failure::WrongPassword)));
    app.type_in(PASSWORD, "second try");
    assert_ne!(app.node(PASSWORD).unwrap().value.as_deref(), Some("second try"));
    assert!(app.said("network-Home").contains("Try Again"));
}

#[nd::test]
fn a_network_that_is_open_by_the_time_it_is_pressed_is_not_joined(cx: &mut TestApp) {
    let mut app = Settings::open(cx);
    let home = |security| networks(vec![network("Home", 90, security, false)]);
    app.hear(home(Security::Wpa2Psk));
    app.page(Page::Network);
    let button = app.node("network-Home").unwrap();
    assert_eq!(app.count(), 0);
    // It is pressed before the page is drawn again.
    app.model.update(app.cx, |model, cx| model.hear(home(Security::Open), cx));
    app.cx.perform(button.id, &SemanticAction::Click).unwrap();
    app.cx.run_until_idle();
    assert_eq!(app.count(), 0);
    assert!(app.node(PASSWORD).is_none() && app.said("network-Home").contains("Not Secure"));
    // Whoever has seen that can join it.
    app.press("network-Home");
    assert!(matches!(app.asked().1, Ask::Join(to, None) if to.security == Security::Open));
}

#[nd::test]
fn a_saved_enterprise_network_keeps_details_out_of_range(cx: &mut TestApp) {
    let mut app = Settings::open(cx);
    app.hear(networks(vec![WifiNetwork { visible: false, ..network("Office", 0, Security::Wpa2Eap, true) }]));
    app.page(Page::Network);
    assert!(app.node("network-details-Office").is_some());
    assert!(app.node("forget-Office").is_some());
    assert!(app.node("network-proxy").is_some());
    assert!(app.node("hotspot").is_some());
}
