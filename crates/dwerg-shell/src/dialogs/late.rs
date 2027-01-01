//! What a dialog does whose window cannot be made. GPUI gives no window its role without a compositor.

use std::{
    cell::Cell,
    collections::HashMap,
    rc::Rc,
    time::{Duration, Instant},
};

use dwerg_protocol::client::dwerg_desktop_v1::Question as About;
use dwerg_services::agents::polkit::Places;
use dwerg_settings::Settings;
use dwerg_ui::gpui::{AppContext, QuitMode};
use nd_gpui::gpui_platform;
use zbus::{
    Message, MessageStream,
    export::ordered_stream::OrderedStreamExt,
    message::Type,
    zvariant::{ObjectPath, Value},
};

use super::auth;
use crate::{
    look::Look,
    model::{Desktop, Output, Question},
};

#[path = "../../../dwerg-setup/tests/daemon/mod.rs"]
mod daemon;

const POLKIT: &str = "org.freedesktop.PolicyKit1";
const AGENT: &str = "org.freedesktop.PolicyKit1.AuthenticationAgent";
const LONG: Duration = Duration::from_secs(30);

/// Is logind, and polkitd that asks for root's password once it has an agent. Gives the name of the error that it hears.
async fn asks(bus: daemon::Bus) -> String {
    let system = bus.connect().await;
    let mut messages = MessageStream::from(&system);
    for name in ["org.freedesktop.login1", POLKIT] {
        system.request_name(name).await.unwrap();
    }
    let path = |path| ObjectPath::try_from(path).unwrap();
    let mut asked = None;
    while let Some(message) = messages.next().await {
        let message = message.unwrap();
        let header = message.header();
        if asked.is_some() && header.reply_serial() == asked {
            return header.error_name().map(ToString::to_string).unwrap_or_default();
        }
        let Some(member) = header.member().filter(|_| message.message_type() == Type::MethodCall) else { continue };
        match member.as_str() {
            "GetUser" => system.reply(&header, &path("/user")).await.unwrap(),
            "Get" => system.reply(&header, &Value::from(("c7", path("/session")))).await.unwrap(),
            "RegisterAuthenticationAgent" => {
                system.reply(&header, &()).await.unwrap();
                let root = ("unix-user", HashMap::from([("uid", Value::from(0_u32))]));
                let what = ("org.example.install", "It installs", "", HashMap::<&str, &str>::new(), "1", vec![root]);
                let call = Message::method_call("/org/dwerg/PolicyKit1/AuthenticationAgent", "BeginAuthentication");
                let agent = header.sender().unwrap().clone();
                let call = call.unwrap().destination(agent).unwrap().interface(AGENT).unwrap().build(&what).unwrap();
                asked = Some(call.primary_header().serial_num());
                system.send(&call).await.unwrap();
            }
            other => panic!("{other}"),
        }
    }
    panic!("the bus is gone");
}

#[test]
fn a_request_of_polkits_that_nobody_can_see_is_dismissed_and_other_questions_come_again() {
    let bus = daemon::Bus::start();
    let places = Places { bus: Some(bus.address().into()), ..Places::default() };
    let is_done = Rc::new(Cell::new(false));
    let done = is_done.clone();
    gpui_platform::headless().with_quit_mode(QuitMode::Explicit).run(move |cx| {
        Look::set(&Settings::default(), cx);
        let desktop = cx.new(|_| {
            let mut desktop = Desktop::default();
            let (name, description) = ("HEADLESS-1".into(), String::new());
            let output = Output { name, description, size: (1280, 800), primary: true, built_in: false };
            desktop.outputs.insert(1, output);
            let (about, app_id, way_back) = (About::Shortcuts, "org.example.App".into(), String::new());
            desktop.question = Some(Question { serial: 1, about, app_id, vouched: true, way_back });
            desktop
        });
        auth::start(desktop.clone(), places, cx);
        let (tells, told) = async_channel::bounded(1);
        cx.background_spawn(async move { tells.send(asks(bus).await).await }).detach();
        cx.spawn(async move |cx| {
            let begin = Instant::now();
            let mut waited = false;
            let answer = loop {
                if let Ok(answer) = told.try_recv() {
                    break answer;
                }
                waited |= desktop.read_with(cx, |desktop, _| desktop.is_proving() && desktop.asks().is_none());
                assert!(begin.elapsed() < LONG, "polkit hears nothing");
                cx.background_executor().timer(Duration::from_millis(10)).await;
            };
            assert_eq!(answer, "org.freedesktop.PolicyKit1.Error.Cancelled");
            assert!(waited, "nothing else is asked while the window may still come");
            desktop.read_with(cx, |desktop, _| assert!(!desktop.is_proving() && desktop.asks().is_some()));
            done.set(true);
            cx.update(|cx| cx.quit());
        })
        .detach();
    });
    assert!(is_done.get());
}
