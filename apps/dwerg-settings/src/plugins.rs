//! Local shell plugins. Only the worker touches their files, and it keeps no JavaScript in the view.

mod elsewhere;
mod values;

use std::{
    collections::{HashMap, VecDeque},
    io,
    path::PathBuf,
};

use dwerg_plugin_api::{self as api, Account, Manifest};
use dwerg_services::calendars::Password;
use dwerg_settings::Record;
use nd::prelude::*;
use toml::{Table, Value};

pub use self::values::Keyring;
use self::{
    elsewhere::Elsewhere,
    values::{Page, Typing},
};
use crate::{Model, Shown, View, prefs, row as setting};

pub(crate) const LAYOUT: &str = "tiling.plugin";
pub(crate) const BUILT_IN: &str = "Built-in";

pub(crate) fn matches(text: &str) -> bool {
    let words = "plugins extensions add-ons dwerg install update";
    let text = text.to_lowercase();
    let matches = |part: &str| words.split_whitespace().any(|word| word.starts_with(part));
    text.split_whitespace().any(matches)
        && text.split_whitespace().all(|part| {
            matches(part) || ["layout", "tiling", "split", "dwindle"].iter().any(|word| word.starts_with(part))
        })
}

struct Entry {
    id: String,
    name: String,
    detail: String,
    enabled: Option<bool>,
    layout: bool,
    /// What the plugin says of itself and what the user has chosen for it, unless it is broken.
    about: Option<(Manifest, Table)>,
}

enum Change {
    Read,
    Install(PathBuf),
    Update(String, PathBuf),
    Enable(String, bool),
    Remove(String),
    Set { id: String, key: String, value: Value },
    AddAccount { id: String, key: String, account: Account, password: Password },
    RemoveAccount { id: String, key: String, value: Value, account: Account },
}

/// Where the plugins are, what was chosen for them, and who keeps the passwords.
#[derive(Clone)]
struct Place {
    root: PathBuf,
    settings: PathBuf,
    keyring: Keyring,
}

impl Change {
    fn apply(self, Place { root, settings, keyring }: &Place) -> io::Result<()> {
        let manifest = |id: &str| api::read(root, id).map(|plugin| plugin.manifest);
        match self {
            Self::Read => Ok(()),
            Self::Install(source) => api::install(root, &source).map(|_| ()),
            Self::Update(id, source) => api::update(root, &id, &source).map(|_| ()),
            Self::Enable(id, on) => api::set_enabled(root, &id, on),
            Self::Remove(id) => {
                let about = manifest(&id).and_then(|about| Ok((api::values(settings, &about)?, about)));
                api::remove(root, &id)?;
                for account in about.iter().flat_map(|(values, about)| values::accounts(about, values)) {
                    keyring(&values::login(&account), None);
                }
                api::forget_values(settings, &id)
            }
            Self::Set { id, key, value } => api::set_value(settings, &manifest(&id)?, &key, Some(value)),
            Self::AddAccount { id, key, account, password } => {
                values::add(settings, &manifest(&id)?, &key, (&account, &password), keyring)
            }
            Self::RemoveAccount { id, key, value, account } => {
                api::set_value(settings, &manifest(&id)?, &key, Some(value))?;
                keyring(&values::login(&account), None);
                Ok(())
            }
        }
    }
}

fn explain(error: io::Error) -> String {
    match error.kind() {
        io::ErrorKind::AlreadyExists => "A plugin with this ID is already installed.".into(),
        io::ErrorKind::NotFound => "Check that the folder contains manifest.toml and main.js.".into(),
        io::ErrorKind::PermissionDenied => "Check that you have permission to access this folder.".into(),
        _ => error.to_string(),
    }
}

#[derive(Default)]
pub(crate) struct Plugins {
    root: Option<PathBuf>,
    keyring: Option<Keyring>,
    /// Nothing while nobody follows it.
    elsewhere: Option<Elsewhere>,
    /// What is typed for a list, by the plugin and the setting.
    typing: HashMap<[String; 2], Typing>,
    waiting: VecDeque<Change>,
    entries: Vec<Entry>,
    error: Option<String>,
    busy: bool,
}

