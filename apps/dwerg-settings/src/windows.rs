//! What Windows and Tiling has that no other page has: pictures of the layouts, a layout for each display, the buttons of a
//! title bar in their order, and the rules for the windows of an app.

use std::{rc::Rc, sync::LazyLock};

use dwerg_settings::{Button as TitleButton, Kind, Monitor, Record, TilingLayout, Windows, records};
use nd::{
    components::{ContextMenu, MenuItem},
    prelude::*,
    theme::{Palette, Preset, Scheme},
};
use toml::{Table, Value};

use crate::{
    Model,
    appearance::Backdrop,
    bar::{Program, picture},
    control::{self, Now, Set, pictures},
    displays::names,
    prefs,
    row::trouble,
};

/// The settings that have more here than a row.
pub const LAYOUT: &str = "tiling.layout";
pub const BUTTONS: &str = "windows.buttons";
pub const RULES: &str = "windows.rule";

pub const LAYOUTS: [(&str, &str); 3] = [("free", "Free"), ("dwindle", "Split"), ("scrolling", "Scrolling")];

/// Takes away the layout that the display at a place in the list has of its own.
#[derive(Clone, Debug, PartialEq, Action)]
#[action(namespace = settings, no_json)]
pub struct UseDefaultLayout(pub usize);

/// Opens the rule at a place in the list, or a new one after the last.
#[derive(Clone, Debug, PartialEq, Action)]
#[action(namespace = settings, no_json)]
pub struct EditRule(pub usize);

/// Has two rules change places.
#[derive(Clone, Debug, PartialEq, Action)]
#[action(namespace = settings, no_json)]
pub struct MoveRule(pub usize, pub usize);

/// Takes a rule out of the list.
#[derive(Clone, Debug, PartialEq, Action)]
#[action(namespace = settings, no_json)]
pub struct RemoveRule(pub usize);

/// The layouts as pictures beside each other.
pub fn layouts(now: &Now<'_>, is_narrow: bool, set: &Set, model: &Entity<Model>, cx: &App) -> AnyElement {
    let state = model.read(cx);
    let is_dark = cx.theme().is_dark();
    let palette = Palette::baked_for(Preset::Adwaita, if is_dark { Scheme::Dark } else { Scheme::Light });
    pictures(now, if is_narrow { 62. } else { 110. }, set, cx, |layout| {
        let window = |[left, top, width, height]: [f32; 4]| window(&palette, left, top, width, height);
        // Each from the left, from the top, its width and its height, as shares of the display.
        let windows: &[[f32; 4]] = match layout {
            "free" => &[[0.08, 0.1, 0.56, 0.6], [0.34, 0.3, 0.58, 0.6]],
            "scrolling" => &[[0.04, 0.07, 0.6, 0.86], [0.68, 0.07, 0.6, 0.86]],
            _ => {
                &[[0.04, 0.07, 0.44, 0.86], [0.52, 0.07, 0.44, 0.41], [0.52, 0.54, 0.2, 0.39], [0.76, 0.54, 0.2, 0.39]]
            }
        };
        let backdrop = Backdrop::of_style(is_dark, state).draw(px(9.), model);
        let inside = div().absolute().inset_0().overflow_hidden().rounded(px(9.));
        div().relative().size_full().child(backdrop).child(inside.children(windows.iter().map(|at| window(*at))))
    })
}

/// A window drawn small: its ground, and a line under its title bar.
pub fn window(of: &Palette, left: f32, top: f32, width: f32, height: f32) -> Div {
    let shadow = BoxShadow {
        color: gpui::black().opacity(0.3),
        offset: point(px(0.), px(1.)),
        blur_radius: px(5.),
        spread_radius: px(0.),
        inset: false,
    };
    let button = div().absolute().right(px(4.)).top(px(3.)).size(px(4.)).rounded_full();
    div()
        .absolute()
        .left(relative(left))
        .top(relative(top))
        .w(relative(width))
        .h(relative(height))
        .rounded(px(4.))
        .bg(of.surface)
        .shadow(vec![shadow])
        .child(div().absolute().left(px(0.)).right(px(0.)).top(px(10.)).h(px(1.)).bg(of.separator))
        .child(button.bg(of.text_primary.opacity(0.35)))
}

