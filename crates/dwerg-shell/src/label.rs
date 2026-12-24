//! The name of a thing in a surface, over it. The compositor has it come and go.

use dwerg_ui::{
    gpui::{
        AnyWindowHandle, App, AppContext, Bounds, Context, InteractiveElement, IntoElement, ParentElement, Pixels,
        Render, Role as Name, SharedString, StatefulInteractiveElement, Styled, Window, WindowHandle, WindowKind, div,
        point,
        popup::{PopupAnchor, PopupConstraintAdjustment, PopupGravity, PopupOptions},
        px, size,
    },
    style::{Style, Type},
};

use crate::surface;

/// Between a label and what it is for.
const GAP: Pixels = px(8.);
/// Between a label and the edge of the screen, which is a part of its window that shows nothing.
const EDGE: Pixels = px(8.);

/// What a label says and what it is for, in the picture of the parent.
pub type Said = (SharedString, Bounds<Pixels>);

/// A label. It takes no press and no pointer.
pub struct Label {
    style: Style,
    /// The whole of it, for a screen reader.
    whole: SharedString,
    text: SharedString,
    wide: Pixels,
}

/// Opens a label. `drawn` runs when it is there, which is when the one before can go.
pub fn open(
    parent: AnyWindowHandle,
    (whole, over): Said,
    style: Style,
    window: &Window,
    cx: &mut App,
    drawn: impl FnOnce(&mut App) + 'static,
) -> anyhow::Result<WindowHandle<Label>> {
    let (text, wide) = style.label_text(&whole, Type::Body, style.widest_label(), window);
    let kind = WindowKind::AnchoredPopup(PopupOptions {
        parent,
        anchor_rect: over,
        anchor: PopupAnchor::Top,
        gravity: PopupGravity::Top,
        constraint_adjustment: PopupConstraintAdjustment::SLIDE_X,
        offset: point(px(0.), -GAP),
        grab: false,
    });
    cx.open_window(
        surface::window(kind, size(wide.ceil() + EDGE * 2., style.label_height().ceil())),
        move |window, cx| {
            window.set_input_region(Some(&[]));
            // This is called before the first frame is committed, and what it spawns runs after that.
            window.on_next_frame(move |_, cx| cx.spawn(async move |cx| cx.update(drawn)).detach());
            cx.new(|_| Label { style, whole, text, wide })
        },
    )
}

impl Render for Label {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let pill = self.style.label(Type::Body).id("label").role(Name::Tooltip).aria_label(self.whole.clone());
        div().px(EDGE).child(pill.w(self.wide).child(self.text.clone()))
    }
}
