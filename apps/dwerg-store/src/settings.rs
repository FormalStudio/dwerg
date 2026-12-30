use std::path::{Component, Path};
use std::thread;

use dwerg_store::{EngineKind, Preferences as Options, Store, StoreEngine, StoreList};
use nd::{native::Role, prelude::*};

use crate::{News, Notice, Page, View};

pub(crate) struct Settings {
    pub(crate) available: bool,
    pub(crate) draft: Options,
    pub(crate) saving: bool,
    pub(crate) creating: bool,
    error: Option<String>,
    pub(crate) exists: Option<bool>,
    created: bool,
}

impl Settings {
    pub(crate) fn new(store: &Store) -> Self {
        Self {
            available: store.has_spec(),
            draft: store.preferences(),
            saving: false,
            creating: false,
            error: None,
            exists: None,
            created: false,
        }
    }

    pub(crate) fn busy(&self) -> bool {
        self.saving || self.creating
    }

    fn file(&self) -> &str {
        self.draft.spec_file.as_deref().unwrap_or("apps.star")
    }

    pub(crate) fn checked(&mut self, file: String, result: Result<bool, dwerg_store::Error>) {
        if self.file() != file || self.busy() {
            return;
        }
        match result {
            Ok(exists) => self.exists = Some(exists),
            Err(error) => self.error = Some(format!("Couldn’t check {file}. {error}")),
        }
    }

    pub(crate) fn created(&mut self, result: Result<(), dwerg_store::Error>) {
        self.creating = false;
        match result {
            Ok(()) => {
                self.exists = Some(true);
                self.created = true;
                self.error = None;
            }
            Err(error) => self.error = Some(format!("Couldn’t create {}. {error}", self.file())),
        }
    }

    fn file_error(&self) -> Option<&'static str> {
        let file = self.draft.spec_file.as_deref()?;
        if file.starts_with('-')
            || !file.ends_with(".star")
            || file.contains("//")
            || !file.chars().all(|c| c.is_ascii_alphanumeric() || "._-/".contains(c))
            || !Path::new(file).components().all(|c| matches!(c, Component::Normal(_)))
        {
            Some("Choose a .star file inside the spec folder, such as hosts/laptop/apps.star.")
        } else {
            None
        }
    }
}

impl View {
    pub(crate) fn check_file(&mut self) {
        self.page_request += 1;
        let request = self.page_request;
        let s = &mut self.settings;
        s.exists = None;
        s.created = false;
        s.error = None;
        if (!s.available && self.store.engine() != EngineKind::FormalSpec)
            || s.draft.engine == StoreEngine::Direct
            || s.file_error().is_some()
        {
            return;
        }
        let (file, store, send) = (s.file().to_owned(), self.store.clone(), self.send.clone());
        thread::spawn(move || {
            let result = store.spec_file_exists(&file);
            let _ = send.send_blocking(News::File(request, file, result));
        });
    }

    fn create_file(&mut self, cx: &mut Context<Self>) {
        let s = &mut self.settings;
        if s.exists != Some(false) || s.busy() || s.file_error().is_some() || self.running.is_some() {
            return;
        }
        let (file, store, send) = (s.file().to_owned(), self.store.clone(), self.send.clone());
        self.page_request += 1;
        let request = self.page_request;
        s.creating = true;
        s.error = None;
        thread::spawn(move || {
            let _ = send.send_blocking(News::Created(request, store.init_spec_file(&file)));
        });
        cx.notify();
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        if self.running.is_some() || self.settings.busy() {
            return;
        }
        let (store, send) = (self.store.clone(), self.send.clone());
        let prefs = self.settings.draft.clone();
        self.page_request += 1;
        let request = self.page_request;
        self.settings.saving = true;
        self.settings.error = None;
        thread::spawn(move || {
            let _ = send.send_blocking(News::Saved(request, store.save(prefs)));
        });
        cx.notify();
    }

    pub(crate) fn saved(&mut self, request: u64, result: Result<(), dwerg_store::Error>, cx: &mut Context<Self>) {
        self.settings.saving = false;
        match result {
            Ok(()) => {
                self.dismiss();
                self.search();
                if request == self.page_request {
                    self.back(cx);
                    return;
                }
            }
            Err(error) if self.page == Page::Settings => {
                self.settings.error = Some(format!("Couldn’t save settings. {error}"));
            }
            Err(error) => {
                self.dismiss();
                self.notice = Some(Notice::new("Couldn’t save settings.", error.to_string()));
            }
        }
        self.check_actions();
    }