fn of_layout(layout: TilingLayout) -> Option<Value> {
    Value::try_from(layout).ok()
}

pub fn layout_said(value: Option<&Value>) -> &'static str {
    let is_it = |(name, _): &&(&str, &str)| value.and_then(Value::as_str) == Some(name);
    LAYOUTS.iter().find(is_it).map_or("Use Default Layout", |(_, label)| label)
}

/// A list for each display with the layout that it has of its own. A display that is alone needs none.
pub fn layouts_of_displays(is_locked: bool, model: &Entity<Model>, cx: &App) -> Vec<AnyElement> {
    let state = model.read(cx);
    let (outputs, displays) = (state.outputs(), state.displays());
    if outputs.len() < 2 && displays.iter().all(|display| display.layout.is_none()) {
        return Vec::new();
    }
    let rows = names(outputs).into_iter().zip(displays).enumerate().map(|(at, (name, display))| {
        let own = display.layout.and_then(of_layout);
        let dot = own.is_some().then(|| {
            let menu = move |menu: ContextMenu| {
                let menu = menu.heading("Set by you");
                if is_locked { menu } else { menu.item("Use Default", UseDefaultLayout(at)) }
            };
            prefs::dot(format!("layout-of-{at}-origin"), format!("{name}, set by you, options"), menu, cx)
        });
        let labels = [None].into_iter().chain(LAYOUTS.map(|(name, _)| Some(name.into())));
        let labels: Vec<_> = labels.map(|value| layout_said(value.as_ref())).collect();
        let picked = LAYOUTS.iter().position(|(name, _)| own.as_ref().and_then(Value::as_str) == Some(name));
        let to = model.clone();
        let list = select(format!("layout-of-{at}"), labels)
            .selected(picked.map_or(0, |at| at + 1))
            .label(format!("Window Layout, {name}"))
            .tab_stop(!is_locked)
            .disabled(is_locked)
            .on_change(move |picked: &SelectChanged, _, cx| {
                let value = picked.index.checked_sub(1).and_then(|at| LAYOUTS.get(at)).map(|(name, _)| (*name).into());
                to.update(cx, |model, cx| model.arrange(vec![(at, vec![("layout", value)])], false, cx));
            });
        let help = state.not_arranged().filter(|_| at == 0).map(crate::displays::not_saved);
        prefs::row(format!("layout-of-{at}-row"), name).beside(dot).help(help).control(list).build(cx)
    });
    rows.collect()
}

/// What a reset changes of them.
pub fn lines(model: &Model) -> Vec<String> {
    let all = names(model.outputs()).into_iter().zip(model.displays());
    let line = |(name, display): (String, dwerg_settings::Display)| {
        let own = display.layout.and_then(of_layout)?;
        Some(format!("Window Layout, {name}: {} → {}", layout_said(Some(&own)), layout_said(None)))
    };
    all.filter_map(line).collect()
}

/// Takes the layouts of all displays away.
pub fn reset(model: &mut Model, cx: &mut Context<Model>) {
    let displays = model.displays();
    let own = displays.iter().enumerate().filter(|(_, display)| display.layout.is_some());
    let all: Vec<_> = own.map(|(at, _)| (at, vec![("layout", None)])).collect();
    if !all.is_empty() {
        model.arrange(all, false, cx);
    }
}

/// Whether windows are in columns anywhere.
pub fn has_columns(model: &Model) -> bool {
    model.now(LAYOUT).and_then(Value::as_str) == Some("scrolling")
        || model.displays().iter().any(|display| display.layout == Some(TilingLayout::Scrolling))
}