impl Plugins {
    pub(crate) fn at(root: PathBuf) -> Self {
        Self { root: Some(root), ..Self::default() }
    }

    pub(crate) fn clear_passwords(&self, window: &mut Window, cx: &mut App) {
        for typing in self.typing.values() {
            typing.clear_password(window, cx);
        }
    }

    pub(crate) fn keep_passwords_with(&mut self, keyring: Keyring) {
        self.keyring = Some(keyring);
    }

    fn place(&self) -> io::Result<Place> {
        let (root, settings) = match &self.root {
            Some(root) => (root.clone(), root.with_file_name("plugin-settings")),
            None => (api::root()?, api::settings_root()?),
        };
        Ok(Place { root, settings, keyring: self.keyring.clone().unwrap_or_else(values::session) })
    }

    /// Shows the choice at once, and writes it when the changes before it are done.
    fn set(&mut self, id: &str, key: &str, value: Value, cx: &mut Context<Self>) {
        let about = self.entries.iter_mut().find(|entry| entry.id == id).and_then(|entry| entry.about.as_mut());
        if let Some((_, values)) = about {
            values.insert(key.into(), value.clone());
        }
        let change = Change::Set { id: id.into(), key: key.into(), value };
        if self.busy {
            self.waiting.push_back(change)
        } else {
            self.run(change, cx)
        }
        cx.notify();
    }

    pub(crate) fn contains(&self, query: &str) -> bool {
        self.entries.iter().any(|entry| {
            let words = format!("{} {} plugin", entry.name, entry.id).to_lowercase();
            query.to_lowercase().split_whitespace().all(|word| words.contains(word))
        })
    }

    fn load(place: &Place, change: Change) -> io::Result<Found> {
        let error = change.apply(place).err().map(explain);
        let root = &place.root;
        let mut entries = Vec::new();
        for id in api::list(root)? {
            let entry = match api::read(root, &id) {
                Ok(plugin) => Entry {
                    detail: format!("Version {}", plugin.manifest.version),
                    id,
                    name: plugin.manifest.name.clone(),
                    enabled: Some(plugin.enabled),
                    layout: plugin.manifest.layout,
                    about: Some((api::values(&place.settings, &plugin.manifest).unwrap_or_default(), plugin.manifest))
                        .map(|(values, about)| (about, values)),
                },
                Err(error) => {
                    Entry { name: id.clone(), id, detail: explain(error), enabled: None, layout: false, about: None }
                }
            };
            entries.push(entry);
        }
        Ok(Found { entries, error })
    }

    fn make_fields(&mut self, cx: &mut Context<Self>) {
        let mut before = std::mem::take(&mut self.typing);
        for (about, _) in self.entries.iter().filter_map(|entry| entry.about.as_ref()) {
            for setting in &about.settings {
                let key = [about.id.clone(), setting.id.clone()];
                if let Some(typing) = before.remove(&key).or_else(|| Typing::new(setting, cx)) {
                    self.typing.insert(key, typing);
                }
            }
        }
    }

    pub(crate) fn refresh(&mut self, cx: &mut Context<Self>) {
        self.run(Change::Read, cx);
        let folder = match &self.root {
            Some(root) => Some(root.with_file_name("plugin-cache")),
            None => dwerg_services::feeds::cache_root(),
        };
        if let Some(folder) = folder.filter(|_| self.elsewhere.is_none()) {
            self.elsewhere = Some(Elsewhere::new());
            elsewhere::follow(folder, None, cx.weak_entity());
        }
    }

    fn hear_elsewhere(&mut self, found: Elsewhere, cx: &mut Context<Self>) {
        if self.elsewhere.as_ref() != Some(&found) {
            self.elsewhere = Some(found);
            cx.notify();
        }
    }

    fn run(&mut self, change: Change, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.busy = true;
        self.error = None;
        cx.notify();
        let this = cx.weak_entity();
        let place = self.place();
        nd::system::spawn(async move { Self::load(&place?, change) }, move |result, cx| {
            let _ = this.update(cx, |this, cx| {
                let found = result.unwrap_or_else(|error| Found { entries: Vec::new(), error: Some(explain(error)) });
                this.busy = false;
                (this.entries, this.error) = (found.entries, found.error);
                this.make_fields(cx);
                if let Some(next) = this.waiting.pop_front() {
                    let error = this.error.take();
                    this.run(next, cx);
                    this.error = error;
                }
                cx.notify();
            });
        });
    }
}

