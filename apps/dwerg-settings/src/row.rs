//! A setting as a row: its name, its control, and where its value is from.

use std::rc::Rc;

use dwerg_settings::{Level, Origin, Record, Waits};
use nd::{
    components::{ContextMenu, MenuItem},
    prelude::*,
};

use crate::{
    Model, UseDefault,
    control::{Now, Set, control, open, press, said},
    prefs, words,
};

/// What a row says beside its setting.
pub struct Said {
    /// Its label.
    pub label: String,
    /// What it is of, where that is not plain: the name of an app.
    pub of: Option<String>,
    /// Whether what is only in the file has a way to it in place of a control.
    pub is_found: bool,
}

/// The row of a key. Its control has the key for an id, so a test and a screen reader find it.
pub fn row(said: Said, record: &'static Record, key: &str, model: &Entity<Model>, cx: &App) -> AnyElement {
    let state = model.read(cx);
    let is_locked = state.broken().is_some_and(|(_, is_locked)| is_locked);
    let is_waiting = matches!(record.about.more.waits, Some(Waits::For(_)));
    let is_idle = is_waiting || !words::has_effect(key, state);
    let name = match &said.of {
        Some(of) => format!("{}, {of}", record.about.label),
        None => record.about.label.to_owned(),
    };
    let mut row = prefs::row(format!("{key}-row"), said.label)
        .help(words::under(record, state.trouble(key), state))
        .dimmed(is_idle)
        .note(
            said.of
                .into_iter()
                .chain(is_waiting.then(|| "Not yet".to_owned()))
                .reduce(|of, wait| format!("{of} · {wait}")),
        );
    if record.about.level == Level::File && said.is_found {
        let file = state.file().to_owned();
        let button = button(key.to_owned(), "Open in File…").on_click(move |_: &ClickEvent, _, _| open(&file));
        return row.control(button).build(cx);
    }
    let set: Set = {
        let (model, key) = (model.clone(), key.to_owned());
        Rc::new(move |value, cx| {
            model.update(cx, |model, cx| match value {
                Ok(value) => model.set(&key, value, cx),
                Err(error) => model.refuse(&key, error, cx),
            });
        })
    };
    let now = Now { record, name: name.clone(), key, value: state.value(record, key), disabled: is_locked || is_idle };
    if let Some(press) = press(&now, &set) {
        row = row.on_press(move |_, cx| press(cx));
    }
    let mut control = control(&now, state.file(), &set);
    if state.can_retry(key) {
        let (model, key) = (model.clone(), key.to_owned());
        let retry = button(format!("{key}-retry"), "Try Again")
            .disabled(is_locked)
            .on_click(move |_: &ClickEvent, _, cx| model.update(cx, |model, cx| model.retry(&key, cx)));
        control = h_flex().gap_2().items_center().child(retry).child(control).into_any_element();
    }
    let source = Source::of(record, key, state, is_locked || is_waiting);
    let dot = source.clone().map(|source| {
        let name = format!("{name}, s{}, options", &source.from[1..]);
        prefs::dot(format!("{key}-origin"), name, move |menu| source.menu(menu), cx)
    });
    row.beside(dot).menu(source.map(|source| move |menu| source.menu(menu))).control(control).build(cx)
}

/// Where a value is from that is not the default, and the way back.
#[derive(Clone)]
struct Source {
    from: String,
    /// The value in place of it, with what that is.
    back: String,
    /// What takes the user's value away, and is called this.
    undo: Option<(&'static str, UseDefault)>,
}

impl Source {
    fn of(record: &Record, key: &str, model: &Model, is_locked: bool) -> Option<Self> {
        let default = || format!("Default · {}", said(record, record.default.as_ref()));
        let (from, back, undo) = match model.origin(key) {
            Origin::Default => return None,
            Origin::Plugin(name) => (format!("Set by {name}"), default(), None),
            Origin::User => match model.beneath(record, key) {
                (Origin::Plugin(name), value) => {
                    ("Set by you".into(), format!("{name} · {}", said(record, value)), Some("Remove My Override"))
                }
                _ => ("Set by you".into(), default(), Some("Use Default")),
            },
        };
        let undo = undo.filter(|_| !is_locked).map(|name| (name, UseDefault(key.to_owned().into())));
        Some(Self { from, back, undo })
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
