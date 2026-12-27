//! Local shell plugins. Only the worker touches their files, and it keeps no JavaScript in the view.

use std::{
    io,
    path::{Path, PathBuf},
};

use dwerg_plugin_api as api;
use nd::prelude::*;

use crate::prefs;

pub(crate) fn matches(text: &str) -> bool {
    let words = "plugins extensions add-ons dwerg install";
    text.to_lowercase().split_whitespace().all(|part| words.split_whitespace().any(|word| word.starts_with(part)))
}

struct Entry {
    id: String,
    name: String,
    detail: String,
    enabled: Option<bool>,
}

enum Change {
    Read,
    Install(PathBuf),
    Enable(String, bool),
    Remove(String),
}

impl Change {
    fn apply(self, root: &Path) -> io::Result<()> {
        match self {
            Self::Read => Ok(()),
            Self::Install(source) => api::install(root, &source).map(|_| ()),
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
    entries: Vec<Entry>,
    error: Option<String>,
    busy: bool,
}

impl Plugins {
    fn load(root: &Path, change: Change) -> io::Result<Self> {
        let error = change.apply(root).err().map(explain);
        let mut entries = Vec::new();
        for id in api::list(root)? {
            let entry = match api::read(root, &id) {
                Ok(plugin) => Entry {
                    detail: format!("Version {} · {id}", plugin.manifest.version),
                    id,
                    name: plugin.manifest.name,
                    enabled: Some(plugin.enabled),
                },
                Err(error) => Entry { name: id.clone(), id, detail: explain(error), enabled: None },
            };
            entries.push(entry);
        }
        Ok(Self { entries, error, busy: false })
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
        nd::system::spawn(async move { Self::load(&api::root()?, change) }, move |result, cx| {
            let _ = this.update(cx, |this, cx| {
                *this = result.unwrap_or_else(|error| Self { error: Some(explain(error)), ..Self::default() });
                cx.notify();
            });
        });
    }
}

pub(crate) fn groups(plugins: &Entity<Plugins>, cx: &App) -> Vec<prefs::Group> {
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
        .help(["Choose a folder containing manifest.toml and main.js. New plugins start turned off.".into()])
        .control(choose)
        .build(cx);
    let mut groups = vec![prefs::group(None).rows([install])];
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
    groups.push(installed.rows(state.entries.iter().map(|entry| row(plugins, entry, state.busy, cx))));
    groups
}

fn row(plugins: &Entity<Plugins>, entry: &Entry, busy: bool, cx: &App) -> AnyElement {
    let toggle = entry.enabled.map(|enabled| {
        let (list, id) = (plugins.clone(), entry.id.clone());
        switch(format!("enable-plugin-{id}")).label(entry.name.clone()).checked(enabled).disabled(busy).on_toggle(
            move |to: &Toggled, _, cx| list.update(cx, |list, cx| list.run(Change::Enable(id.clone(), to.checked), cx)),
        )
    });
    let (list, id, name) = (plugins.clone(), entry.id.clone(), entry.name.clone());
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
    prefs::row(format!("plugin-{}-row", entry.id), entry.name.clone())
        .help([entry.detail.clone()])
        .control(h_flex().items_center().gap(px(8.)).children(toggle).child(remove))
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
        }
        let removed = Plugins::load(&root, Change::Remove(id.into()))?;
        assert!(removed.error.is_none() && removed.entries.is_empty());
        assert!(source.join("main.js").exists());
        Ok(())
    }
}