/// The buttons of a title bar from left to right, as the desktop draws them.
fn title_buttons(model: &Model) -> Vec<TitleButton> {
    let mut windows = Windows::default();
    if let Some(buttons) = model.now(BUTTONS).and_then(|value| value.clone().try_into().ok()) {
        windows.buttons = buttons;
    }
    if let Some(side) = model.now("windows.buttons-side").and_then(|value| value.clone().try_into().ok()) {
        windows.buttons_side = side;
    }
    windows.title_buttons()
}

/// The list of sets.
pub fn buttons(now: &Now<'_>, file: &std::path::Path, set: &Set, model: &Model) -> AnyElement {
    let own: Vec<_> = title_buttons(model).iter().filter_map(|button| Value::try_from(button).ok()).collect();
    let set = set.clone();
    // An own list begins as what is there.
    let set: Set = Rc::new(move |value, cx| match value {
        Ok(Some(Value::Array(_))) => set(Ok(Some(Value::Array(own.clone()))), cx),
        value => set(value, cx),
    });
    control::list(now, file, &set)
}

/// The buttons as they are on a title bar.
pub fn picture_of_buttons(model: &Model, cx: &App) -> AnyElement {
    let ink = cx.theme().text.primary;
    let disc = |button: TitleButton| {
        let (name, icon) = match button {
            TitleButton::Close => ("window-close-symbolic", Icon::X),
            TitleButton::Minimise => ("window-minimize-symbolic", Icon::Minus),
            TitleButton::Maximise => ("window-maximize-symbolic", Icon::Maximize),
        };
        let sign = nd::prelude::icon(Icon::symbolic(name, icon), 14.).text_color(ink);
        h_flex().size(px(22.)).justify_center().items_center().rounded_full().bg(ink.opacity(0.1)).child(sign)
    };
    h_flex().flex_none().gap(px(6.)).children(title_buttons(model).into_iter().map(disc)).into_any_element()
}

/// A row for each button while the list is the user's own.
pub fn own_buttons(is_locked: bool, model: &Entity<Model>, cx: &App) -> Vec<AnyElement> {
    let state = model.read(cx);
    if !state.now(BUTTONS).is_some_and(Value::is_array) {
        return Vec::new();
    }
    let mut on: Vec<TitleButton> = Vec::new();
    for button in title_buttons(state) {
        if !on.contains(&button) {
            on.push(button);
        }
    }
    let all = [TitleButton::Minimise, TitleButton::Maximise, TitleButton::Close];
    let off: Vec<_> = all.into_iter().filter(|button| !on.contains(button)).collect();
    let put = |buttons: Vec<TitleButton>| {
        let model = model.clone();
        let value = Value::Array(buttons.iter().filter_map(|button| Value::try_from(button).ok()).collect());
        move |cx: &mut App| model.update(cx, |model, cx| model.set(BUTTONS, Some(value.clone()), cx))
    };
    let row = |(at, button): (usize, &TitleButton)| {
        let (id, label) = match button {
            TitleButton::Close => ("close", "Close"),
            TitleButton::Minimise => ("minimise", "Minimize"),
            TitleButton::Maximise => ("maximise", "Maximize"),
        };
        let is_on = at < on.len();
        let step = |id: String, name: String, icon: Icon, to: Option<usize>| {
            let to = to.filter(|to| is_on && *to < on.len());
            let mut buttons = on.clone();
            if let Some(to) = to {
                buttons.swap(at, to);
            }
            let put = put(buttons);
            let disabled = is_locked || to.is_none();
            icon_button(id, icon)
                .tooltip(name)
                .tab_stop(!disabled)
                .disabled(disabled)
                .on_click(move |_: &ClickEvent, _, cx| put(cx))
        };
        let (left, right) = (
            Icon::symbolic("go-previous-symbolic", Icon::ArrowLeft),
            Icon::symbolic("go-next-symbolic", Icon::ChevronRight),
        );
        let left = step(format!("{id}-left"), format!("Move {label} Left"), left, at.checked_sub(1));
        let right = step(format!("{id}-right"), format!("Move {label} Right"), right, Some(at + 1));
        let mut buttons = on.clone();
        if is_on {
            buttons.remove(at);
        } else {
            buttons.push(*button);
        }
        let turn = Rc::new(put(buttons));
        let press = turn.clone();
        let control = switch(format!("title-button-{id}"))
            .label(format!("Show {label}"))
            .checked(is_on)
            .tab_stop(!is_locked)
            .disabled(is_locked)
            .on_toggle(move |_: &Toggled, _, cx| turn(cx));
        let row = prefs::row(format!("title-button-{id}-row"), label)
            .control(h_flex().flex_none().gap(px(6.)).items_center().child(left).child(right).child(control));
        if is_locked { row } else { row.on_press(move |_, cx| press(cx)) }.build(cx)
    };
    on.iter().chain(&off).enumerate().map(row).collect()
}