    pub(crate) fn preferences(&self, cx: &Context<Self>) -> AnyElement {
        let settings = &self.settings;
        let prefs = &settings.draft;
        let can_choose = settings.available || self.store.engine() == EngineKind::FormalSpec;
        let disabled = self.running.is_some() || settings.busy() || !can_choose;
        let enabled = can_choose && prefs.engine != StoreEngine::Direct;
        let enable =
            switch("formal").label("Use FormalSpec").checked(enabled).tab_stop(!disabled).disabled(disabled).on_toggle(
                cx.listener(|this, e: &Toggled, _, cx| {
                    this.settings.draft.engine = if e.checked { StoreEngine::FormalSpec } else { StoreEngine::Direct };
                    this.check_file();
                    cx.notify();
                }),
            );
        let mut group = form_section().title("Installation").child(form_row("Use FormalSpec").child(enable));
        let invalid = settings.file_error().filter(|_| enabled);
        if enabled {
            let scope = select("scope", ["Automatic", "This machine", "This user"])
                .selected(match prefs.spec_list {
                    StoreList::Automatic => 0,
                    StoreList::Machine => 1,
                    StoreList::User => 2,
                })
                .label("Add apps for")
                .tab_stop(!disabled)
                .disabled(disabled)
                .on_change(cx.listener(|this, e: &SelectChanged, _, cx| {
                    this.settings.draft.spec_list = match e.index {
                        1 => StoreList::Machine,
                        2 => StoreList::User,
                        _ => StoreList::Automatic,
                    };
                    cx.notify();
                }));
            let file = text_field("file")
                .label("Spec file")
                .placeholder("apps.star")
                .text(prefs.spec_file.clone().unwrap_or_default())
                .tab_stop(!disabled)
                .disabled(disabled)
                .w_full()
                .on_change(cx.listener(|this, e: &TextChanged, _, cx| {
                    this.settings.draft.spec_file = (!e.text.is_empty()).then(|| e.text.to_string());
                    this.check_file();
                    cx.notify();
                }));
            group =
                group.child(form_row("Add apps for").child(scope)).child(
                    div().w_full().px(px(12.)).py(px(10.)).child(
                        form_field("Spec file").help("Relative to the spec folder.").error(invalid).control(file),
                    ),
                );
        } else {
            let hint = if settings.available {
                "Apps install directly without changing your spec."
            } else {
                "Set up a spec on this machine to use FormalSpec."
            };
            group = group.footer(hint);
        }
        let mut content = v_flex().gap(px(12.)).w_full().child(form().child(group));
        if let Some(error) = &settings.error {
            content = content.child(div().role(Role::Status, error.clone()).child(label(error.clone()).wraps()));
        }
        if can_choose {
            let can_save = !disabled
                && invalid.is_none()
                && (!enabled || settings.exists == Some(true))
                && *prefs != self.store.preferences();
            if enabled && settings.exists == Some(false) {
                let create = button("create", "Create file")
                    .tab_stop(!disabled)
                    .disabled(disabled)
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.create_file(cx)));
                content = content.child(
                    v_flex()
                        .gap(px(8.))
                        .px(px(12.))
                        .child(
                            label(format!(
                                "{} doesn’t exist. FormalSpec can create it and its module.",
                                settings.file()
                            ))
                            .wraps(),
                        )
                        .child(h_flex().child(create)),
                );
            }
            if enabled && settings.created {
                content = content.child(
                    div().px(px(12.)).child(
                        label(format!("Commit {} and its module, then load the module in your spec.", settings.file()))
                            .wraps(),
                    ),
                );
            }
            let save = button("save", if settings.busy() { "Saving…" } else { "Save settings" })
                .accent()
                .tab_stop(can_save)
                .disabled(!can_save)
                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.save(cx)));
            content = content.child(h_flex().px(px(12.)).justify_end().child(save));
        }
        clamp().child(content).into_any_element()
    }
}
