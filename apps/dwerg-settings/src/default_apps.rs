//! The menus and their selected entries come from the same read of the XDG lists.
use std::{io, path::PathBuf};

use dwerg_services::{
    apps::{App as DesktopApp, Session},
    default_apps::{DefaultApps, Places, Role},
};
use dwerg_settings::{Page, Startup, Startups};
use nd::prelude::*;

use super::{Shown, View, prefs};

#[derive(Clone)]
struct Files {
    places: Places,
    session: Session,
    startup: Option<Startups>,
}

impl Files {
    fn new(variable: impl Fn(&str) -> Option<String>) -> Self {
        Self {
            places: Places::new(&variable),
            session: Session::new(&variable),
            startup: Startups::new(|key| variable(key).map(Into::into)),
        }
    }
}

#[derive(Default)]
pub(super) struct Applications {
    files: Option<Files>,
    visible: bool,
    pub(super) busy: bool,
    pub(super) snapshot: Option<Snapshot>,
    error: Option<String>,
    more: usize,
    all_types: bool,
}

pub(super) struct Snapshot {
    roles: Vec<Menu>,
    types: Vec<Menu>,
    pub(super) startup: Vec<Startup>,
    pub(super) installed: Vec<(String, PathBuf)>,
}

struct Menu {
    target: Target,
    current: Option<String>,
    choices: Vec<(String, String)>,
    reset: bool,
}

#[derive(Clone)]
pub(super) enum Target {
    Role(Role),
    Type(String),
}

impl Target {
    fn label(&self) -> String {
        match self {
            Self::Role(role) => match role {
                Role::Web => "Web",
                Role::Mail => "Mail",
                Role::Calendar => "Calendar",
                Role::Music => "Music",
                Role::Video => "Video",
                Role::Photos => "Photos",
                Role::Text => "Text",
                Role::Files => "Files",
                Role::Terminal => "Terminal",
            }
            .into(),
            Self::Type(kind) => {
                kind.strip_prefix("x-scheme-handler/").map_or_else(|| kind.clone(), |scheme| format!("{scheme}: links"))
            }
        }
    }
}

impl Menu {
    fn new(target: Target, current: Option<&DesktopApp>, candidates: Vec<&DesktopApp>, reset: bool) -> Self {
        let choices = candidates
            .iter()
            .map(|app| {
                let duplicate = candidates.iter().any(|other| other.id != app.id && other.name == app.name);
                let name = if duplicate { format!("{} ({})", app.name, app.id) } else { app.name.clone() };
                (app.id.clone(), name)
            })
            .collect();
        Self { target, current: current.map(|app| app.id.clone()), choices, reset }
    }

    fn row(&self, busy: bool, narrow: bool, cx: &Context<View>) -> AnyElement {
        let label = self.target.label();
        let id = match &self.target {
            Target::Role(_) => format!("default-{}", label.to_lowercase()),
            Target::Type(kind) => format!("type-{kind}"),
        };
        let row = prefs::row(format!("{id}-row"), label.clone());
        if self.choices.is_empty() {
            return row.note(Some("No App Available")).dimmed(true).build(cx);
        }
        let index = self.choices.iter().position(|(id, _)| Some(id) == self.current.as_ref()).unwrap_or_default();
        let labels = self.choices.iter().map(|(_, label)| label.clone());
        let ids: Vec<_> = self.choices.iter().map(|(id, _)| id.clone()).collect();
        let target = self.target.clone();
        let disabled = busy || ids.len() == 1;
        let menu = select(id, labels).label(label).selected(index).tab_stop(!disabled).disabled(disabled).on_change(
            cx.listener(move |view, to: &SelectChanged, _, cx| {
                if let Some(id) = ids.get(to.index).filter(|_| to.index != index) {
                    view.change_app(Change::Set(target.clone(), id.clone()), cx);
                }
            }),
        );
        if narrow && matches!(self.target, Target::Type(_)) {
            row.below(menu.into_any_element())
        } else {
            row.control(menu)
        }
        .build(cx)
    }
}

pub(super) enum Change {
    Read,
    Set(Target, String),
    Reset(String),
    Add(PathBuf),
    Toggle(String, bool),
    Remove(String),
}

