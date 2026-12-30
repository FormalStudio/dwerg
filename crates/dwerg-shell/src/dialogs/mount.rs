//! The programs that are still using a drive and the choice that could interrupt them.

use dwerg_services::agents::{Kind, Process, Question};
use dwerg_ui::{
    gpui::{Div, InteractiveElement, ParentElement, Role, Stateful, StatefulInteractiveElement, Styled, div, px},
    style::{Style, Type},
};
use nd_adwaita::{Glyph, button::STROKE, glyph};
use nd_icons::Icon;

use crate::{dialog, words};

pub fn destructive(question: &Question, index: usize) -> bool {
    let label = question.choices[index].replacen('_', "", 1).to_lowercase();
    match question.kind {
        Kind::Busy => index == 0 && !matches!(label.as_str(), "wait" | "cancel" | "retry"),
        Kind::Choose => ["delete", "erase", "format", "discard", "force", "unmount anyway"]
            .iter()
            .any(|word| label.starts_with(word)),
        _ => false,
    }
}

pub fn process(of: &Process, style: &Style) -> Stateful<Div> {
    let ink = style.shell.text;
    let icon = Glyph::symbolic(Icon::Circle, "application-x-executable-symbolic");
    let name = style.text(div(), Type::Body).min_w_0().flex_1().truncate().child(dialog::clean(&of.name, 80));
    let name = if style.is_rtl() { name.text_right() } else { name.text_left() };
    let pid = style.text(div(), Type::Caption).flex_none().text_color(style.shell.text_second).child(of.id.to_string());
    style
        .row()
        .id(("process", of.id as usize))
        .role(Role::ListItem)
        .aria_label(words::process(&dialog::clean(&of.name, 80), of.id))
        .items_center()
        .h(style.em(32.))
        .gap(px(10.))
        .px(px(6.))
        .child(glyph(icon, px(18.), ink, STROKE))
        .child(name)
        .child(pid)
}
