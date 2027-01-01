//! Pages of preferences as Adwaita has them: a column of boxed lists, with what a row of NativeDesktop's form can not have.
//! It goes when that can: a width for the column, a line between rows, and something beside a label.

use nd::{
    components::{ContextMenu, services::show_context_menu},
    native::Role,
    prelude::*,
};

/// How wide the column is at most.
const COLUMN: Pixels = px(568.);

type Handler = Box<dyn Fn(&mut Window, &mut App)>;
type Build = Box<dyn Fn(ContextMenu) -> ContextMenu>;

#[derive(Clone, Debug, PartialEq, Action)]
#[action(namespace = settings, no_json)]
struct Scroll(i8);

#[derive(Clone, Debug, PartialEq, Action)]
#[action(namespace = settings, no_json)]
struct Wheel(i8);

pub fn bind_scroll_keys(cx: &mut App) {
    let area = Some("SettingsScroll");
    cx.bind_keys([
        KeyBinding::new("up", Scroll(-1), area),
        KeyBinding::new("down", Scroll(1), area),
        KeyBinding::new("pageup", Scroll(-8), area),
        KeyBinding::new("pagedown", Scroll(8), area),
        KeyBinding::new("space", Scroll(8), area),
        KeyBinding::new("enter", Scroll(8), area),
    ]);
}

struct Overflow(nd::core::WindowId, String, bool);

#[derive(Clone, Debug, PartialEq, Action)]
#[action(namespace = settings, no_json)]
pub struct Measure(String);

pub fn measure(Measure(id): &Measure, window: &mut Window, cx: &mut App) {
    let (window, id) = (window.id(), id.clone());
    // Both resize and action handlers borrow the window needed to inspect its children.
    cx.defer(move |cx| {
        let content = format!("{id}-contents");
        let Some(view) = cx.bounds_of(window, &id) else { return };
        let Some(child) = cx.bounds_of(window, &content) else { return };
        let stop = child.size.height > view.size.height && {
            let Some(tree) = cx.semantic_window(window) else { return };
            let Some(inside) = tree.root.iter().find(|n| n.test_id.as_ref() == Some(&content)) else { return };
            let order = cx.focus_order(window);
            !inside.iter().any(|n| order.contains(&n.id))
        };
        let current = cx.try_global::<Overflow>().is_some_and(|o| o.0 == window && o.1 == id && o.2);
        if stop != current {
            cx.set_global(Overflow(window, id, stop));
            cx.refresh_window(window);
        }
    });
}

pub fn focus_form(fields: &'static [&'static str], cx: &mut App) {
    let Some(window) = cx.current_window() else { return };
    cx.defer(move |cx| {
        focus_first(window, fields, cx);
    });
}

pub fn focus_first(window: nd::core::WindowId, fields: &[&str], cx: &mut App) -> bool {
    let order = cx.focus_order(window);
    for id in fields {
        if let Some((node, _)) = cx.node_with_id(window, id)
            && order.contains(&node)
            && cx.focus(window, node)
        {
            cx.scroll_into_view(window, id);
            return true;
        }
    }
    false
}

/// The keys belong to the scroll area only while it has focus, never to its child controls.
pub fn scroll(id: String, label: String, inside: Div) -> AnyElement {
    deferred(move |window, cx| {
        let scrolls = cx.try_global::<Overflow>().is_some_and(|o| o.0 == window.id() && o.1 == id && o.2);
        let focused = scrolls && dwerg_setup_ui::navigation::has_ring(window, cx, &id);
        let content = format!("{id}-contents");
        let measure = {
            let action = Measure(id.clone());
            move |_: &nd_ui::Resized, window: &mut Window, cx: &mut App| {
                cx.dispatch_action(window.id(), &action);
            }
        };
        let area = div()
            .id(id.clone())
            .role(Role::ScrollArea, label)
            .tab_stop(scrolls)
            .on_resize(measure.clone())
            .size_full()
            .overflow_y_scroll()
            .when(focused, |area| {
                area.key_context("SettingsScroll")
                    .on_action(move |step: &Scroll, window, cx| {
                        cx.dispatch_action(window.id(), &Wheel(step.0));
                    })
                    .on_action(|step: &Wheel, window, cx| {
                        let window = window.id();
                        let dy = f32::from(step.0) * 54.;
                        cx.defer(move |cx| {
                            if let Some(node) = cx.focused(window) {
                                let _ = cx.perform(node, &nd_ui::semantics::SemanticAction::Scroll { dx: 0., dy });
                            }
                        });
                    })
            })
            .child(inside.id(content).on_resize(measure));
        div()
            .relative()
            .flex_1()
            .min_h_0()
            .w_full()
            .child(area)
            .child(dwerg_setup_ui::navigation::ring(id))
            .into_any_element()
    })
}