impl Change {
    fn apply(self, defaults: &mut DefaultApps, startup: Option<&Startups>) -> io::Result<()> {
        let entries = || startup.ok_or_else(|| io::Error::other("No configuration folder is available."));
        match self {
            Self::Read => Ok(()),
            Self::Set(Target::Role(role), id) => defaults.set(role, &id),
            Self::Set(Target::Type(kind), id) => defaults.set_type(&kind, &id),
            Self::Reset(kind) => defaults.reset_type(&kind),
            Self::Add(file) => entries()?.add_app(&file).map(drop),
            Self::Toggle(id, on) => entries()?.set_enabled(&id, on),
            Self::Remove(id) => entries()?.remove(&id),
        }
    }
}

impl Snapshot {
    fn read(files: Files, change: Change) -> (Self, Option<String>) {
        let mut defaults = DefaultApps::read(files.places, &files.session);
        let error = change.apply(&mut defaults, files.startup.as_ref()).err().map(|e| e.to_string());
        let roles = Role::ALL
            .into_iter()
            .map(|role| {
                let current = defaults.app(role);
                let mut candidates = defaults.candidates(role);
                // xdg-terminals.list can name a terminal without the TerminalEmulator category.
                if role == Role::Terminal
                    && let Some(app) = current
                    && !candidates.iter().any(|other| other.id == app.id)
                {
                    candidates.push(app);
                }
                Menu::new(Target::Role(role), current, candidates, false)
            })
            .collect();
        let types = defaults
            .types()
            .into_iter()
            .map(|kind| {
                Menu::new(
                    Target::Type(kind.into()),
                    defaults.app_of_type(kind),
                    defaults.candidates_of_type(kind),
                    defaults.chosen(kind),
                )
            })
            .collect();
        let mut startup = files.startup.map(|entries| entries.all()).unwrap_or_default();
        startup.sort_by_cached_key(|entry| entry.name.to_lowercase());
        let mut installed: Vec<_> = defaults
            .installed()
            .filter(|app| app.shown && !app.exec.is_empty())
            .filter(|app| {
                !startup.iter().any(|entry| Some(entry.id.as_str()) == app.file.file_stem().and_then(|id| id.to_str()))
            })
            .map(|app| (app.name.clone(), app.file.clone()))
            .collect();
        installed.sort_by_cached_key(|(name, _)| name.to_lowercase());
        (Self { roles, types, startup, installed }, error)
    }
}

impl View {
    /// Selects the XDG configuration and application folders without changing the process environment.
    pub fn use_app_files(&mut self, variable: impl Fn(&str) -> Option<String>, cx: &mut Context<Self>) {
        self.applications = Applications { files: Some(Files::new(variable)), ..Default::default() };
        cx.notify();
    }

    pub(super) fn visit_apps(&mut self, visible: bool, cx: &mut Context<Self>) {
        if !matches!(self.shown, Shown::App(_)) {
            self.applications.all_types = false;
        }
        let here = visible && self.shown.page() == Some(Page::Apps.id());
        if here != self.applications.visible {
            self.applications.visible = here;
            if here {
                self.change_app(Change::Read, cx);
            }
        }
    }

    pub(super) fn change_app(&mut self, change: Change, cx: &mut Context<Self>) {
        if self.applications.busy {
            return;
        }
        self.applications.busy = true;
        self.applications.error = None;
        let adding = matches!(change, Change::Add(_));
        let files = self.applications.files.clone().unwrap_or_else(|| Files::new(|name| std::env::var(name).ok()));
        let weak = cx.weak_entity();
        nd::system::spawn(async move { Snapshot::read(files, change) }, move |(snapshot, error), cx| {
            let _ = weak.update(cx, |view, cx| {
                view.applications.busy = false;
                view.applications.snapshot = Some(snapshot);
                if adding && error.is_none() && view.shown == Shown::AddStartup {
                    view.shown = Shown::Startup;
                }
                view.applications.error = error;
                cx.notify();
            });
        });
        cx.notify();
    }

