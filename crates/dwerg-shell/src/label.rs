//! The names of the things in a surface, over the one in use.

use dwerg_ui::{
    gpui::{
        AnyWindowHandle, App, AppContext, Bounds, Context, Hsla, InteractiveElement, IntoElement, ParentElement,
        Pixels, Render, Role as Name, SharedString, Size, StatefulInteractiveElement, Styled, Window,
        WindowBackgroundAppearance, WindowBounds, WindowHandle, WindowKind, WindowOptions, div, point,
        popup::{PopupAnchor, PopupConstraintAdjustment, PopupGravity, PopupOptions},
        px, size,
    },
    style::{Style, Type},
};
use nd_adwaita::{Fades, ease::OUT_QUAD};

/// Between a label and what it is for.
const GAP: Pixels = px(8.);
/// How long one takes to come and to go.
const COMES: f64 = 0.15;
const GOES: f64 = 0.1;

/// What a label says and where the middle of what it is for is, from the left edge of the parent.
pub type Said = (SharedString, Pixels);

/// The labels over a surface, of which there is one at a time. They take no press and no pointer.
pub struct Labels {
    style: Style,
    parent: Size<Pixels>,
    /// The one that is there or that goes.
    last: Option<Said>,
    shown: bool,
    share: Fades<()>,
}

/// Opens the labels over a surface that is this large, with none there yet.
pub fn open(
    parent: AnyWindowHandle,
    over: Size<Pixels>,
    output: Pixels,
    style: Style,
    cx: &mut App,
) -> anyhow::Result<WindowHandle<Labels>> {
    // As much at both sides, so that the middles of the two are on the same pixel.
    let beside = (style.widest_label() / 2.).min((output - over.width) / 2. - GAP).max(px(0.)).floor();
    let whole = size(over.width + beside * 2., style.label_height() + GAP);
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds { origin: point(px(0.), px(0.)), size: whole })),
        titlebar: None,
        focus: false,
        window_background: WindowBackgroundAppearance::Transparent,
        kind: WindowKind::AnchoredPopup(PopupOptions {
            parent,
            anchor_rect: Bounds { origin: point(px(0.), px(0.)), size: over },
            anchor: PopupAnchor::Top,
            gravity: PopupGravity::Top,
            constraint_adjustment: PopupConstraintAdjustment::empty(),
            offset: point(px(0.), px(0.)),
            grab: false,
        }),
        ..Default::default()
    };
    cx.open_window(options, |window, cx| {
        window.set_input_region(Some(&[]));
        let share = Fades::default();
        // The first one comes from nothing.
        share.sample((), Hsla::default(), 0., 0., OUT_QUAD);
        cx.new(|_| Labels { style, parent: over, last: None, shown: false, share })
    })
}

impl Labels {
    /// Shows this label in the place of the one before, or none.
    pub fn say(&mut self, what: Option<Said>, cx: &mut Context<Self>) {
        self.shown = what.is_some();
        self.last = what.or(self.last.take());
        cx.notify();
    }
}

impl Render for Labels {
    fn render(&mut self, window: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let style = &self.style;
        let (now, takes) = (style.time(), if self.shown { COMES } else { GOES });
        let to = Hsla { a: if self.shown { 1. } else { 0. }, ..Hsla::default() };
        let (share, fades) = self.share.sample((), to, now.unwrap_or(0.), now.map_or(0., |_| takes), OUT_QUAD);
        if fades {
            window.request_animation_frame();
        } else if !self.shown {
            self.last = None;
        }
        let whole = window.viewport_size().width;
        let label = self.last.clone().map(|(text, middle)| {
            let wide = style.label_width(&text, Type::Body, window);
            let left = (whole - self.parent.width) / 2. + middle - wide / 2.;
            let left = style.shell.look.grid.round(left.min(whole - wide).max(px(0.)));
            let pill = style.label(Type::Body).id("label").role(Name::Tooltip).aria_label(text.clone());
            pill.absolute().left(left).top(px(0.)).w(wide).opacity(share.a).child(div().truncate().child(text))
        });
        div().relative().size_full().children(label)
    }
}