/// The groups of a page under each other, which scroll. The id is that of the page, so that another one starts at its top.
pub fn page(id: String, is_narrow: bool, groups: Vec<AnyElement>) -> AnyElement {
    let side = if is_narrow { px(18.) } else { px(24.) };
    let column = v_flex().w_full().max_w(COLUMN).mx_auto().gap(px(30.)).children(groups);
    let inside =
        v_flex().w_full().flex_none().px(side).pt(if is_narrow { px(18.) } else { px(30.) }).pb(px(32.)).child(column);
    scroll(id.clone(), id, inside)
}

/// A page that does not scroll itself, for one with a list that does.
pub fn still_page(id: String, is_narrow: bool, parts: Vec<AnyElement>) -> AnyElement {
    let side = if is_narrow { px(18.) } else { px(24.) };
    let column = v_flex().size_full().max_w(COLUMN).mx_auto().gap(px(18.)).children(parts);
    div()
        .id(id)
        .flex_1()
        .min_h_0()
        .w_full()
        .px(side)
        .pt(if is_narrow { px(18.) } else { px(30.) })
        .child(column)
        .into_any_element()
}

/// Rows in a box, under a heading.
pub struct Group {
    title: Option<SharedString>,
    icon: Option<Icon>,
    number: Option<usize>,
    beside: Option<AnyElement>,
    above: Option<AnyElement>,
    rows: Vec<AnyElement>,
    below: Option<SharedString>,
    target: Option<(String, bool)>,
}

/// A group of rows.
pub fn group(title: Option<SharedString>) -> Group {
    Group { title, icon: None, number: None, beside: None, above: None, rows: Vec::new(), below: None, target: None }
}

impl Group {
    /// A picture before the heading.
    pub fn icon(mut self, icon: Icon) -> Self {
        self.icon = Some(icon);
        self
    }

    /// A number before the heading.
    pub fn number(mut self, number: usize) -> Self {
        self.number = Some(number);
        self
    }

    /// Puts something right after the heading.
    pub fn beside(mut self, beside: Option<AnyElement>) -> Self {
        self.beside = beside;
        self
    }

    /// Puts something between the heading and the box.
    pub fn above(mut self, above: AnyElement) -> Self {
        self.above = Some(above);
        self
    }

    /// Adds rows.
    pub fn rows(mut self, rows: impl IntoIterator<Item = AnyElement>) -> Self {
        self.rows.extend(rows);
        self
    }

    /// A line under the box.
    pub fn below(mut self, line: Option<&'static str>) -> Self {
        self.below = line.map(Into::into);
        self
    }

    /// Has it found like a row, by this id, with a mark if it is what was looked for.
    pub fn target(mut self, id: String, is_marked: bool) -> Self {
        self.target = Some((id, is_marked));
        self
    }

    /// Whether nothing is in it.
    pub fn is_empty(&self) -> bool {
        self.rows.is_empty() && self.above.is_none()
    }

    /// The heading and the box.
    pub fn build(self, cx: &App) -> AnyElement {
        let theme = cx.theme();
        let title = self.title.map(|title| {
            let picture = self.icon.map(|picture| icon(picture, 18.).text_color(theme.text.accent));
            let title = text(title)
                .text_size(px(15.))
                .line_height(px(20.))
                .font_weight(FontWeight::BOLD)
                .text_color(theme.text.primary);
            let number = self.number.map(|number| {
                let number = text(number.to_string())
                    .text_size(px(13.))
                    .font_weight(FontWeight::BOLD)
                    .text_color(theme.accent_container.fg);
                let chip = h_flex().min_w(px(24.)).h(px(20.)).px(px(6.)).justify_center().items_center();
                chip.rounded(px(6.)).bg(theme.accent_container.bg).child(number)
            });
            h_flex()
                .gap(px(8.))
                .items_center()
                .mb(px(11.))
                .children(picture)
                .children(number)
                .child(title)
                .children(self.beside)
        });
        let shade = |share: f32, y: f32, blur: f32, spread: f32| BoxShadow {
            color: theme.widget.shadow.opacity(share),
            offset: point(px(0.), px(y)),
            blur_radius: px(blur),
            spread_radius: px(spread),
            inset: false,
        };
        let line = || div().h(px(1.)).mx(px(16.)).flex_none().bg(theme.separator.opacity(0.50)).into_any_element();
        let has_rows = !self.rows.is_empty();
        let mut rows = Vec::new();
        for row in self.rows {
            if !rows.is_empty() {
                rows.push(line());
            }
            rows.push(row);
        }
        // The hairline follows the list's outline without taking space from the controls.
        let outline = if theme.is_dark() { 0.18 } else { 0.07 };
        let list = v_flex()
            .w_full()
            .rounded(px(14.))
            .bg(theme.surface.raised)
            .shadow(vec![shade(outline, 0., 0., 1.), shade(0.045, 2., 5., 0.)])
            .children(rows);
        let below = self
            .below
            .map(|line| text(line).text_size(px(13.)).text_color(theme.text.secondary).mt(px(8.)).ml(px(16.)));
        let above = self.above.map(|above| div().w_full().mb(px(if has_rows { 24. } else { 0. })).child(above));
        let group = v_flex().w_full().flex_none();
        let Some((id, is_marked)) = self.target else {
            let group = group.children(title).children(above).children(has_rows.then_some(list));
            return group.children(below).into_any_element();
        };
        let mark = is_marked.then(|| mark(cx).inset(px(-8.)));
        let group = group.id(id).relative().children(mark).children(title).children(above);
        group.children(has_rows.then_some(list)).children(below).into_any_element()
    }
}

