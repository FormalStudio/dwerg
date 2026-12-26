//! The shortcuts: a list of all of them, and a page for each on which they are taken away and typed.

use std::{collections::BTreeMap, str::FromStr as _};

use dwerg_settings::{
    Action, Keys, Origin, Record,
    keys::{Bound, Command, KeyCommand, Modifiers, Scope, Shortcut},
    records,
};
use nd::prelude::*;
use toml::{Table, Value};
use xkbcommon::xkb;

use crate::{Model, control::said, prefs, row::trouble};

/// The programs with a key.
pub const COMMANDS: &str = "keys.command";

/// What a field for a shortcut shows while it is empty.
const HINT: &str = "Super+Shift+A";

/// Shows the page of the user's own shortcut with this number, or that of a new one.
#[derive(Clone, Debug, PartialEq, Action)]
#[action(namespace = settings, no_json)]
pub struct EditCommand(pub usize);

/// Takes a shortcut from the setting whose page is shown.
#[derive(Clone, Debug, PartialEq, Action)]
#[action(namespace = settings, no_json)]
pub struct TakeAway(pub SharedString);

/// What a key is called that is not called what XKB calls it.
const NAMES: [(&str, &str); 31] = [
    (Shortcut::ABOVE_TAB, "Key Above Tab"),
    ("space", "Space"),
    ("Return", "Enter"),
    ("Escape", "Esc"),
    ("BackSpace", "Backspace"),
    ("Page_Up", "Page Up"),
    ("Page_Down", "Page Down"),
    ("Print", "Print Screen"),
    ("XF86AudioRaiseVolume", "Volume Up"),
    ("XF86AudioLowerVolume", "Volume Down"),
    ("XF86AudioMute", "Mute"),
    ("XF86AudioMicMute", "Microphone Mute"),
    ("XF86AudioPlay", "Play"),
    ("XF86AudioPause", "Pause Playback"),
    ("XF86AudioStop", "Stop"),
    ("XF86AudioNext", "Next Track"),
    ("XF86AudioPrev", "Previous Track"),
    ("XF86MonBrightnessUp", "Brightness Up"),
    ("XF86MonBrightnessDown", "Brightness Down"),
    ("XF86KbdBrightnessUp", "Keyboard Light Up"),
    ("XF86KbdBrightnessDown", "Keyboard Light Down"),
    ("XF86KbdLightOnOff", "Keyboard Light"),
    ("XF86Display", "Display Key"),
    ("XF86Keyboard", "Keyboard Key"),
    ("XF86RotationLockToggle", "Rotation Lock"),
    ("KP_Enter", "Keypad Enter"),
    ("KP_Add", "Keypad Plus"),
    ("KP_Subtract", "Keypad Minus"),
    ("KP_Multiply", "Keypad Times"),
    ("KP_Divide", "Keypad Divide"),
    ("KP_Decimal", "Keypad Point"),
];

/// Whether a record is a list of shortcuts, which has a page of its own.
pub fn has_page(record: &Record) -> bool {
    action(record).is_some()
}

fn action(record: &Record) -> Option<Action> {
    Action::named(record.key.strip_prefix("keys.")?)
}

fn record_of(action: Action) -> Option<&'static Record> {
    records().iter().find(|record| record.key.strip_prefix("keys.") == Some(action.name()))
}

/// The symbol of a key, found as the compositor finds it.
fn symbol(key: &str) -> xkb::Keysym {
    let mut chars = key.chars();
    if let (Some(one), None) = (chars.next(), chars.next()) {
        return xkb::utf32_to_keysym(one.to_lowercase().next().unwrap_or(one).into());
    }
    let exact = xkb::keysym_from_name(key, xkb::KEYSYM_NO_FLAGS);
    if exact.raw() == 0 { xkb::keysym_from_name(key, xkb::KEYSYM_CASE_INSENSITIVE) } else { exact }
}

/// The one character that a key writes.
fn writes(key: &str) -> Option<char> {
    let text = xkb::keysym_to_utf8(symbol(key));
    let text = text.trim_end_matches('\0');
    let mut chars = text.chars().filter(|c| !c.is_control() && !c.is_whitespace());
    chars.next().filter(|_| chars.next().is_none())
}

