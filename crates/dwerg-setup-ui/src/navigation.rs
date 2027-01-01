//! SourceTree exposes its rows as parts of one widget, while Tab walks retained nodes.

use std::rc::Rc;

use nd::{
    actions::{FocusNext, FocusPrevious},
    native::Role,
    prelude::*,
};

#[derive(Clone, Debug, PartialEq, Action)]
#[action(namespace = setup, no_json)]
struct Navigate(i8);

#[derive(Clone, Debug, PartialEq, Action)]
#[action(namespace = setup, no_json)]
struct Reveal;

#[derive(Clone, Debug, PartialEq, Action)]
#[action(namespace = setup, no_json)]
struct CheckRing;

pub(crate) fn bind_keys(cx: &mut App) {
    let list = Some("SetupResults");
    cx.bind_keys([
        KeyBinding::new("up", Navigate(-1), list),
        KeyBinding::new("down", Navigate(1), list),
        KeyBinding::new("enter", Navigate(0), list),
        KeyBinding::new("space", Navigate(0), list),
    ]);
}

struct Ring(nd::core::WindowId, String);

/// The dispatch tree is borrowed during key handling. Queue the reveal behind native traversal.
pub fn follow_tab<T: InteractiveElement>(root: T) -> T {
    let follow = |window: &Window, cx: &mut App| {
        cx.dispatch_action(window.id(), &Reveal);
        cx.propagate();
    };
    root.on_action(move |_: &FocusNext, w, cx| follow(w, cx))
        .on_action(move |_: &FocusPrevious, w, cx| follow(w, cx))
        .on_action(|_: &CheckRing, window, cx| {
            let window = window.id();
            cx.defer(move |cx| {
                let Some(current) = cx.try_global::<Ring>().filter(|ring| ring.0 == window) else { return };
                if !cx.focus_visible(window)
                    || cx.node_with_id(window, &current.1).map(|target| target.0) != cx.focused(window)
                {
                    cx.global_mut::<Ring>().1.clear();
                    cx.refresh_window(window);
                }
            });
        })
        .on_action(|_: &Reveal, w, cx| {
            let window = w.id();
            cx.defer(move |cx| {
                let Some(node) = cx.focused(window) else { return };
                let Some(tree) = cx.semantic_window(window) else { return };
                let Some(target) = tree.root.find(node) else { return };
                let id = target.test_id.clone().unwrap_or_default();
                if !id.is_empty() {
                    cx.scroll_into_view(window, &format!("{id}-row"));
                    cx.scroll_into_view(window, &id);
                }
                cx.set_global(Ring(window, id));
                cx.refresh_window(window);
            });
        })
}

/// True when Tab last landed on this element.
pub fn has_ring(window: &Window, cx: &App, id: &str) -> bool {
    cx.try_global::<Ring>().is_some_and(|r| r.0 == window.id() && r.1 == id)
}

/// For non-widget targets only. Buttons, fields and switches have their own native rings.
pub fn ring(id: String) -> AnyElement {
    deferred(move |window, cx| {
        let visible = has_ring(window, cx, &id);
        let ring = div().absolute().inset(px(2.)).rounded(px(9.));
        if visible {
            cx.dispatch_action(window.id(), &CheckRing);
            ring.id("keyboard-focus-ring").border(px(2.)).border_color(cx.theme().focus_ring).into_any_element()
        } else {
            ring.into_any_element()
        }
    })
}

pub fn row_id(list: &str, key: &str) -> String {
    format!("{list}-choice-{key}")
}

fn row_height(row: &SourceNode) -> Pixels {
    px(if row.separator { 24. } else { 36. })
}

pub fn list_height(rows: &[SourceNode], cx: &App) -> Pixels {
    let pad = cx.theme().spacing.sm;
    rows.iter().fold(pad * 2. - px(2.), |height, row| height + row_height(row) + px(2.))
}

pub fn results(
    id: &'static str,
    rows: Vec<SourceNode>,
    selected: Option<SharedString>,
    choose: impl Fn(&SourceSelected, bool, &mut Window, &mut App) + 'static,
) -> AnyElement {
    let keys: Rc<Vec<_>> = Rc::new(rows.iter().filter(|row| row.selectable).map(|row| row.id.clone()).collect());
    let choose = Rc::new(choose);
    let click = choose.clone();
    let at = keys.iter().position(|key| Some(key) == selected.as_ref());
    let navigate = move |at: Option<usize>| {
        let keys = keys.clone();
        let choose = choose.clone();
        move |step: &Navigate, window: &mut Window, cx: &mut App| {
            let next = at.map_or(0, |i| i.saturating_add_signed(isize::from(step.0)));
            if let Some(key) = keys.get(next) {
                if step.0 != 0 {
                    let target = row_id(id, key);
                    window.focus_id(cx, &target);
                    cx.dispatch_action(window.id(), &Reveal);
                }
                choose(&SourceSelected { id: key.clone() }, step.0 == 0, window, cx);
            }
        }
    };
    let area = format!("{id}-results");
    let list = source_list(id)
        .nodes(rows.clone())
        .fit_rows()
        .selected_opt(selected)
        .on_select(move |row, window, cx| click(row, true, window, cx));
    deferred(move |window, cx| {
        // Arrows move the ring before Enter or Space changes the selected page.
        let stop = rows
            .iter()
            .filter(|row| row.selectable)
            .position(|row| has_ring(window, cx, &row_id(id, &row.id)))
            .or(at)
            .unwrap_or_default();
        // Match NativeDesktop's Adwaita source tree: 36 px rows, 24 px separators and 2 px gaps.
        let pad = cx.theme().spacing.sm;
        let mut top = pad;
        let mut i = 0;
        let mut anchors = Vec::new();
        for row in rows {
            let height = row_height(&row);
            if row.selectable {
                let key = row_id(id, &row.id);
                // Only repeat the native row’s name for the keyboard target being announced.
                let name = if has_ring(window, cx, &key) { row.title } else { SharedString::default() };
                anchors.push(
                    div()
                        .id(key.clone())
                        .role(Role::ListItem, name)
                        .absolute()
                        .top(top - pad)
                        .left(pad)
                        .right(pad)
                        .h(height + pad * 2.)
                        .tab_stop(i == stop)
                        .on_action(navigate(Some(i)))
                        .child(div().absolute().inset_0().top(pad).bottom(pad).child(ring(key))),
                );
                i += 1;
            }
            top += height + px(2.);
        }
        let content = div().relative().flex_none().w_full().h(top + pad - px(2.)).child(list).children(anchors);
        let scroll = div()
            .id(area.clone())
            .role(Role::ScrollArea, id)
            .size_full()
            .overflow_y_scroll()
            .tab_stop(false)
            .key_context("SetupResults")
            .on_action(navigate(at))
            .child(content);
        div().relative().size_full().child(scroll).child(ring(area)).into_any_element()
    })
}
