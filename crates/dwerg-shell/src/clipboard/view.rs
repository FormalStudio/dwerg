//! A short line for each copy and the selection beside it, in the same frame as the emoji picker.

use dwerg_ui::{
    caret_popup::PADDING,
    gpui::{
        AnyElement, Bounds, ClickEvent, Context, InteractiveElement, IntoElement, ObjectFit, ParentElement, Pixels,
        Render, Role, ScrollHandle, Size, StatefulInteractiveElement, Styled, StyledImage, Window, canvas, div, fill,
        img, linear_color_stop, linear_gradient, point, prelude::FluentBuilder, px, size,
    },
    style::{Style, Type},
};
use nd_adwaita::{Glyph, button::STROKE, glyph, shell::ROW_RADIUS};
use nd_icons::Icon;

use super::{Clipboard, history::Entry};
use crate::look::Look;

pub fn size_of(style: &Style) -> Size<Pixels> {
    size(style.em(796.), style.em(493.))
}

// Scroll-to-item takes effect during layout, so sample the offset at paint time.
fn fades(scroll: &ScrollHandle, style: &Style) -> impl IntoElement {
    let scroll = scroll.clone();
    let surface = style.shell.surface;
    canvas(
        |_, _, _| (),
        move |bounds, (), window, _| {
            let past = -scroll.offset().y;
            let height = nd_adwaita::scroll::PAGE_FADE.min(bounds.size.height / 2.);
            for (hidden, angle, y) in
                [(past, 180., bounds.top()), (scroll.max_offset().y - past, 0., bounds.bottom() - height)]
            {
                if hidden <= px(0.) || height <= px(0.) {
                    continue;
                }
                let over = Bounds::new(point(bounds.left(), y), size(bounds.size.width, height));
                let ink = surface.opacity((hidden / height).min(1.));
                window.paint_quad(fill(
                    over,
                    linear_gradient(angle, linear_color_stop(ink, 0.), linear_color_stop(surface.opacity(0.), 1.)),
                ));
            }
        },
    )
    .absolute()
    .inset_0()
    .size_full()
}

impl Clipboard {
    fn button(
        &self,
        label: &'static str,
        primary: bool,
        style: &Style,
        cx: &Context<Self>,
        action: impl Fn(&mut Self, &mut Context<Self>) + 'static,
    ) -> AnyElement {
        let (fill, ink) = style.caret_button(primary);
        let hover = style.shell.control[1];
        style
            .text(div(), Type::Body)
            .id(label)
            .role(Role::Button)
            .aria_label(label)
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .h(style.em(32.))
            .px(px(12.))
            .rounded(ROW_RADIUS)
            .text_color(ink)
            .when_some(fill, |button, color| button.bg(color))
            .when(!primary, |button| button.hover(move |b| b.bg(hover)))
            .on_click(cx.listener(move |picker, _, _, cx| {
                picker.notice = None;
                action(picker, cx);
                cx.notify();
            }))
            .child(label)
            .when(style.em(600.) <= self.surface.as_ref().map_or(px(0.), |s| s.asked().width), |button| {
                let key = match label {
                    "Pin" | "Unpin" => "Ctrl+P",
                    "Delete" => "Del",
                    "Copy" if !primary => "Shift+Enter",
                    "Copy" | "Paste" => "↵",
                    _ => return button,
                };
                button.gap(px(7.)).child(style.text(div(), Type::Caption).opacity(0.75).child(key))
            })
            .into_any_element()
    }

    fn row(&self, at: usize, entry: &Entry, style: &Style, cx: &Context<Self>) -> AnyElement {
        let selected = at == self.history.at;
        let shell = &style.shell;
        let side = style.em(26.);
        let icon = if let Some(image) = &entry.image {
            img(image.clone()).size(side).object_fit(ObjectFit::Contain).rounded(px(4.)).into_any_element()
        } else {
            glyph(Glyph::of(Icon::FileText), style.em(17.), shell.text_second, STROKE)
        };
        let face = div().flex_none().size(side).flex().items_center().justify_center().child(icon);
        let label = div().flex_1().min_w_0().truncate().child(entry.label.clone());
        let meta = style.text(div(), Type::Caption).flex_none().text_color(shell.text_second);
        let order = entry.order;
        div()
            .id(("copy", order))
            .role(Role::ListBoxOption)
            .aria_label(entry.label.clone())
            .aria_selected(selected)
            .when(selected, |row| row.aria_focused())
            .relative()
            .h(style.em(43.))
            .flex_none()
            .rounded(ROW_RADIUS)
            .when(selected, |row| row.child(style.caret_selection()))
            .on_click(cx.listener(move |picker, event: &ClickEvent, _, cx| {
                let Some(at) = picker.history.matches.iter().position(|&i| picker.history.entries[i].order == order)
                else {
                    return;
                };
                picker.history.at = at;
                if event.click_count() == 2 {
                    picker.choose(false, cx);
                }
                cx.notify();
            }))
            .child(
                div()
                    .relative()
                    .flex()
                    .items_center()
                    .size_full()
                    .gap(px(8.))
                    .px(px(10.))
                    .child(face)
                    .child(label)
                    .when(entry.pinned, |row| {
                        row.child(glyph(Glyph::of(Icon::Pin), style.em(14.), shell.text_second, STROKE))
                    })
                    .child(meta.child(entry.time.clone())),
            )
            .into_any_element()
    }