/// A shortcut as people say it.
pub fn spoken(shortcut: &Shortcut) -> String {
    let Shortcut { modifiers, key } = shortcut;
    let named = NAMES.iter().find(|(name, _)| name.eq_ignore_ascii_case(key)).map(|(_, said)| (*said).to_owned());
    let key = named.unwrap_or_else(|| match (key.strip_prefix("KP_"), key.strip_prefix("XF86"), writes(key)) {
        (Some(rest), ..) => format!("Keypad {}", rest.replace('_', " ")),
        (_, Some(rest), _) if is_only(rest) => apart(rest),
        (.., Some(one)) => one.to_uppercase().collect(),
        _ => key.replace('_', " "),
    });
    let Modifiers { super_, ctrl, alt, shift } = *modifiers;
    let held = [(super_, "Super+"), (ctrl, "Ctrl+"), (alt, "Alt+"), (shift, "Shift+")];
    held.into_iter().filter(|(is, _)| *is).map(|(_, name)| name).chain([&*key]).collect()
}

/// Whether what follows `XF86` in the name of a key can stand for it, and is the name of no other one.
fn is_only(rest: &str) -> bool {
    !rest.contains('_') && symbol(rest).raw() == 0 && NAMES.iter().all(|(_, said)| *said != apart(rest))
}

/// `ScreenSaver` in two words.
fn apart(name: &str) -> String {
    let mut words = String::new();
    let mut was_small = false;
    for c in name.chars() {
        if was_small && c.is_uppercase() {
            words.push(' ');
        }
        was_small = c.is_lowercase();
        words.push(c);
    }
    words
}

/// The shortcut that somebody types, by the names of XKB or by those that are shown.
pub fn typed(text: &str) -> Result<Shortcut, String> {
    let text = text.trim();
    let at = text.char_indices().next_back().map_or(0, |(end, _)| text[..end].rfind('+').map_or(0, |at| at + 1));
    let (held, key) = text.split_at(at);
    let key = key.trim();
    let is_it = |(name, said): &&(&str, &str)| name.eq_ignore_ascii_case(key) || said.eq_ignore_ascii_case(key);
    let shown = NAMES.iter().find(is_it).map(|(name, _)| (*name).to_owned());
    let key = shown.unwrap_or_else(|| {
        let key = key.strip_prefix("Keypad ").map_or_else(|| key.to_owned(), |rest| format!("KP_{rest}"));
        // Shift is a key of its own in a shortcut, and a letter is shown as it is on the key.
        if key.chars().count() == 1 { key.to_lowercase() } else { key.replace(' ', "_") }
    });
    let held: String = held.split_whitespace().collect();
    let mut shortcut = Shortcut::from_str(&format!("{held}{key}")).map_err(|error| error.to_string())?;
    if shortcut.key == Shortcut::ABOVE_TAB {
        return needs_more(shortcut);
    }
    if xkb::keysym_from_name(&shortcut.key, xkb::KEYSYM_NO_FLAGS).raw() == 0 && shortcut.key.chars().count() > 1 {
        let special = || symbol(&format!("XF86{}", shortcut.key.replace('_', "")));
        let found = Some(symbol(&shortcut.key)).filter(|found| found.raw() != 0).unwrap_or_else(special);
        if found.raw() == 0 {
            return Err(format!("There is no key “{}”", shortcut.key));
        }
        shortcut.key = xkb::keysym_get_name(found);
    }
    needs_more(shortcut)
}

/// A key that types or moves the caret would do so no longer.
fn needs_more(shortcut: Shortcut) -> Result<Shortcut, String> {
    let (key, held) = (&shortcut.key, shortcut.modifiers);
    let is_function = key.strip_prefix('F').is_some_and(|number| number.parse::<u8>().is_ok());
    let is_alone =
        is_function || key.starts_with("XF86") || matches!(&**key, "Print" | "Pause" | "Scroll_Lock" | "Menu" | "Help");
    if held.super_ || held.ctrl || held.alt || is_alone {
        return Ok(shortcut);
    }
    Err(format!("“{}” needs Super, Ctrl or Alt", spoken(&shortcut)))
}

