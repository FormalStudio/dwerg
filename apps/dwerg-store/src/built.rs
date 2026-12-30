use crate::{View, layout::*, words::Words};
use dwerg_store::{BuiltItem, BuiltPackage};
use nd::{native::Role, prelude::*};

actions!(store, [LineUp, LineDown, PageUp, PageDown, FirstFile, LastFile]);

pub(crate) fn bind_keys(cx: &mut App) {
    let area = Some("StoreFiles");
    cx.bind_keys([
        KeyBinding::new("up", LineUp, area),
        KeyBinding::new("down", LineDown, area),
        KeyBinding::new("pageup", PageUp, area),
        KeyBinding::new("pagedown", PageDown, area),
        KeyBinding::new("home", FirstFile, area),
        KeyBinding::new("end", LastFile, area),
    ]);
}

pub(crate) fn scroll(words: &Words, cx: &Context<View>) -> Div {
    div()
        .id("built-files")
        .role(Role::ScrollArea, words.files)
        .focusable()
        .key_context("StoreFiles")
        .on_action(cx.listener(|_, _: &LineUp, w, cx| reveal(w, cx, |_| -40.)))
        .on_action(cx.listener(|_, _: &LineDown, w, cx| reveal(w, cx, |_| 40.)))
        .on_action(cx.listener(|_, _: &PageUp, w, cx| reveal(w, cx, |height| 48. - height)))
        .on_action(cx.listener(|_, _: &PageDown, w, cx| reveal(w, cx, |height| height - 48.)))
        .on_action(cx.listener(|_, _: &FirstFile, w, cx| reveal(w, cx, |_| f32::MIN)))
        .on_action(cx.listener(|_, _: &LastFile, w, cx| reveal(w, cx, |_| f32::MAX)))
}

// The scroll area is a div. Only native buttons draw their own focus rings.
pub(crate) fn track_focus(window: &Window, cx: &mut Context<View>) {
    let window = window.id();
    let view = cx.entity();
    cx.propagate();
    cx.defer(move |cx| {
        let Some((area, _)) = cx.node_with_id(window, "built-files") else { return };
        let focused = cx.focused(window) == Some(area);
        view.update(cx, |v, cx| {
            v.files_focused = focused;
            cx.notify();
        });
    });
}

// The dispatch tree is borrowed until the key handler returns. Reveal a pixel just
// inside the requested edge, leaving a few lines in common between pages.
fn reveal(window: &Window, cx: &mut Context<View>, distance: fn(f32) -> f32) {
    let window = window.id();
    let view = cx.entity();
    cx.defer(move |cx| {
        let Some(port) = cx.bounds_of(window, "built-files") else { return };
        let Some(page) = cx.bounds_of(window, "page-origin") else { return };
        let delta = distance(port.size.height);
        let edge = if delta > 0. { port.size.height - 1. } else { 0. };
        let at = (port.origin.y - page.origin.y + edge + delta).clamp(0., page.size.height - 1.);
        view.update(cx, |v, cx| {
            v.restore = Some(at);
            cx.notify();
        });
    });
}

pub(crate) fn mono(value: &str) -> Label {
    label("").rich(RichText::new([span(value.to_owned()).mono()])).wraps().selectable().w_full()
}

fn file(item: &BuiltItem, words: &Words, cx: &App) -> Div {
    let mut details = format!("{} {} · {} {}", words.mode, item.mode, words.owner, item.owner);
    let digest = item.files.is_some() || (item.link.is_none() && item.text.is_none());
    if let Some(count) = item.files {
        details.push_str(" · ");
        details.push_str(&words.count(count));
    }
    if digest {
        details.push_str(" · ");
        details.push_str(&words.size(item.size));
    }
    let mut row = surface_box(cx)
        .p(px(16.))
        .gap(px(6.))
        .role(Role::Group, item.path.clone())
        .child(text(item.path.clone()).w_full().font_weight(FontWeight::BOLD))
        .child(label(item.why.clone()).wraps().selectable())
        .child(note(details, cx));
    if let Some(target) = &item.link {
        row = row.child(mono(&format!("{} {target}", words.link)));
    }
    if let Some(body) = &item.text {
        row = row.child(div().pt(px(6.)).child(mono(body)));
    }
    if digest {
        row = row.child(mono(&format!("SHA-256 {}", item.sha256)));
    }
    row
}

pub(crate) fn files(packages: &[BuiltPackage], words: &Words, cx: &App) -> Div {
    let mut list = v_flex().w_full().flex_none().gap(px(18.)).child(text(words.scope));
    for package in packages {
        let info =
            v_flex().gap(px(4.)).child(mono(&package.file)).child(mono(&format!("{} {}", words.hash, package.hash)));
        let group = section(format!("{}  {}", package.package, package.version))
            .child(info)
            .children(package.items.iter().map(|item| file(item, words, cx)));
        list = list.child(group);
    }
    list
}