    pub(super) fn app_message(&self, cx: &App) -> Vec<prefs::Group> {
        let row = if let Some(error) = &self.applications.error {
            prefs::row("app-file-error".into(), "Couldn’t Save Changes").help([error.clone()])
        } else if self.applications.snapshot.is_none() {
            prefs::row("reading-apps".into(), "Loading Apps…").dimmed(true)
        } else {
            return Vec::new();
        };
        vec![prefs::group(None).rows([row.build(cx)])]
    }

    pub(super) fn default_apps(&self, cx: &Context<Self>) -> Vec<prefs::Group> {
        let mut groups = self.app_message(cx);
        let Some(snapshot) = &self.applications.snapshot else { return groups };
        let rows = snapshot.roles.iter().map(|menu| menu.row(self.applications.busy, self.is_narrow, cx));
        let open = icon_button("other-types", Icon::ChevronRight)
            .tooltip("Other File Types")
            .focusable()
            .on_click(cx.listener(|view, _: &ClickEvent, window, cx| view.show(Shown::FileTypes, window, cx)));
        let weak = cx.weak_entity();
        let types = prefs::row("other-types-row".into(), "Other File Types…")
            .control(open)
            .on_press(move |window, cx| {
                let _ = weak.update(cx, |view, cx| view.show(Shown::FileTypes, window, cx));
            })
            .build(cx);
        groups.push(prefs::group(None).rows(rows).rows([types]));
        groups
    }

    pub(super) fn file_types(&self, cx: &Context<Self>) -> Vec<prefs::Group> {
        let mut groups = self.app_message(cx);
        let Some(snapshot) = &self.applications.snapshot else { return groups };
        let query = self.filter_apps.read(cx).text().to_lowercase();
        let field = search_field("filter-types", &self.filter_apps)
            .label("Search File Types and Links")
            .placeholder("Search File Types and Links");
        let filtered = snapshot.types.iter().filter(|menu| {
            let Target::Type(kind) = &menu.target else { return false };
            let terms = format!("{kind} {}", menu.target.label()).to_lowercase();
            query.split_whitespace().all(|word| terms.contains(word))
        });
        let count = 40 + self.applications.more;
        let mut rows: Vec<_> =
            filtered.take(count + 1).map(|menu| menu.row(self.applications.busy, self.is_narrow, cx)).collect();
        if rows.len() > count {
            rows.pop();
            let more =
                button("more-types", "Show More").focusable().on_click(cx.listener(|view, _: &ClickEvent, _, cx| {
                    view.applications.more += 40;
                    cx.notify();
                }));
            rows.push(h_flex().justify_center().py(px(10.)).child(more).into_any_element());
        }
        if rows.is_empty() {
            rows.push(prefs::row("no-types".into(), "No File Types Found").dimmed(true).build(cx));
        }
        groups.push(prefs::group(None).above(field.into_any_element()).rows(rows));
        groups
    }

    pub(super) fn defaults_for(&self, app: &str, cx: &Context<Self>) -> Vec<prefs::Group> {
        let mut groups = self.app_message(cx);
        let Some(snapshot) = &self.applications.snapshot else { return groups };
        let types = snapshot.types.iter().filter(|menu| menu.current.as_deref() == Some(app));
        let count = types.clone().count();
        let limit = if self.applications.all_types { count } else { 4 };
        let rows = types.take(limit).filter_map(|menu| {
            let Target::Type(kind) = &menu.target else { return None };
            let mut row = prefs::row(format!("default-{kind}-row"), menu.target.label());
            if menu.reset {
                let key = kind.clone();
                let reset = button(format!("reset-{kind}"), "Reset")
                    .tab_stop(!self.applications.busy)
                    .disabled(self.applications.busy)
                    .on_click(
                        cx.listener(move |view, _: &ClickEvent, _, cx| view.change_app(Change::Reset(key.clone()), cx)),
                    );
                row = row.control(reset);
            }
            Some(row.build(cx))
        });
        let toggle = (count > 4).then(|| {
            let label = if self.applications.all_types { "Show Less".into() } else { format!("Show All {count}") };
            button("all-app-types", label)
                .focusable()
                .on_click(cx.listener(|view, _: &ClickEvent, _, cx| {
                    view.applications.all_types = !view.applications.all_types;
                    cx.notify();
                }))
                .into_any_element()
        });
        groups.push(prefs::group(Some("Default For".into())).beside(toggle).rows(rows));
        groups
    }
}