/// What can be said in a rule, each as a record of its own.
fn fields() -> &'static [Record] {
    static FIELDS: LazyLock<Vec<Record>> = LazyLock::new(|| {
        let Some(rules) = records().iter().find(|record| record.key == RULES) else { return Vec::new() };
        let Kind::List(rule) = &rules.form.kind else { return Vec::new() };
        let Kind::Table(fields) = &rule.kind else { return Vec::new() };
        let record = |field: &dwerg_settings::Field| Record {
            key: format!("{RULES}.{}", field.name),
            help: field.help,
            form: field.form.clone(),
            default: None,
            about: field.about.unwrap_or(rules.about),
        };
        fields.iter().map(record).collect()
    });
    &FIELDS
}

fn name_of(field: &Record) -> &str {
    field.key.rsplit('.').next().unwrap_or_default()
}

/// Whether a field says which windows a rule is for.
fn is_match(field: &Record) -> bool {
    matches!(name_of(field), "app" | "title")
}

/// How a rule names a monitor: by maker and model, or by its connector where that is of two of them.
fn called(monitor: &Monitor, all: &[&Monitor]) -> String {
    let name =
        [&*monitor.make, &*monitor.model].into_iter().filter(|word| !word.is_empty()).collect::<Vec<_>>().join(" ");
    let is_one = all.iter().filter(|other| other.is_called(&name)).count() == 1;
    if is_one { name } else { monitor.connector.clone() }
}

/// What a rule does, in a line.
fn summary(rule: &Table, model: &Model) -> String {
    let said = fields().iter().filter(|field| !is_match(field)).filter_map(|field| {
        let value = rule.get(name_of(field))?;
        let label = field.about.label;
        Some(match value {
            _ if name_of(field) == "output" => {
                let is_it = |monitor: &Monitor| value.as_str().is_some_and(|name| monitor.is_called(name));
                let at = model.outputs().iter().position(|output| is_it(&output.monitor));
                at.map_or_else(|| control::said(field, Some(value)), |at| names(model.outputs()).swap_remove(at))
            }
            Value::Boolean(true) if name_of(field) != "floating" => label.to_owned(),
            Value::String(_) => control::said(field, Some(value)),
            _ if name_of(field) == "floating" => control::said(field, Some(value)),
            _ => format!("{label} {}", control::said(field, Some(value))),
        })
    });
    said.collect::<Vec<_>>().join(", ")
}