fn is_same(one: &Shortcut, other: &Shortcut) -> bool {
    let is_key = one.key == other.key || symbol(&one.key).raw() != 0 && symbol(&one.key) == symbol(&other.key);
    one.modifiers == other.modifiers && is_key
}

/// Who has a shortcut.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Owner {
    Action(Action),
    /// A program, by its place in the list.
    Command(usize),
}

impl Owner {
    fn scope(self) -> Scope {
        match self {
            Self::Action(action) => action.scope(),
            Self::Command(_) => Scope::Any,
        }
    }
}

/// Every shortcut there is, with who has it. The first one of two gets it.
#[derive(Debug, Default)]
pub struct Bindings {
    all: Vec<(Shortcut, Owner)>,
    pub commands: Vec<KeyCommand>,
    /// The shortcuts of a key that another one has, and what is said of that.
    lost: BTreeMap<String, Vec<(Shortcut, String)>>,
}

impl Bindings {
    /// Those of the settings and of what was changed since.
    pub fn of(model: &Model) -> Self {
        let mut own = Table::new();
        for record in records().iter().filter(|record| record.key.starts_with("keys.")) {
            if let Some(value) =
                model.value(record, &record.key).filter(|_| *model.origin(&record.key) != Origin::Default)
            {
                own.insert(record.key["keys.".len()..].to_owned(), value.clone());
            }
        }
        let keys = own.try_into::<Keys>().unwrap_or_default();
        let place = |command: &Command| {
            keys.commands.iter().position(|one| one.command.as_ref().is_some_and(|one| std::ptr::eq(one, command)))
        };
        let owner = |bound: Bound<'_>| match bound {
            Bound::To(action) => Some(Owner::Action(action)),
            Bound::Command(command) => place(command).map(Owner::Command),
        };
        let all = keys.bindings().filter_map(|(shortcut, bound)| Some((shortcut, owner(bound)?))).collect();
        let mut bindings = Self { all, commands: keys.commands.clone(), lost: BTreeMap::new() };
        // One that lost takes nothing from those after it.
        let mut works: Vec<&(Shortcut, Owner)> = Vec::new();
        for one in &bindings.all {
            let (shortcut, owner) = one;
            let is_it = |(other, by): &&&(Shortcut, Owner)| by.scope().meets(owner.scope()) && is_same(other, shortcut);
            let Some((_, by)) = works.iter().find(is_it) else {
                works.push(one);
                continue;
            };
            if by == owner {
                continue;
            }
            let line = format!("“{}” has {}.", bindings.name(*by), spoken(shortcut));
            bindings.lost.entry(key_of(*owner)).or_default().push((shortcut.clone(), line));
        }
        bindings
    }

    fn name(&self, owner: Owner) -> String {
        match owner {
            Owner::Action(action) => record_of(action).map_or(action.name(), |record| record.about.label).to_owned(),
            Owner::Command(at) => self.commands.get(at).map(command_name).unwrap_or_default(),
        }
    }

    /// The shortcuts of a key that do nothing, and what is said of each.
    pub fn lost(&self, key: &str) -> impl Iterator<Item = &(Shortcut, String)> {
        self.lost.get(key).into_iter().flatten()
    }

    /// Who else has a shortcut that somebody is to get.
    fn others(&self, shortcut: &Shortcut, to: Owner) -> Vec<Owner> {
        let is_other =
            |(other, by): &&(Shortcut, Owner)| *by != to && by.scope().meets(to.scope()) && is_same(other, shortcut);
        self.all.iter().filter(is_other).map(|(_, by)| *by).collect()
    }
}

/// The key of a setting, or one for a command, which is none of its own.
fn key_of(owner: Owner) -> String {
    match owner {
        Owner::Action(action) => format!("keys.{}", action.name()),
        Owner::Command(at) => format!("{COMMANDS}.{at}"),
    }
}