/// A row: its label at one side, its control at the other.
pub struct Row {
    id: String,
    label: SharedString,
    before: Option<AnyElement>,
    icon: Option<Icon>,
    beside: Option<AnyElement>,
    help: Vec<SharedString>,
    is_dimmed: bool,
    is_marked: bool,
    note: Option<SharedString>,
    subtitle: Option<SharedString>,
    control: Option<AnyElement>,
    below: Option<AnyElement>,
    icon_on_first_line: bool,
    press: Option<Handler>,
    menu: Option<Build>,
}

/// A row with a label.
pub fn row(id: String, label: impl Into<SharedString>) -> Row {
    let label = label.into();
    Row {
        id,
        label,
        before: None,
        icon: None,
        beside: None,
        help: Vec::new(),
        is_dimmed: false,
        is_marked: false,
        note: None,
        subtitle: None,
        control: None,
        below: None,
        icon_on_first_line: false,
        press: None,
        menu: None,
    }
}

impl Row {
    /// Puts a picture before the label.
    pub fn before(mut self, before: Option<AnyElement>) -> Self {
        self.before = before;
        self
    }

    /// A small picture before the label.
    pub fn icon(mut self, icon: Icon) -> Self {
        self.icon = Some(icon);
        self
    }

    /// Puts something right after the label.
    pub fn beside(mut self, beside: Option<AnyElement>) -> Self {
        self.beside = beside;
        self
    }

    /// Lines under the label.
    pub fn help(mut self, lines: impl IntoIterator<Item = String>) -> Self {
        self.help.extend(lines.into_iter().map(Into::into));
        self
    }

    /// Shows that nothing can be done with it.
    pub fn dimmed(mut self, is_dimmed: bool) -> Self {
        self.is_dimmed = is_dimmed;
        self
    }

    /// Shows that it is the one that was asked for.
    pub fn marked(mut self, is_marked: bool) -> Self {
        self.is_marked = is_marked;
        self
    }

    /// Words before the control.
    pub fn note(mut self, note: Option<impl Into<SharedString>>) -> Self {
        self.note = note.map(Into::into);
        self
    }

    /// A filename gets its own line so its length cannot squeeze the label.
    pub fn subtitle(mut self, value: impl Into<SharedString>) -> Self {
        self.subtitle = Some(value.into());
        self
    }

    /// The control at the end.
    pub fn control(mut self, control: impl IntoElement) -> Self {
        self.control = Some(control.into_any_element());
        self
    }

    /// Keep the icon beside the name when an editor opens under it.
    pub fn icon_on_first_line(mut self) -> Self {
        self.icon_on_first_line = true;
        self
    }

    /// A control that has no room at the end, under the label.
    pub fn below(mut self, control: AnyElement) -> Self {
        self.below = Some(control);
        self
    }

    /// Does this when the row is pressed beside its control.
    pub fn on_press(mut self, press: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        let id = self.id.clone();
        self.press = Some(Box::new(move |window, cx| {
            window.focus_id(cx, &id);
            press(window, cx);
        }));
        self
    }

    /// Changing a value in place should not move focus to the first button in the row.
    pub fn on_change(mut self, change: impl Fn(&mut App) + 'static) -> Self {
        self.press = Some(Box::new(move |_, cx| change(cx)));
        self
    }

    /// Opens this menu for a secondary click, and for the menu key.
    pub fn menu(mut self, menu: Option<impl Fn(ContextMenu) -> ContextMenu + 'static>) -> Self {
        self.menu = menu.map(|menu| Box::new(menu) as Build);
        self
    }