/// The rules in their order, and a row that adds one.
pub fn rules(is_marked: bool, is_locked: bool, model: &Entity<Model>, cx: &App) -> prefs::Group {
    let state = model.read(cx);
    let entries = state.entries(RULES);
    let last = entries.len().saturating_sub(1);
    let mut rows = Vec::new();
    for (at, rule) in entries.iter().filter_map(Value::as_table).enumerate() {
        let text = |name: &str| rule.get(name).and_then(Value::as_str);
        let program = text("app").and_then(|app| programs(state).iter().find(|one| one.class == app));
        let app = text("app").map_or("No App", |app| if app == "*" { "Any App" } else { app });
        let app = program.map_or(app, |program| &program.name);
        let name = text("title").map_or_else(|| app.to_owned(), |title| format!("{app}, “{title}”"));
        let menu = move |menu: ContextMenu| {
            menu.entry(MenuItem::action("Move Up", MoveRule(at, at.saturating_sub(1))).enabled(at > 0))
                .entry(MenuItem::action("Move Down", MoveRule(at, at + 1)).enabled(at < last))
                .separator()
                .item("Remove", RemoveRule(at))
        };
        let options =
            prefs::menu_button(format!("rule-{at}-options"), format!("{name}, options"), Icon::Ellipsis, menu)
                .tab_stop(!is_locked)
                .disabled(is_locked);
        let help = Some(summary(rule, state)).filter(|said| !said.is_empty());
        let row =
            opens(format!("rule-{at}"), name, at, Some(options), false).help(help).before(program.and_then(picture));
        rows.push(row.menu((!is_locked).then_some(menu)).build(cx));
    }
    rows.push(opens("add-rule".into(), "Add Rule…".into(), entries.len(), None, is_locked).build(cx));
    let group = prefs::group(Some("Window Rules".into())).rows(rows).target(format!("{RULES}-row"), is_marked);
    let group = group.below((last > 0).then_some("Later rules take priority."));
    match trouble(RULES, model, cx) {
        Some(trouble) => group.above(trouble),
        None => group,
    }
}

fn programs(model: &Model) -> &[Program] {
    model.programs().unwrap_or_default()
}

/// The most apps that are offered for what is typed.
const OFFERED: usize = 5;

/// The apps that what is typed can be meant for, each of which a press writes down as the rule needs it.
fn offered(typed: &Entity<TextFieldState>, is_locked: bool, model: &Model, cx: &App) -> Option<prefs::Group> {
    let text = typed.read(cx).text().trim().to_owned();
    if is_locked || text.is_empty() || programs(model).iter().any(|app| app.class == text) {
        return None;
    }
    let row = |app: &Program| {
        let put = {
            let (typed, class) = (typed.clone(), app.class.clone());
            Rc::new(move |window: &mut Window, cx: &mut App| {
                typed.update(cx, |typed, cx| typed.set_text(class.clone(), window, cx));
            })
        };
        let press = put.clone();
        let choose = button(format!("choose-{}", app.id), "Choose")
            .tooltip(format!("Choose: {}", app.name))
            .focusable()
            .on_click(move |_: &ClickEvent, window, cx| put(window, cx));
        prefs::row(format!("choose-{}-row", app.id), app.name.clone())
            .before(picture(app))
            .control(choose)
            .on_press(move |window, cx| press(window, cx))
            .build(cx)
    };
    let rows: Vec<_> = programs(model).iter().filter(|app| app.has(&text)).take(OFFERED).map(row).collect();
    (!rows.is_empty()).then(|| prefs::group(Some("Installed Apps".into())).rows(rows))
}

fn opens(id: String, name: String, at: usize, options: Option<Button>, disabled: bool) -> prefs::Row {
    let button = icon_button(id.clone(), Icon::ChevronRight)
        .tooltip(name.clone())
        .tab_stop(!disabled)
        .disabled(disabled)
        .on_click(move |_: &ClickEvent, window, cx| _ = cx.dispatch_action(window.id(), &EditRule(at)));
    let controls = h_flex().flex_none().gap(px(6.)).items_center().children(options).child(button);
    let row = prefs::row(format!("{id}-row"), name).dimmed(disabled).control(controls);
    if disabled {
        return row;
    }
    row.on_press(move |window, cx| _ = cx.dispatch_action(window.id(), &EditRule(at)))
}