    fn preview(&self, entry: &Entry, style: &Style, cx: &Context<Self>) -> AnyElement {
        let shell = &style.shell;
        let mut detail = style
            .text(div(), Type::Caption)
            .flex()
            .items_center()
            .text_color(shell.text_second)
            .child(div().flex_1().truncate().child(entry.detail.clone()));
        let body = div().flex_1().min_h_0().w_full().overflow_hidden();
        let body = if let Some(image) = &entry.image {
            body.child(img(image.clone()).size_full().object_fit(ObjectFit::Contain)).into_any_element()
        } else {
            let text = str::from_utf8(&entry.bytes).unwrap_or_default();
            // Avoid laying out megabytes in one GPUI frame. The clipboard always keeps the original.
            const PAGE: usize = 16 * 1024;
            let order = entry.order;
            let pages = text.len().div_ceil(PAGE);
            let page = self.preview_page.filter(|p| p.0 == order).map_or(0, |p| p.1);
            let start = text.floor_char_boundary(page * PAGE);
            let end = text.floor_char_boundary((page + 1) * PAGE);
            if pages > 1 {
                detail = detail
                    .when(page > 0, |row| {
                        row.child(
                            self.button("Previous", false, style, cx, move |p, _| {
                                p.preview_page = Some((order, page - 1))
                            }),
                        )
                    })
                    .child(format!("{}/{}", page + 1, pages))
                    .when(page + 1 < pages, |row| {
                        row.child(
                            self.button("Next", false, style, cx, move |p, _| p.preview_page = Some((order, page + 1))),
                        )
                    });
            }
            let scroll = self.preview_scroll.clone();
            let text = div()
                .id("preview")
                .size_full()
                .overflow_y_scroll()
                .track_scroll(&scroll)
                .child(div().w_full().child(text[start..end].to_owned()));
            body.relative().child(text).child(fades(&scroll, style)).into_any_element()
        };
        div()
            .flex_1()
            .min_w_0()
            .h_full()
            .border_l(shell.look.grid.hair())
            .border_color(shell.border)
            .flex()
            .flex_col()
            .p(px(16.))
            .gap(px(12.))
            .child(body)
            .child(detail)
            .into_any_element()
    }
}

impl Render for Clipboard {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let style = Look::of(cx).desktop.on(window);
        let room = window.viewport_size();
        let wide = room.width >= style.em(600.);
        let history = &self.history;
        let count = history.matches.len();
        let selected = history.selected().map(|i| &history.entries[i]);
        let showing = selected.map(|e| (e.order, self.preview_page));
        if self.showing != showing {
            self.preview_scroll.set_offset(Default::default());
            self.showing = showing;
        }
        let has_recent = history.entries.iter().any(|e| !e.pinned);
        let hint = self
            .notice
            .map(str::to_owned)
            .unwrap_or_else(|| if count == 1 { "1 item".into() } else { format!("{count} items") });
        let clear = (has_recent && !self.confirming)
            .then(|| self.button("Clear recent", false, &style, cx, |p, _| p.confirming = true));
        let header = style
            .typed_row(&history.query, "Search clipboard", hint.into(), div().children(clear))
            .id("search")
            .role(Role::SearchInput)
            .aria_label("Search clipboard")
            .aria_value(history.query.clone());
        let content = div().flex_1().min_h_0().flex().gap(PADDING);
        let footer = style
            .text(div(), Type::Caption)
            .text_color(style.shell.text_second)
            .h(style.em(36.))
            .flex_none()
            .flex()
            .items_center()
            .gap(px(4.));
        let (content, footer) = if self.confirming {
            let question = content.items_center().justify_center().child("Clear recent copies and keep pins?");
            let actions = footer
                .justify_end()
                .child(self.button("Cancel", false, &style, cx, |p, _| p.confirming = false))
                .child(self.button("Clear", true, &style, cx, Self::clear));
            (question, actions)
        } else if let Some(entry) = selected {
            let rows = history.matches.iter().enumerate().map(|(at, &i)| self.row(at, &history.entries[i], &style, cx));
            let list = div()
                .id("history")
                .role(Role::ListBox)
                .aria_label("Clipboard history")
                .size_full()
                .overflow_y_scroll()
                .track_scroll(&self.scroll)
                .children(rows);
            let list = div().relative().flex_1().min_w_0().h_full().child(list).child(fades(&self.scroll, &style));
            let content = content.child(list).when(wide, |body| body.child(self.preview(entry, &style, cx)));
            let footer = {
                let paste = self.desktop.read(cx).focus.is_some();
                footer
                    .child(self.button(if entry.pinned { "Unpin" } else { "Pin" }, false, &style, cx, Self::pin))
                    .child(self.button("Delete", false, &style, cx, Self::remove))
                    .child(div().flex_1())
                    .when(paste, |row| row.child(self.button("Copy", false, &style, cx, |p, cx| p.choose(true, cx))))
                    .child(
                        self.button(if paste { "Paste" } else { "Copy" }, true, &style, cx, |p, cx| {
                            p.choose(false, cx)
                        }),
                    )
            };
            (content, footer)
        } else {
            let label = if history.entries.is_empty() { "Clipboard is empty" } else { "No matches" };
            (content.items_center().justify_center().text_color(style.shell.text_second).child(label), footer)
        };
        style
            .caret_popup(room)
            .id("clipboard")
            .role(Role::Dialog)
            .aria_label("Clipboard history")
            .flex()
            .flex_col()
            .p(PADDING)
            .gap(PADDING)
            .child(header)
            .child(content)
            .child(footer)
    }
}
