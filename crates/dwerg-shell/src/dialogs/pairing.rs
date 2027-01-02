//! What to compare, or to type on the other device.

use dwerg_services::{
    agents::{About, Question},
    machine::{Known, bluetooth::Wants},
};
use dwerg_ui::{
    gpui::{Div, InteractiveElement, ParentElement, Role, Stateful, StatefulInteractiveElement, Styled, div, px},
    style::{Style, Type},
};
use nd_adwaita::Glyph;

use crate::{dialog, quick::device_icon};

pub fn prepare(question: &mut Question, known: &Known) -> Glyph {
    let device = match &question.about {
        Some(About::Service { device, service }) => {
            question.title = format!("Allow “{device}” to use {service}?");
            question.message.clear();
            device
        }
        Some(About::Pairing { device, wants }) => {
            question.title = format!("Pair with “{device}”?");
            question.message = match wants {
                Wants::Pin => "Enter the device’s PIN.",
                Wants::Number => "Enter the code shown on the device.",
                Wants::Confirm(_) => "Do the codes on both devices match?",
                Wants::Type { .. } => {
                    question.title = format!("Pair with “{device}”");
                    "Type this code on the device and press Enter."
                }
                _ => "This device wants to pair with your computer.",
            }
            .into();
            for field in &mut question.fields {
                field.hidden = false;
            }
            device
        }
        _ => return device_icon(""),
    };
    let bluetooth = &known.bluetooth;
    let found = bluetooth.devices.iter().chain(&bluetooth.near).find(|one| one.label() == device.as_str());
    device_icon(found.map_or("", |one| &one.icon))
}

pub fn code(question: &Question) -> Option<(&str, usize)> {
    match &question.about {
        Some(About::Pairing { wants: Wants::Confirm(code), .. }) => Some((code, 0)),
        Some(About::Pairing { wants: Wants::Type { code, typed }, .. }) => Some((code, *typed)),
        Some(About::File { code: Some(code), .. }) => Some((code, 0)),
        _ => None,
    }
}

pub fn spoken(question: &Question) -> Option<String> {
    let digits = dialog::clean(code(question)?.0, 16).chars().map(|digit| digit.to_string()).collect::<Vec<_>>();
    let what = if matches!(question.about, Some(About::File { .. })) { "Code" } else { "Pairing code" };
    Some(format!("{what} {}", digits.join(" ")))
}

pub fn digits(question: &Question, style: &Style) -> Option<Stateful<Div>> {
    let (code, typed) = code(question)?;
    let text = dialog::clean(code, 16);
    let width = if text.chars().count() > 8 { px(21.) } else { px(33.) };
    let cells = text.chars().enumerate().map(|(at, c)| {
        let opacity = if at < typed { 0.45 } else { 1. };
        style.text(div(), Type::Heading).w(width).text_center().opacity(opacity).child(c.to_string())
    });
    let digits = div()
        .id("code")
        .role(Role::Label)
        .aria_value(spoken(question)?)
        .flex()
        .flex_none()
        .justify_center()
        .items_center()
        .h(style.em(40.))
        .children(cells);
    Some(digits)
}