pub fn move_rule(&MoveRule(from, to): &MoveRule, model: &mut Model, cx: &mut Context<Model>) {
    let mut rules = model.entries(RULES);
    if from.max(to) < rules.len() {
        rules.swap(from, to);
        model.set_entries(RULES, rules, cx);
    }
}

pub fn remove_rule(at: usize, model: &mut Model, cx: &mut Context<Model>) {
    let mut rules = model.entries(RULES);
    if at < rules.len() {
        rules.remove(at);
        model.set_entries(RULES, rules, cx);
    }
}

/// What a rule is to be, before it is kept.
pub struct RuleDraft {
    pub app: Entity<TextFieldState>,
    pub title: Entity<TextFieldState>,
    /// What it does. What it is for is in the fields.
    pub does: Table,
    /// The entry of the list that it changes, or none for a new one.
    pub was: Option<Value>,
}

/// Changes a part of what a rule does.
pub type PutPart = Rc<dyn Fn(&'static str, Option<Value>, &mut App)>;

impl RuleDraft {
    /// Fills it with the rule at a place, or empties it.
    pub fn fill(&mut self, at: usize, model: &Entity<Model>, window: &mut Window, cx: &mut App) {
        self.was = model.read(cx).entries(RULES).get(at).cloned();
        self.does = self.was.as_ref().and_then(Value::as_table).cloned().unwrap_or_default();
        for (field, name) in [(&self.app, "app"), (&self.title, "title")] {
            let text =
                self.does.remove(name).and_then(|value| value.as_str().map(ToOwned::to_owned)).unwrap_or_default();
            field.update(cx, |field, cx| field.set_text(text, window, cx));
        }
    }

    /// The rule, if it is for something and does something. A title alone is that of any app.
    fn read(&self, cx: &App) -> Option<Table> {
        let text = |field: &Entity<TextFieldState>| {
            Some(field.read(cx).text().trim().to_owned()).filter(|text| !text.is_empty())
        };
        let (app, title) = (text(&self.app), text(&self.title));
        let app = app.or_else(|| title.is_some().then(|| "*".to_owned()))?;
        let mut rule = Table::from_iter([("app".to_owned(), app.into())]);
        rule.extend(title.map(|title| ("title".to_owned(), title.into())));
        rule.extend(self.does.clone());
        (!self.does.is_empty()).then_some(rule)
    }

    pub fn is_right(&self, cx: &App) -> bool {
        self.read(cx).is_some()
    }

    /// Keeps it at its place in the list, or after the last if it is new.
    pub fn keep(&self, at: usize, model: &Entity<Model>, cx: &mut App) {
        let Some(rule) = self.read(cx) else { return };
        model.update(cx, |model, cx| {
            let mut rules = model.entries(RULES);
            match rules.get_mut(at).filter(|_| self.was.is_some()) {
                Some(old) => *old = Value::Table(rule),
                None => rules.push(Value::Table(rule)),
            }
            model.set_entries(RULES, rules, cx);
        });
    }

    /// The page with its fields. One that is there can be removed.
    pub fn page(
        &self,
        at: usize,
        is_narrow: bool,
        put: &PutPart,
        leave: impl Fn(&mut Window, &mut App) + 'static,
        model: &Entity<Model>,
        cx: &App,
    ) -> Vec<AnyElement> {
        let state = model.read(cx);
        let is_locked = state.broken().is_some_and(|(_, is_locked)| is_locked);
        let typed = |id: &'static str, label: &'static str, hint: &'static str, typing: &Entity<TextFieldState>| {
            let input =
                text_field(id).bind(typing).label(label).placeholder(hint).tab_stop(!is_locked).disabled(is_locked);
            let input = input.w(px(if is_narrow { 180. } else { 300. }));
            prefs::row(format!("{id}-row"), label).control(input).build(cx)
        };
        let matches = [
            typed("rule-app", "App", "Name or ID", &self.app),
            typed("rule-title", "Window Title", "Any Title", &self.title),
        ];
        let mut parts: Vec<_> = trouble(RULES, model, cx).into_iter().collect();
        let group = prefs::group(Some("Match Windows".into())).rows(matches);
        parts.push(group.below(Some("Use * to match any text.")).build(cx));
        parts.extend(offered(&self.app, is_locked, state, cx).map(|group| group.build(cx)));
        let rows = fields().iter().filter(|field| !is_match(field)).map(|field| {
            let name = name_of(field);
            let put = put.clone();
            let set: Set = Rc::new(move |value, cx| {
                if let Ok(value) = value {
                    put(name, value, cx);
                }
            });
            let (label, value) = (field.about.label, self.does.get(name));
            let control = if name == "output" {
                let none = control::said(field, None);
                display(&field.key, field.about.label, none, value.and_then(Value::as_str), is_locked, &set, state)
            } else {
                let now = Now { record: field, name: label.into(), key: &field.key, value, disabled: is_locked };
                control::control(&now, state.file(), &set)
            };
            prefs::row(format!("{}-row", field.key), label).control(control).build(cx)
        });
        parts.push(prefs::group(Some("Open Windows".into())).rows(rows.collect::<Vec<_>>()).build(cx));
        if self.was.is_some() {
            let model = model.clone();
            let button = button("remove-rule", "Remove Rule")
                .variant(ButtonVariant::Destructive)
                .tab_stop(!is_locked)
                .disabled(is_locked)
                .on_click(move |_: &ClickEvent, window, cx| {
                    model.update(cx, |model, cx| remove_rule(at, model, cx));
                    leave(window, cx);
                });
            parts.push(h_flex().justify_center().child(button).into_any_element());
        }
        parts
    }
}

