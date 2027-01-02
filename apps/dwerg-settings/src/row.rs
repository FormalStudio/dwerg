//! A setting as a row: its name, its control, and where its value is from.

use std::rc::Rc;

use dwerg_settings::{Level, Origin, Record};
use nd::{
    components::{ContextMenu, MenuItem},
    prelude::*,
};

use crate::{
    Choose, Model, UseDefault, appearance, bar,
    control::{self, Now, Set, control, open, press},
    keyboard, prefs,
    providers::PROVIDERS,
    shortcuts, windows, words, workspaces,
};

/// What a row says beside its setting.
#[derive(Default)]
pub struct Said {
    /// Its label.
    pub label: String,
    /// The icon of the app that it is of.
    pub picture: Option<AnyElement>,
    /// What it is of, where that is not plain: the name of an app.
    pub of: Option<String>,
    /// Whether what is only in the file has a way to it in place of a control.
    pub is_found: bool,
    /// Whether it is on its own page, with what it is chosen with.
    pub is_chosen: bool,
    /// Whether a wide control goes under the label.
    pub is_narrow: bool,
    /// Whether it is the one that was asked for.
    pub is_marked: bool,
}

/// Whether a setting is chosen on a page of its own, which its row opens.
pub fn has_page(record: &Record) -> bool {
    appearance::has_page(record)
        || shortcuts::has_page(record)
        || keyboard::has_page(record)
        || bar::has_page(record)
        || record.key == PROVIDERS
        || workspaces::has_page(record)
}

/// The row of a key. Its control has the key for an id, so a test and a screen reader find it.
pub fn row(said: Said, record: &'static Record, key: &str, model: &Entity<Model>, cx: &App) -> AnyElement {
    let state = model.read(cx);
    let is_locked = state.broken().is_some_and(|(_, is_locked)| is_locked);
    let is_idle = !words::has_effect(key, state);
    let name = match &said.of {
        Some(of) => format!("{}, {of}", record.about.label),
        None => record.about.label.to_owned(),
    };
    let mut row = prefs::row(format!("{key}-row"), said.label)
        .before(said.picture)
        .help(words::under(record, state.trouble(key), state))
        .help(dwerg_setup_ui::chooser::error(key, cx))
        .dimmed(is_idle)
        .marked(said.is_marked)
        .note(said.of);
    if record.about.level == Level::File && said.is_found {
        let file = state.file().to_owned();
        let button =
            button(key.to_owned(), "Open in File…").focusable().on_click(move |_: &ClickEvent, _, _| open(&file));
        return row.control(button).build(cx);
    }
    let set = set(key, model);
    let disabled = is_locked || is_idle || state.care.pending(key);
    let now = Now { record, name: name.clone(), key, value: state.value(record, key), disabled };
    let source = Source::of(record, key, state, is_locked);
    row = row
        .beside(source.clone().map(|source| source.dot(key, &name, cx)))
        .menu(source.map(|source| move |menu| source.menu(menu)));
    if key == crate::battery::LIMIT {
        return crate::battery::limit(row, &now, model, cx);
    }
    if matches!(key, "power.lid" | "power.lid-docked" | "power.button") && !state.care.sleep.hibernate {
        let control = control::without_hibernate(&now, state.file(), &set);
        return row.control(with_retry(control, key, model, cx)).build(cx);
    }
    if has_page(record) && !said.is_chosen {
        let open = Choose(key.to_owned().into());
        let press = open.clone();
        let value = if keyboard::has_page(record) {
            keyboard::said(key, state)
        } else {
            control::said_here(record, now.value, state)
        };
        let button = icon_button(key.to_owned(), Icon::ChevronRight)
            .tooltip(format!("{name}, {value}"))
            .focusable()
            .on_click(move |_: &ClickEvent, window, cx| _ = cx.dispatch_action(window.id(), &open));
        let picture = appearance::is_wallpaper(key).then(|| appearance::thumbnail(key, said.is_narrow, model, cx));
        let row = if picture.is_some() { row.subtitle(value) } else { row.note(Some(value)) };
        let row = row.before(picture).control(with_retry(button, key, model, cx));
        return row.on_press(move |window, cx| _ = cx.dispatch_action(window.id(), &press)).build(cx);
    }
    if key == crate::gallery::FOLDER {
        let path = now.value.and_then(toml::Value::as_str);
        if let Some(path) = path {
            row = row.subtitle(path.rsplit('/').next().unwrap_or(path));
        }
        let choose = button(key.to_owned(), "Choose…").tab_stop(!now.disabled).disabled(now.disabled).on_click(
            move |_: &ClickEvent, window, cx| {
                let set = set.clone();
                dwerg_setup_ui::chooser::open(
                    crate::gallery::FOLDER,
                    window,
                    cx,
                    OpenDialog::directory().prompt("Choose Wallpaper Folder"),
                    move |chosen, cx| {
                        if let Some(folder) = chosen {
                            set(
                                folder
                                    .into_os_string()
                                    .into_string()
                                    .map(|path| Some(path.into()))
                                    .map_err(|_| "The folder name isn’t UTF-8.".to_owned()),
                                cx,
                            );
                        }
                    },
                );
            },
        );
        return row.control(with_retry(choose, key, model, cx)).build(cx);
    }
    if key == "appearance.accent" {
        let accents = with_retry(appearance::accents(&now, &set, cx), key, model, cx);
        return row.below(accents).build(cx);
    }
    if key == windows::BUTTONS {
        let picture = windows::picture_of_buttons(state, cx);
        let list = with_retry(windows::buttons(&now, state.file(), &set, state), key, model, cx);
        if said.is_narrow {
            return row.below(picture).control(list).build(cx);
        }
        return row.control(h_flex().gap(px(14.)).items_center().child(picture).child(list)).build(cx);
    }
    if let Some(press) = press(&now, &set) {
        row = row.on_change(press);
    }
    let control = control(&now, state.file(), &set);
    row.control(with_retry(control, key, model, cx)).build(cx)
}