/// The user's own shortcuts as they are written.
fn entries(model: &Model) -> Vec<Value> {
    model.now(COMMANDS).and_then(Value::as_array).cloned().unwrap_or_default()
}

fn command_name(command: &KeyCommand) -> String {
    let program = || command.command.clone().map(String::from);
    command.name.clone().filter(|name| !name.trim().is_empty()).or_else(program).unwrap_or_else(|| "No Name".into())
}

fn list(value: Option<&Value>) -> Vec<Shortcut> {
    let values = value.and_then(Value::as_array).into_iter().flatten();
    values.filter_map(|value| value.as_str()?.parse().ok()).collect()
}

fn values(list: &[Shortcut]) -> Value {
    Value::Array(list.iter().map(|shortcut| shortcut.to_string().into()).collect())
}

/// Gives a shortcut to one, and takes it from whoever has it.
fn give(model: &mut Model, shortcut: Shortcut, to: Owner, cx: &mut Context<Model>) {
    for other in model.bindings().others(&shortcut, to) {
        match other {
            Owner::Action(action) => {
                let key = key_of(other);
                let mut left = record_of(action).map(|record| list(model.value(record, &key))).unwrap_or_default();
                left.retain(|one| !is_same(one, &shortcut));
                model.set(&key, Some(values(&left)), cx);
            }
            Owner::Command(at) => {
                let mut commands = entries(model);
                if let Some(command) = commands.get_mut(at).and_then(Value::as_table_mut) {
                    command.remove("shortcut");
                }
                model.set(COMMANDS, Some(Value::Array(commands)), cx);
            }
        }
    }
    if let Owner::Action(action) = to {
        let key = key_of(to);
        let mut now = record_of(action).map(|record| list(model.value(record, &key))).unwrap_or_default();
        if !now.iter().any(|one| is_same(one, &shortcut)) {
            now.push(shortcut);
            model.set(&key, Some(values(&now)), cx);
        }
    }
}

/// Whether a setting is one that somebody looks for, by its name or by its keys.
pub fn is_wanted(record: &Record, wanted: &str, model: &Model) -> bool {
    is_in(&format!("{} {}", record.about.label, said(record, model.value(record, &record.key))), wanted)
}

fn is_in(text: &str, wanted: &str) -> bool {
    let text = text.to_lowercase();
    wanted.to_lowercase().split_whitespace().all(|word| text.contains(word))
}

/// The user's own shortcuts, and a row that adds one.
pub fn commands(
    wanted: &str,
    is_marked: bool,
    is_locked: bool,
    model: &Entity<Model>,
    cx: &App,
) -> Option<prefs::Group> {
    let bindings = model.read(cx).bindings();
    let mut rows = Vec::new();
    for (at, command) in bindings.commands.iter().enumerate() {
        let name = command_name(command);
        let keys = command.shortcut.as_ref().map_or_else(|| "None".into(), spoken);
        if is_in(&format!("{name} {keys}"), wanted) {
            let help = bindings.lost(&key_of(Owner::Command(at))).map(|(_, line)| line.clone()).collect();
            rows.push(opens(format!("command-{at}"), name, Some(keys), help, at, false).build(cx));
        }
    }
    if wanted.is_empty() {
        let row =
            opens("add-command".into(), "Add Your Own…".into(), None, Vec::new(), bindings.commands.len(), is_locked);
        rows.push(row.build(cx));
    } else if rows.is_empty() {
        return None;
    }
    let group = prefs::group(Some("Your Own".into())).rows(rows).target(format!("{COMMANDS}-row"), is_marked);
    Some(match trouble(COMMANDS, model, cx) {
        Some(trouble) => group.above(trouble),
        None => group,
    })
}

fn opens(id: String, name: String, keys: Option<String>, help: Vec<String>, at: usize, disabled: bool) -> prefs::Row {
    let spoken = keys.as_ref().map_or_else(|| name.clone(), |keys| format!("{name}, {keys}"));
    let button = icon_button(id.clone(), Icon::ChevronRight)
        .tooltip(spoken)
        .disabled(disabled)
        .on_click(move |_: &ClickEvent, window, cx| _ = cx.dispatch_action(window.id(), &EditCommand(at)));
    let row = prefs::row(format!("{id}-row"), name).help(help).note(keys).dimmed(disabled).control(button);
    if disabled {
        return row;
    }
    row.on_press(move |window, cx| _ = cx.dispatch_action(window.id(), &EditCommand(at)))
}