struct Found {
    entries: Vec<Entry>,
    error: Option<String>,
}

fn selected(model: &Model) -> &str {
    model.now(LAYOUT).and_then(Value::as_str).unwrap_or_default()
}

struct Choices {
    options: Vec<(String, String)>,
    index: usize,
    help: String,
}

impl Plugins {
    pub(crate) fn has_layouts(&self, model: &Model) -> bool {
        !selected(model).is_empty() || self.entries.iter().any(|entry| entry.layout)
    }

    fn choices(&self, current: &str) -> Choices {
        let mut options = vec![(String::new(), BUILT_IN.into())];
        let layouts = self.entries.iter().filter(|entry| entry.layout);
        for entry in layouts.clone().filter(|entry| entry.enabled == Some(true)) {
            let duplicate =
                entry.name == BUILT_IN || layouts.clone().any(|other| other.name == entry.name && other.id != entry.id);
            let name = if duplicate { format!("{} ({})", entry.name, entry.id) } else { entry.name.clone() };
            options.push((entry.id.clone(), name));
        }
        let (index, help) = if let Some(index) = options.iter().position(|(id, _)| id == current) {
            let help = if options.len() == 1 {
                "Turn on a layout plugin in Plugins to change how Split places new windows."
            } else {
                "Controls where new windows open in Split. Free and Scrolling stay the same."
            };
            (index, help)
        } else {
            // Preserve a saved choice across disable and removal, but never offer it as a new choice.
            let name = match layouts.clone().find(|entry| entry.id == current) {
                Some(entry) => format!("{} (Off)", entry.name),
                None => format!("{current} (Unavailable)"),
            };
            options.push((current.into(), name));
            (options.len() - 1, "Split uses the built-in layout until the selected plugin is enabled.")
        };
        Choices { options, index, help: help.into() }
    }

    pub(crate) fn layout(
        &self,
        record: &Record,
        model: &Entity<Model>,
        narrow: bool,
        marked: bool,
        cx: &App,
    ) -> AnyElement {
        let state = model.read(cx);
        let Choices { options, index, help } = self.choices(selected(state));
        let labels: Vec<_> = options.iter().map(|(_, label)| label.clone()).collect();
        let change = setting::set(LAYOUT, model);
        let built_in_by_default = state.beneath(record, LAYOUT).1.and_then(Value::as_str).is_none_or(str::is_empty);
        let list = select(LAYOUT, labels)
            .label(record.about.label)
            .selected(index)
            // This changes only the preference. Built-in remains available while a scan runs.
            .tab_stop(!(options.len() == 1 || state.broken().is_some_and(|(_, locked)| locked)))
            .disabled(options.len() == 1 || state.broken().is_some_and(|(_, locked)| locked))
            .on_change(move |to: &SelectChanged, _, cx| {
                if let Some((id, _)) = options.get(to.index).filter(|_| to.index != index) {
                    let reset = id.is_empty() && built_in_by_default;
                    change(Ok((!reset).then(|| Value::String(id.clone()))), cx);
                }
            });
        let control = setting::with_retry(list, LAYOUT, model, cx);
        let row = prefs::row(format!("{LAYOUT}-row"), record.about.label)
            .beside(setting::dot(record, state, cx))
            .marked(marked)
            .help([state.trouble(LAYOUT).unwrap_or(help)]);
        if narrow { row.below(control) } else { row.control(control) }.build(cx)
    }
}