/// The displays there are after what stands for none, and the one it is now where it is not among them.
pub fn display(
    id: &str,
    label: &str,
    none: String,
    now: Option<&str>,
    is_locked: bool,
    set: &Set,
    model: &Model,
) -> AnyElement {
    let monitors: Vec<_> = model.outputs().iter().map(|output| &output.monitor).collect();
    let mut offered = vec![(none, None)];
    let all = names(model.outputs()).into_iter().zip(&monitors);
    offered.extend(all.map(|(name, monitor)| (name, Some(called(monitor, &monitors)))));
    let picked = now.map(|now| monitors.iter().position(|monitor| monitor.is_called(now)).map(|at| at + 1));
    let picked = match picked {
        None => 0,
        Some(Some(at)) => at,
        Some(None) => {
            offered.push((now.unwrap_or_default().to_owned(), now.map(ToOwned::to_owned)));
            offered.len() - 1
        }
    };
    let labels: Vec<_> = offered.iter().map(|(label, _)| label.clone()).collect();
    let set = set.clone();
    select(id.to_owned(), labels)
        .selected(picked)
        .label(label.to_owned())
        .tab_stop(!is_locked)
        .disabled(is_locked)
        .on_change(move |to: &SelectChanged, _, cx| {
            if let Some((_, value)) = offered.get(to.index).filter(|_| to.index != picked) {
                set(Ok(value.clone().map(Value::from)), cx);
            }
        })
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_monitor_has_its_name_unless_there_are_two() {
        let monitor = |model: &str, connector: &str| Monitor {
            make: "Dell".into(),
            model: model.into(),
            connector: connector.into(),
            ..Monitor::default()
        };
        let [one, two, twin] = [monitor("One", "DP-1"), monitor("Two", "DP-2"), monitor("Two", "DP-3")];
        assert_eq!(called(&one, &[&one, &two, &twin]), "Dell One");
        assert_eq!(called(&twin, &[&one, &two, &twin]), "DP-3");
        assert_eq!(called(&two, &[&one, &two]), "Dell Two");
        let bare = Monitor { connector: "HDMI-1".into(), ..Monitor::default() };
        assert_eq!(called(&bare, &[&bare]), "HDMI-1");
    }
}