/// What is said of the shortcut in a field, and whether it is one.
fn judged(
    field: &Entity<TextFieldState>,
    now: Option<&Shortcut>,
    to: Owner,
    model: &Model,
    cx: &App,
) -> (Vec<String>, bool) {
    let text = field.read(cx).text().trim().to_owned();
    let read = typed(&text);
    let help = match &read {
        _ if text.is_empty() => Vec::new(),
        Err(error) => vec![format!("{error}.")],
        Ok(shortcut) if now.is_some_and(|now| is_same(now, shortcut)) => {
            model.bindings().lost(&key_of(to)).map(|(_, line)| line.clone()).collect()
        }
        Ok(shortcut) => {
            let bindings = model.bindings();
            let others = bindings.others(shortcut, to);
            others.into_iter().map(|by| format!("“{}” has it, and loses it.", bindings.name(by))).collect()
        }
    };
    (help, read.is_ok())
}

fn field(
    id: &'static str,
    label: &'static str,
    hint: &'static str,
    state: &Entity<TextFieldState>,
    is_locked: bool,
) -> TextField {
    text_field(id).bind(state).label(label).placeholder(hint).disabled(is_locked)
}

/// The page of an action: its shortcuts, and a field for another one.
pub fn page(
    record: &'static Record,
    typing: &Entity<TextFieldState>,
    is_locked: bool,
    model: &Entity<Model>,
    cx: &App,
) -> Vec<AnyElement> {
    let (Some(action), state) = (action(record), model.read(cx)) else { return Vec::new() };
    let now = list(state.value(record, &record.key));
    let mut rows: Vec<_> = now
        .iter()
        .enumerate()
        .map(|(at, shortcut)| {
            let keys = spoken(shortcut);
            let take = TakeAway(shortcut.to_string().into());
            let button = icon_button(format!("take-{at}"), Icon::Trash)
                .tooltip(format!("Remove {keys}"))
                .disabled(is_locked)
                .on_click(move |_: &ClickEvent, window, cx| _ = cx.dispatch_action(window.id(), &take));
            let lost = state.bindings().lost(&record.key).filter(|(one, _)| one == shortcut);
            let help = lost.map(|(_, line)| line.clone());
            prefs::row(format!("shortcut-{at}"), keys).help(help).control(button).build(cx)
        })
        .collect();
    if rows.is_empty() {
        rows.push(prefs::row("no-shortcut".into(), "No Shortcut").dimmed(true).build(cx));
    }
    let mut parts = Vec::new();
    parts.extend(trouble(&record.key, model, cx));
    let dot = crate::row::dot(record, state, cx);
    parts.push(prefs::group(Some("Shortcuts".into())).beside(dot).rows(rows).build(cx));
    let (help, is_right) = judged(typing, None, Owner::Action(action), state, cx);
    let input = field("typed-shortcut", "New Shortcut", HINT, typing, is_locked).w(px(160.));
    let (model, typing) = (model.clone(), typing.clone());
    let add =
        button("add-shortcut", "Add").disabled(!is_right || is_locked).on_click(move |_: &ClickEvent, window, cx| {
            let Ok(shortcut) = typed(typing.read(cx).text()) else { return };
            model.update(cx, |model, cx| give(model, shortcut, Owner::Action(action), cx));
            typing.update(cx, |field, cx| field.set_text("", window, cx));
        });
    let row = prefs::row("typed-shortcut-row".into(), "New Shortcut").help(help);
    let row = row.control(h_flex().flex_none().gap(px(8.)).items_center().child(input).child(add));
    parts.push(prefs::group(None).rows([row.build(cx)]).build(cx));
    parts
}

/// Takes a shortcut away.
pub fn take_away(key: &str, shortcut: &str, model: &mut Model, cx: &mut Context<Model>) {
    let mut left = list(model.now(key));
    left.retain(|one| one.to_string() != shortcut);
    model.set(key, Some(values(&left)), cx);
}