pub(crate) fn groups(
    plugins: &Entity<Plugins>,
    model: &Entity<Model>,
    layout: Option<AnyElement>,
    cx: &Context<View>,
) -> Vec<prefs::Group> {
    let state = plugins.read(cx);
    let list = plugins.clone();
    let choose = button("install-plugin", "Choose Folder…").tab_stop(!state.busy).disabled(state.busy).on_click(
        move |_: &ClickEvent, window, cx| {
            let list = list.clone();
            let dialog = OpenDialog::directory().title("Choose a Plugin Folder").prompt("Install");
            dwerg_setup_ui::chooser::open("install-plugin", window, cx, dialog, move |chosen, cx| {
                if let Some(path) = chosen {
                    list.update(cx, |list, cx| list.run(Change::Install(path), cx));
                }
            });
        },
    );
    let install = prefs::row("install-plugin-row".into(), "Install a Plugin")
        .help(["New plugins start turned off.".into()])
        .help(dwerg_setup_ui::chooser::error("install-plugin", cx))
        .control(choose)
        .build(cx);
    let mut groups = Vec::new();
    if let Some(error) = &state.error {
        let row = prefs::row("plugin-error".into(), "Couldn’t Update Plugins").help([error.clone()]).build(cx);
        groups.push(prefs::group(None).rows([row]));
    }
    let list = plugins.clone();
    let refresh = icon_button("refresh-plugins", Icon::RotateCw)
        .tooltip("Refresh Plugins")
        .tab_stop(!state.busy)
        .disabled(state.busy)
        .on_click(move |_: &ClickEvent, _, cx| list.update(cx, Plugins::refresh));
    let mut installed = prefs::group(Some("Installed".into())).beside(Some(refresh.into_any_element()));
    if state.entries.is_empty() {
        let label = if state.busy { "Loading Plugins…" } else { "No Plugins Installed" };
        installed = installed.rows([prefs::row("no-plugins".into(), label).dimmed(true).build(cx)]);
    }
    let chosen = selected(model.read(cx));
    groups.push(
        installed.rows(state.entries.iter().map(|entry| row(plugins, entry, state.busy, entry.id == chosen, cx))),
    );
    groups.push(prefs::group(None).rows(layout).rows([install]));
    groups
}

fn toggle(plugins: &Entity<Plugins>, entry: &Entry, busy: bool) -> Option<Switch> {
    entry.enabled.map(|enabled| {
        let (list, id) = (plugins.clone(), entry.id.clone());
        switch(format!("enable-plugin-{id}"))
            .label(entry.name.clone())
            .checked(enabled)
            .tab_stop(!busy)
            .disabled(busy)
            .on_toggle(move |to: &Toggled, _, cx| {
                list.update(cx, |list, cx| list.run(Change::Enable(id.clone(), to.checked), cx))
            })
    })
}

pub(crate) fn details(plugins: &Entity<Plugins>, id: &str, layout: Option<AnyElement>, cx: &App) -> Vec<prefs::Group> {
    let state = plugins.read(cx);
    let Some(entry) = state.entries.iter().find(|entry| entry.id == id) else {
        return vec![prefs::group(None).rows([prefs::row("removed-plugin".into(), "Plugin Removed").build(cx)])];
    };
    let busy = state.busy;
    let (list, id, name) = (plugins.clone(), entry.id.clone(), entry.name.clone());
    let key = format!("update-plugin-{id}");
    let update = entry.enabled.map(|_| {
        let (list, id, key) = (list.clone(), id.clone(), key.clone());
        let title = format!("Update {} from Folder", entry.name);
        button(key.clone(), "Update…").tab_stop(!busy).disabled(busy).on_click(move |_: &ClickEvent, window, cx| {
            let (list, id) = (list.clone(), id.clone());
            let dialog = OpenDialog::directory().title(title.clone()).prompt("Replace Installed Copy");
            dwerg_setup_ui::chooser::open(&key, window, cx, dialog, move |chosen, cx| {
                if let Some(path) = chosen {
                    list.update(cx, |list, cx| list.run(Change::Update(id, path), cx));
                }
            });
        })
    });
    let remove = icon_button(format!("remove-plugin-{id}"), Icon::Trash)
        .tooltip(format!("Remove {name}"))
        .tab_stop(!busy)
        .disabled(busy)
        .on_click(move |_: &ClickEvent, window, cx| {
            let (list, id) = (list.clone(), id.clone());
            let body = format!(
                "This removes the installed copy of {id} and its settings. The original folder stays where it is."
            );
            window.confirm(cx, format!("Remove “{name}”?"), Some(body.into()), "Remove", move |yes, cx| {
                if yes {
                    list.update(cx, |list, cx| list.run(Change::Remove(id), cx));
                }
            });
        });
    let on = prefs::row("plugin-state".into(), entry.name.clone())
        .help([entry.detail.clone()])
        .control(h_flex().children(toggle(plugins, entry, busy)))
        .build(cx);
    let actions = prefs::row("plugin-files".into(), "Installation")
        .help(dwerg_setup_ui::chooser::error(&key, cx))
        .control(h_flex().items_center().gap(px(8.)).children(update).child(remove))
        .build(cx);
    let error = state
        .error
        .as_ref()
        .map(|message| prefs::row("plugin-error".into(), "Couldn’t Update Plugin").help([message.clone()]).build(cx));
    let mut groups = vec![prefs::group(None).rows(error).rows([on]).rows(layout.filter(|_| entry.layout))];
    let mut last = prefs::group(None);
    if let Some((manifest, values)) = &entry.about {
        let typing = |key: &str| state.typing.get(&[manifest.id.clone(), key.to_owned()]).cloned();
        // Nobody asks the servers of a plugin that is off, so what they said the last time may be long over.
        let elsewhere = state.elsewhere.as_ref().filter(|_| entry.enabled == Some(true));
        let elsewhere = elsewhere.and_then(|all| all.get(&manifest.id));
        groups.extend(Page { plugins, manifest, values, elsewhere, typing: &typing, busy }.groups(cx));
        let about =
            [("plugin-uses", "Uses", values::uses(manifest)), ("plugin-credits", "Credits", manifest.credits.clone())];
        let line = |(id, label, text): (&str, &'static str, Option<String>)| {
            Some(prefs::row(id.into(), label).help([text?]).build(cx))
        };
        last = last.rows(about.into_iter().filter_map(line));
    }
    groups.push(last.rows([actions]));
    groups
}