    /// The row as it is shown.
    pub fn build(self, cx: &App) -> AnyElement {
        let theme = cx.theme();
        let ink = if self.is_dimmed { theme.text.secondary } else { theme.text.primary };
        let small =
            |line: SharedString| text(line).text_size(px(13.)).line_height(px(17.)).text_color(theme.text.secondary);
        let interactive = self.press.is_some() && !self.is_dimmed;
        let label = text(self.label.clone()).text_color(ink);
        // The room for a press on what is beside the label does not move the label.
        let mut leading = self.icon.map(|of| icon(of, 16.).text_color(theme.text.secondary));
        let mut first = h_flex().items_center();
        let mut words = v_flex();
        if self.icon_on_first_line
            && let Some(of) = leading.take()
        {
            // Reserve the same 16 px and gap for the editor as for the name.
            words = words.ml(px(28.));
            first = first.child(div().ml(px(-28.)).mr(px(12.)).child(of));
        }
        let first = first.child(div().min_w_0().child(label)).children(self.beside);
        let words = words
            .flex_1()
            .min_w_0()
            .min_h(px(if self.before.is_some() { 66. } else { 54. }))
            .py(px(6.))
            .justify_center()
            .gap(px(2.))
            .child(first)
            .children(self.subtitle.map(|line| small(line).truncate()))
            .children(self.help.into_iter().map(small))
            .children(self.below);
        let mut beside_control = h_flex()
            .flex_1()
            .min_w_0()
            .items_center()
            .gap(px(12.))
            .children(self.before)
            .children(leading)
            .child(words)
            .children(self.note.map(|note| {
                let value = text(note).text_size(px(14.)).text_color(theme.text.secondary).truncate();
                div().max_w(relative(0.55)).child(value)
            }));
        if let Some(press) = self.press {
            beside_control = beside_control.on_tap(move |_, window, cx| press(window, cx));
        }
        let mark = mark(cx).inset(px(4.));
        let mut row = h_flex()
            .id(self.id)
            .relative()
            .role(Role::Group, self.label)
            .w_full()
            .flex_none()
            .items_center()
            .gap(px(12.))
            .px(px(16.))
            .children(self.is_marked.then_some(mark))
            .child(beside_control)
            .children(self.control);
        if interactive {
            let hover = theme.text.primary.opacity(0.055);
            row = row.rounded(px(10.)).hover(move |style| style.bg(hover));
        }
        if let Some(menu) = self.menu {
            row = row.context_menu(move |new, _, _| menu(new));
        }
        row.into_any_element()
    }
}

/// What is behind the setting that was asked for. It goes in something that is `relative`.
pub fn mark(cx: &App) -> Div {
    div().absolute().rounded(px(8.)).bg(cx.theme().accent.opacity(0.2))
}

/// A small dot of the accent colour, with a menu. It takes the room that a finger needs, and moves nothing for it.
pub fn dot(id: String, name: String, menu: impl Fn(ContextMenu) -> ContextMenu + 'static, cx: &App) -> AnyElement {
    let accent = cx.theme().accent;
    let mark = h_flex().size_full().justify_center().items_center();
    let mark = mark.child(div().size(px(7.)).rounded_full().bg(accent));
    let dot = faced(menu_button(id, name, Icon::Circle, menu), mark).size(px(34.)).my(px(-7.)).ml(px(-5.));
    // The innermost tap counts, so the row under it is not pressed as well.
    dot.on_tap(|_, _, _| {}).into_any_element()
}

/// A button that opens a menu under itself.
pub fn menu_button(
    id: String,
    name: String,
    icon: Icon,
    menu: impl Fn(ContextMenu) -> ContextMenu + 'static,
) -> Button {
    let at = id.clone();
    icon_button(id, icon).tooltip(name).focusable().on_click(move |_: &ClickEvent, window, cx| {
        let Some((node, frame)) = cx.node_with_id(window.id(), &at) else { return };
        let y = frame.map_or(0., |frame| frame.size.height);
        show_context_menu(cx, window.id(), node, 0., y, menu(ContextMenu::default()));
    })
}

/// Keep the ring above an opaque preview that covers the native button.
pub fn preview_button(id: String, button: Button, face: impl IntoElement) -> Div {
    faced(button, face).child(dwerg_setup_ui::navigation::ring(id))
}

pub fn faced(button: Button, face: impl IntoElement) -> Div {
    let button = button.text_size(px(1.)).size_full();
    div().relative().flex_none().child(div().absolute().inset_0().child(button)).child(face)
}