/// What is typed of one of the user's own shortcuts.
pub struct Draft {
    pub name: Entity<TextFieldState>,
    pub command: Entity<TextFieldState>,
    pub shortcut: Entity<TextFieldState>,
    /// The entry of the list that it changes, or none for a new one.
    pub was: Option<Value>,
}

impl Draft {
    fn kept(&self) -> Option<Shortcut> {
        self.was.as_ref()?.get("shortcut")?.as_str()?.parse().ok()
    }

    /// Where its entry is after the list has changed, or none if it is there no longer.
    pub fn place(&self, at: usize, model: &Model) -> Option<usize> {
        let entries = entries(model);
        match &self.was {
            None => Some(model.bindings().commands.len()),
            Some(was) if entries.get(at) == Some(was) => Some(at),
            Some(was) => entries.iter().position(|one| one == was),
        }
    }

    /// What the fields hold, if it can be kept. The shortcut can be left out.
    fn read(&self, cx: &App) -> Result<(Table, Option<Shortcut>), String> {
        let text = |field: &Entity<TextFieldState>| field.read(cx).text().trim().to_owned();
        let (name, command, keys) = (text(&self.name), text(&self.command), text(&self.shortcut));
        Command::try_from(command.clone())?;
        let shortcut = if keys.is_empty() { None } else { Some(typed(&keys)?) };
        let mut table = Table::new();
        if !name.is_empty() {
            table.insert("name".into(), name.into());
        }
        if let Some(shortcut) = &shortcut {
            table.insert("shortcut".into(), shortcut.to_string().into());
        }
        table.insert("command".into(), command.into());
        Ok((table, shortcut))
    }

    pub fn is_right(&self, cx: &App) -> bool {
        self.read(cx).is_ok()
    }

    /// Fills the fields with the command at a place, or empties them.
    pub fn fill(&mut self, at: usize, model: &Entity<Model>, window: &mut Window, cx: &mut App) {
        self.was = entries(model.read(cx)).get(at).cloned();
        let command = model.read(cx).bindings().commands.get(at).cloned().unwrap_or_default();
        let program = command.command.map(String::from).unwrap_or_default();
        let keys = command.shortcut.as_ref().map(spoken).unwrap_or_default();
        for (field, text) in
            [(&self.name, command.name.unwrap_or_default()), (&self.command, program), (&self.shortcut, keys)]
        {
            field.update(cx, |field, cx| field.set_text(text, window, cx));
        }
    }

    /// Keeps it at its place in the list, or after the last if it is new.
    pub fn keep(&self, at: usize, model: &Entity<Model>, cx: &mut App) {
        let Ok((table, shortcut)) = self.read(cx) else { return };
        let kept = self.kept();
        model.update(cx, |model, cx| {
            // One that stays as it was takes nothing from anybody.
            let new = shortcut.filter(|new| !kept.as_ref().is_some_and(|kept| is_same(kept, new)));
            if let Some(shortcut) = new {
                give(model, shortcut, Owner::Command(at), cx);
            }
            let mut commands = entries(model);
            match commands.get_mut(at).filter(|_| self.was.is_some()) {
                Some(command) => *command = Value::Table(table),
                None => commands.push(Value::Table(table)),
            }
            model.set(COMMANDS, Some(Value::Array(commands)), cx);
        });
    }

