//! Local shell plugins. Only the worker touches their files, and it keeps no JavaScript in the view.

use std::{
    io,
    path::{Path, PathBuf},
};

use dwerg_plugin_api as api;
use dwerg_settings::Record;
use nd::prelude::*;
use toml::Value;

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
}

enum Change {
    Read,
    Install(PathBuf),
    Update(String, PathBuf),
    Enable(String, bool),
    Remove(String),
}

impl Change {
    fn apply(self, root: &Path) -> io::Result<()> {
        match self {
            Self::Read => Ok(()),
            Self::Install(source) => api::install(root, &source).map(|_| ()),
            Self::Update(id, source) => api::update(root, &id, &source).map(|_| ()),
            Self::Enable(id, on) => api::set_enabled(root, &id, on),
            Self::Remove(id) => api::remove(root, &id),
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
    entries: Vec<Entry>,
    error: Option<String>,
    busy: bool,
}

impl Plugins {
    pub(crate) fn at(root: PathBuf) -> Self {
        Self { root: Some(root), ..Self::default() }
    }

    pub(crate) fn contains(&self, query: &str) -> bool {
        self.entries.iter().any(|entry| {
            let words = format!("{} {} plugin", entry.name, entry.id).to_lowercase();
            query.to_lowercase().split_whitespace().all(|word| words.contains(word))
        })
    }

    fn load(root: &Path, change: Change) -> io::Result<Self> {
        let error = change.apply(root).err().map(explain);
        let mut entries = Vec::new();
        for id in api::list(root)? {
            let entry = match api::read(root, &id) {
                Ok(plugin) => Entry {
                    detail: format!("Version {}", plugin.manifest.version),
                    id,
                    name: plugin.manifest.name,
                    enabled: Some(plugin.enabled),
                    layout: plugin.manifest.layout,
                },
                Err(error) => Entry { name: id.clone(), id, detail: explain(error), enabled: None, layout: false },
            };
            entries.push(entry);
        }
        Ok(Self { entries, error, busy: false, root: Some(root.into()) })
    }

    pub(crate) fn refresh(&mut self, cx: &mut Context<Self>) {
        self.run(Change::Read, cx);
    }

    fn run(&mut self, change: Change, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.busy = true;
        self.error = None;
        cx.notify();
        let this = cx.weak_entity();
        let root = self.root.clone().map_or_else(api::root, Ok);
        nd::system::spawn(async move { Self::load(&root?, change) }, move |result, cx| {
            let _ = this.update(cx, |this, cx| {
                *this = result.unwrap_or_else(|error| Self {
                    error: Some(explain(error)),
                    root: this.root.clone(),
                    ..Self::default()
                });
                cx.notify();
            });
        });
    }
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
    let choose =
        button("install-plugin", "Choose Folder…").disabled(state.busy).on_click(move |_: &ClickEvent, window, cx| {
            let list = list.clone();
            let dialog = OpenDialog::directory().title("Choose a Plugin Folder").prompt("Install");
            window.open_dialog(cx, dialog, move |paths, cx| {
                if let Some(path) = paths.and_then(|paths| paths.into_iter().next()) {
                    list.update(cx, |list, cx| list.run(Change::Install(path), cx));
                }
            });
        });
    let install = prefs::row("install-plugin-row".into(), "Install a Plugin")
        .help(["New plugins start turned off.".into()])
        .control(choose)
        .build(cx);
    let mut groups = vec![prefs::group(None).rows([install]).rows(layout)];
    if let Some(error) = &state.error {
        let row = prefs::row("plugin-error".into(), "Couldn’t Update Plugins").help([error.clone()]).build(cx);
        groups.push(prefs::group(None).rows([row]));
    }
    let list = plugins.clone();
    let refresh = icon_button("refresh-plugins", Icon::RotateCw)
        .tooltip("Refresh Plugins")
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
    groups
}

fn toggle(plugins: &Entity<Plugins>, entry: &Entry, busy: bool) -> Option<Switch> {
    entry.enabled.map(|enabled| {
        let (list, id) = (plugins.clone(), entry.id.clone());
        switch(format!("enable-plugin-{id}")).label(entry.name.clone()).checked(enabled).disabled(busy).on_toggle(
            move |to: &Toggled, _, cx| list.update(cx, |list, cx| list.run(Change::Enable(id.clone(), to.checked), cx)),
        )
    })
}

pub(crate) fn details(plugins: &Entity<Plugins>, id: &str, layout: Option<AnyElement>, cx: &App) -> Vec<prefs::Group> {
    let state = plugins.read(cx);
    let Some(entry) = state.entries.iter().find(|entry| entry.id == id) else {
        return vec![prefs::group(None).rows([prefs::row("removed-plugin".into(), "Plugin Removed").build(cx)])];
    };
    let busy = state.busy;
    let (list, id, name) = (plugins.clone(), entry.id.clone(), entry.name.clone());
    let update = entry.enabled.map(|_| {
        let (list, id) = (list.clone(), id.clone());
        let title = format!("Update {} from Folder", entry.name);
        button(format!("update-plugin-{id}"), "Update…").disabled(busy).on_click(move |_: &ClickEvent, window, cx| {
            let (list, id) = (list.clone(), id.clone());
            let dialog = OpenDialog::directory().title(title.clone()).prompt("Replace Installed Copy");
            window.open_dialog(cx, dialog, move |paths, cx| {
                if let Some(path) = paths.and_then(|paths| paths.into_iter().next()) {
                    list.update(cx, |list, cx| list.run(Change::Update(id, path), cx));
                }
            });
        })
    });
    let remove = icon_button(format!("remove-plugin-{id}"), Icon::Trash)
        .tooltip(format!("Remove {name}"))
        .disabled(busy)
        .on_click(move |_: &ClickEvent, window, cx| {
            let (list, id) = (list.clone(), id.clone());
            let body = format!("This removes the installed copy of {id}. The original folder stays where it is.");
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
        .control(h_flex().items_center().gap(px(8.)).children(update).child(remove))
        .build(cx);
    let error = state
        .error
        .as_ref()
        .map(|message| prefs::row("plugin-error".into(), "Couldn’t Update Plugin").help([message.clone()]).build(cx));
    vec![
        prefs::group(None).rows(error).rows([on]).rows(layout.filter(|_| entry.layout)),
        prefs::group(None).rows([actions]),
    ]
}

fn row(plugins: &Entity<Plugins>, entry: &Entry, busy: bool, selected: bool, cx: &Context<View>) -> AnyElement {
    let to = Shown::Plugin(entry.id.clone(), entry.name.clone());
    let open =
        icon_button(format!("plugin-settings-{}", entry.id), Icon::symbolic("emblem-system-symbolic", Icon::Settings))
            .tooltip(format!("{} Settings", entry.name))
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
    use std::fs;

    #[test]
    fn plugins_install_off_and_can_be_enabled_disabled_and_removed() -> io::Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path().join("plugins");
        let source = temp.path().join("example");
        fs::create_dir(&source)?;
        let id = "example.clock";
        fs::write(source.join("manifest.toml"), "id='example.clock'\nname='Clock'\nversion='1.2'")?;
        fs::write(source.join("main.js"), "throw new Error('Settings must never run this');")?;
        let installed = Plugins::load(&root, Change::Install(source.clone()))?;
        assert!(installed.error.is_none());
        assert_eq!(installed.entries[0].name, "Clock");
        assert!(installed.entries[0].detail.contains("1.2"));
        assert_eq!(installed.entries[0].enabled, Some(false));
        let duplicate = Plugins::load(&root, Change::Install(source.clone()))?;
        assert!(duplicate.error.is_some() && duplicate.entries.len() == 1);
        for on in [true, false] {
            let updated = Plugins::load(&root, Change::Enable(id.into(), on))?;
            assert!(updated.error.is_none());
            assert_eq!(updated.entries[0].enabled, Some(on));
            assert_eq!(api::read(&root, id)?.enabled, on);
            assert_eq!(updated.choices("").options.len(), 1);
        }
        fs::write(source.join("manifest.toml"), "id='example.clock'\nname='Clock'\nversion='1.3'")?;
        let updated = Plugins::load(&root, Change::Update(id.into(), source.clone()))?;
        assert!(updated.error.is_none());
        assert!(updated.entries[0].detail.contains("1.3"));
        assert_eq!(updated.entries[0].enabled, Some(false));
        let removed = Plugins::load(&root, Change::Remove(id.into()))?;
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
        let installed = Plugins::load(&root, Change::Install(source))?;
        assert!(installed.entries[0].layout);
        assert_eq!(installed.choices("").options.len(), 1);
        let enabled = Plugins::load(&root, Change::Enable(id.into(), true))?;
        assert_eq!(enabled.choices("").index, 0);
        let selected = enabled.choices(id);
        assert_eq!(selected.options, [("".into(), BUILT_IN.into()), (id.into(), "Balanced".into())]);
        assert_eq!(selected.index, 1);
        let off = Plugins::load(&root, Change::Enable(id.into(), false))?;
        assert_eq!(off.choices("").options.len(), 1);
        let off = off.choices(id);
        assert_eq!(off.options[off.index].1, "Balanced (Off)");
        let gone = Plugins::load(&root, Change::Remove(id.into()))?.choices(id);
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