fn row(plugins: &Entity<Plugins>, entry: &Entry, busy: bool, selected: bool, cx: &Context<View>) -> AnyElement {
    let to = Shown::Plugin(entry.id.clone(), entry.name.clone());
    let open =
        icon_button(format!("plugin-settings-{}", entry.id), Icon::symbolic("emblem-system-symbolic", Icon::Settings))
            .tooltip(format!("{} Settings", entry.name))
            .focusable()
            .on_click(cx.listener(move |view, _: &ClickEvent, window, cx| view.show(to.clone(), window, cx)));
    let detail = match (entry.layout, selected) {
        (true, true) => format!("Selected for Split · {}", entry.detail),
        (true, false) => format!("Layout · {}", entry.detail),
        _ => entry.detail.clone(),
    };
    prefs::row(format!("plugin-{}-row", entry.id), entry.name.clone())
        .help([detail])
        .control(h_flex().items_center().gap(px(8.)).children(toggle(plugins, entry, busy)).child(open))
        .build(cx)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        fs,
        hash::{BuildHasher, Hasher, RandomState},
        path::Path,
        sync::{Arc, Mutex},
    };

    fn place(root: &Path) -> Place {
        Place { root: root.into(), settings: root.with_file_name("plugin-settings"), keyring: Arc::new(|_, _| false) }
    }

    fn load(root: &Path, change: Change) -> io::Result<Plugins> {
        let Found { entries, error } = Plugins::load(&place(root), change)?;
        Ok(Plugins { entries, error, ..Plugins::default() })
    }

    #[test]
    fn an_account_is_kept_without_its_password_and_goes_with_the_plugin() -> io::Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path().join("plugins");
        let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../plugins/calendar").canonicalize()?;
        let kept = Arc::new(Mutex::new(Vec::new()));
        let keeps = kept.clone();
        let keyring: Keyring = Arc::new(move |login, password| {
            keeps.lock().unwrap().push((login.user.clone(), password.map(|password| password.to_string())));
            true
        });
        let refuses = place(&root);
        let place = Place { keyring, ..refuses.clone() };
        assert!(Plugins::load(&place, Change::Install(source))?.error.is_none());
        // One that no file has.
        let secret = format!("{:016x}", RandomState::new().build_hasher().finish());
        let add = || Change::AddAccount {
            id: "calendar".into(),
            key: "accounts".into(),
            account: Account { url: "https://dav.example.org".into(), user: "somebody".into() },
            password: Password::new(secret.clone()),
        };
        let found = Plugins::load(&refuses, add())?;
        assert!(found.error.is_some_and(|error| !error.contains(&secret)));
        assert!(!place.settings.exists(), "there is no account without a password");
        let found = Plugins::load(&place, add())?;
        let (_, values) = found.entries[0].about.as_ref().unwrap();
        assert_eq!(values["accounts"].as_array().unwrap().len(), 1);
        let file = fs::read_to_string(place.settings.join("calendar.toml"))?;
        assert!(file.contains("somebody") && !file.contains(&secret));
        Plugins::load(&place, Change::Remove("calendar".into()))?;
        assert!(!place.settings.join("calendar.toml").exists());
        let kept = kept.lock().unwrap();
        assert_eq!(*kept, [("somebody".into(), Some(secret)), ("somebody".into(), None)]);
        Ok(())
    }

    #[test]
    fn plugins_install_off_and_can_be_enabled_disabled_and_removed() -> io::Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path().join("plugins");
        let source = temp.path().join("example");
        fs::create_dir(&source)?;
        let id = "example.clock";
        fs::write(source.join("manifest.toml"), "id='example.clock'\nname='Clock'\nversion='1.2'")?;
        fs::write(source.join("main.js"), "throw new Error('Settings must never run this');")?;
        let installed = load(&root, Change::Install(source.clone()))?;
        assert!(installed.error.is_none());
        assert_eq!(installed.entries[0].name, "Clock");
        assert!(installed.entries[0].detail.contains("1.2"));
        assert_eq!(installed.entries[0].enabled, Some(false));
        let duplicate = load(&root, Change::Install(source.clone()))?;
        assert!(duplicate.error.is_some() && duplicate.entries.len() == 1);
        for on in [true, false] {
            let updated = load(&root, Change::Enable(id.into(), on))?;
            assert!(updated.error.is_none());
            assert_eq!(updated.entries[0].enabled, Some(on));
            assert_eq!(api::read(&root, id)?.enabled, on);
            assert_eq!(updated.choices("").options.len(), 1);
        }
        fs::write(source.join("manifest.toml"), "id='example.clock'\nname='Clock'\nversion='1.3'")?;
        let updated = load(&root, Change::Update(id.into(), source.clone()))?;
        assert!(updated.error.is_none());
        assert!(updated.entries[0].detail.contains("1.3"));
        assert_eq!(updated.entries[0].enabled, Some(false));
        let removed = load(&root, Change::Remove(id.into()))?;
        assert!(removed.error.is_none() && removed.entries.is_empty());
        assert!(source.join("main.js").exists());
        Ok(())
    }

    #[test]
    fn choosing_a_layout_is_separate_from_enabling_it() -> io::Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path().join("plugins");
        let source = temp.path().join("example");
        fs::create_dir(&source)?;
        let id = "example.split";
        fs::write(source.join("manifest.toml"), "id='example.split'\nname='Balanced'\nversion='1.2'\nlayout=true")?;
        fs::write(source.join("main.js"), "throw new Error('Settings must never run this');")?;
        let installed = load(&root, Change::Install(source))?;
        assert!(installed.entries[0].layout);
        assert_eq!(installed.choices("").options.len(), 1);
        let enabled = load(&root, Change::Enable(id.into(), true))?;
        assert_eq!(enabled.choices("").index, 0);
        let selected = enabled.choices(id);
        assert_eq!(selected.options, [("".into(), BUILT_IN.into()), (id.into(), "Balanced".into())]);
        assert_eq!(selected.index, 1);
        let off = load(&root, Change::Enable(id.into(), false))?;
        assert_eq!(off.choices("").options.len(), 1);
        let off = off.choices(id);
        assert_eq!(off.options[off.index].1, "Balanced (Off)");
        let gone = load(&root, Change::Remove(id.into()))?.choices(id);
        assert_eq!(gone.options[gone.index].1, "example.split (Unavailable)");
        assert_eq!(gone.options[0].0, "");
        Ok(())
    }

    #[test]
    fn a_search_for_layout_plugins_finds_both_the_setting_and_the_plugin_manager() {
        assert!(dwerg_settings::search("layout plugin").iter().any(|record| record.key == LAYOUT));
        assert!(matches("layout plugin"));
        assert!(!matches("layout"));
    }
}