    /// The page with the fields. One that is there can be removed.
    pub fn page(
        &self,
        at: usize,
        is_narrow: bool,
        is_locked: bool,
        leave: impl Fn(&mut Window, &mut App) + 'static,
        model: &Entity<Model>,
        cx: &App,
    ) -> Vec<AnyElement> {
        let state = model.read(cx);
        let row = |id: &'static str, label: &'static str, hint: &'static str, typing: &Entity<TextFieldState>| {
            let input = field(id, label, hint, typing, is_locked).w(px(if is_narrow { 200. } else { 300. }));
            prefs::row(format!("{id}-row"), label).control(input)
        };
        let (help, _) = judged(&self.shortcut, self.kept().as_ref(), Owner::Command(at), state, cx);
        let rows = [
            row("command-name", "Name", "Terminal", &self.name),
            row("command-program", "Command", "foot --maximized", &self.command),
            row("typed-shortcut", "Shortcut", HINT, &self.shortcut).help(help),
        ];
        let rows = rows.map(|row| row.build(cx));
        let mut parts: Vec<_> = trouble(COMMANDS, model, cx).into_iter().collect();
        parts.push(prefs::group(None).rows(rows).build(cx));
        if self.was.is_some() {
            let mut left = entries(state);
            if at < left.len() {
                left.remove(at);
            }
            let (model, left) = (model.clone(), (!left.is_empty()).then_some(Value::Array(left)));
            let button = button("remove-command", "Remove Shortcut")
                .variant(ButtonVariant::Destructive)
                .disabled(is_locked)
                .on_click(move |_: &ClickEvent, window, cx| {
                    model.update(cx, |model, cx| model.set(COMMANDS, left.clone(), cx));
                    leave(window, cx);
                });
            parts.push(h_flex().justify_center().child(button).into_any_element());
        }
        parts
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_shortcut_is_said_as_it_is_on_the_keys_and_read_again() {
        for (kept, said) in [
            ("Super+q", "Super+Q"),
            ("Super+period", "Super+."),
            ("Super+Page_Down", "Super+Page Down"),
            ("Super+KP_4", "Super+Keypad 4"),
            ("Ctrl+Alt+Delete", "Ctrl+Alt+Delete"),
            ("Alt+Shift+AboveTab", "Alt+Shift+Key Above Tab"),
            ("Super+plus", "Super++"),
            ("Shift+XF86AudioRaiseVolume", "Shift+Volume Up"),
            ("XF86AudioMedia", "Audio Media"),
            ("F12", "F12"),
        ] {
            let shortcut: Shortcut = kept.parse().unwrap();
            assert_eq!(spoken(&shortcut), said);
            assert!(is_same(&typed(said).unwrap(), &shortcut), "{said}");
        }
        let same: [Shortcut; 4] = ["Super+L", "Super+l", "Super+left", "Super+Left"].map(|text| text.parse().unwrap());
        assert!(is_same(&same[0], &same[1]) && is_same(&same[2], &same[3]) && !is_same(&same[1], &same[3]));
        assert_eq!(typed(" super + SHIFT + page_down ").unwrap().to_string(), "Super+Shift+Page_Down");
        assert_eq!(typed("super+left").unwrap().to_string(), "Super+Left");
    }

    #[test]
    fn every_special_key_is_read_as_it_is_said() {
        for symbol in (0xff80..=0xffb9).chain(0x1008_1000..=0x1008_ffff) {
            let name = xkb::keysym_get_name(symbol.into());
            if name.starts_with("KP_") || name.starts_with("XF86") {
                let shortcut: Shortcut = format!("Super+{name}").parse().unwrap();
                assert!(is_same(&typed(&spoken(&shortcut)).unwrap(), &shortcut), "{name}: {}", spoken(&shortcut));
            }
        }
    }

    #[test]
    fn what_cannot_be_a_shortcut_is_said() {
        for (text, wanted) in [
            ("a", "“A” needs Super, Ctrl or Alt"),
            ("Shift+Left", "“Shift+Left” needs Super, Ctrl or Alt"),
            ("Super+Foo", "There is no key “Foo”"),
        ] {
            assert_eq!(typed(text).unwrap_err(), wanted);
        }
        for text in ["", "Super", "Super+", "Hyper+a"] {
            assert!(typed(text).is_err(), "{text}");
        }
    }

    #[test]
    fn every_key_that_has_a_name_is_one_of_xkbs() {
        for (name, _) in &NAMES[1..] {
            assert_ne!(symbol(name).raw(), 0, "{name}");
        }
        for (shortcut, _) in Keys::default().bindings() {
            assert!(is_same(&typed(&spoken(&shortcut)).unwrap(), &shortcut), "{shortcut}");
        }
    }
}