/// A control, after a button that writes the last change again when it was refused.
pub(crate) fn with_retry(control: impl IntoElement, key: &str, model: &Entity<Model>, cx: &App) -> AnyElement {
    let state = model.read(cx);
    if !state.can_retry(key) {
        return control.into_any_element();
    }
    let (model, key) = (model.clone(), key.to_owned());
    let disabled = state.broken().is_some_and(|(_, is_locked)| is_locked);
    let retry = button(format!("{key}-retry"), "Try Again")
        .tab_stop(!disabled)
        .disabled(disabled)
        .on_click(move |_: &ClickEvent, _, cx| model.update(cx, |model, cx| model.retry(&key, cx)));
    h_flex().gap_2().items_center().child(retry).child(control).into_any_element()
}

/// What is wrong with a setting that has no row, under what it has in place of one.
pub fn trouble(key: &str, model: &Entity<Model>, cx: &App) -> Option<AnyElement> {
    let line = text(model.read(cx).trouble(key)?).text_size(px(13.)).text_color(cx.theme().text.secondary);
    let line = h_flex().w_full().gap(px(12.)).justify_center().items_center().child(line);
    Some(line.child(with_retry(div(), key, model, cx)).into_any_element())
}

/// What changes a key.
pub fn set(key: &str, model: &Entity<Model>) -> Set {
    let (model, key) = (model.clone(), key.to_owned());
    Rc::new(move |value, cx| {
        model.update(cx, |model, cx| match value {
            Ok(value) => model.set(&key, value, cx),
            Err(error) => model.refuse(&key, error, cx),
        });
    })
}

/// What stands beside the heading of a setting that has no row: a dot, if its value is not the default.
pub fn dot(record: &Record, model: &Model, cx: &App) -> Option<AnyElement> {
    let is_locked = model.broken().is_some_and(|(_, is_locked)| is_locked);
    let source = Source::of(record, &record.key, model, is_locked)?;
    Some(source.dot(&record.key, record.about.label, cx))
}

/// Where a value is from that is not the default, and the way back.
#[derive(Clone)]
struct Source {
    from: String,
    /// The same as a part of what the dot is called.
    spoken: String,
    /// The value in place of it, with what that is.
    back: String,
    /// What takes the user's value away, and is called this.
    undo: Option<(&'static str, UseDefault)>,
}

impl Source {
    fn of(record: &Record, key: &str, model: &Model, is_locked: bool) -> Option<Self> {
        let default = || format!("Default · {}", control::said_here(record, model.default_value(record), model));
        let (from, spoken) = match model.origin(key) {
            Origin::Default => return None,
            Origin::Managed(name) => (format!("Set by {name}"), format!("set by {name}")),
            Origin::Plugin(name) => (format!("Set by {name}"), format!("set by {name}")),
            Origin::User => ("Set by you".into(), "set by you".into()),
        };
        let (back, undo) = match (model.origin(key), model.beneath(record, key)) {
            (Origin::User, (Origin::Managed(name), value)) => {
                (format!("{name} · {}", control::said_here(record, value, model)), Some("Remove My Override"))
            }
            (Origin::User, (Origin::Plugin(name), value)) => {
                (format!("{name} · {}", control::said_here(record, value, model)), Some("Remove My Override"))
            }
            (Origin::User, _) => (default(), Some("Use Default")),
            _ => (default(), None),
        };
        let undo = undo.filter(|_| !is_locked).map(|name| (name, UseDefault(key.to_owned().into())));
        Some(Self { from, spoken, back, undo })
    }

    fn dot(self, key: &str, name: &str, cx: &App) -> AnyElement {
        let name = format!("{name}, {}, options", self.spoken);
        prefs::dot(format!("{key}-origin"), name, move |menu| self.menu(menu), cx)
    }

    fn menu(&self, menu: ContextMenu) -> ContextMenu {
        // An entry that does nothing: of two headings in a row a menu keeps the last.
        let back = MenuItem::action(self.back.clone(), UseDefault(SharedString::default())).enabled(false);
        let menu = menu.heading(self.from.clone()).entry(back);
        match &self.undo {
            Some((name, undo)) => menu.separator().item(*name, undo.clone()),
            None => menu,
        }
    }
}
