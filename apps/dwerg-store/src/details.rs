use dwerg_store::{App as Entry, EngineKind, Error, Offer, OfferId, Reach, Removal, SourceId, StoreList, Update};
use nd::prelude::*;

use crate::{Change, View, layout::*, transaction::Notice};

fn size_of(bytes: u64) -> String {
    if bytes >= 1_000_000_000 {
        format!("{:.1} GB", bytes as f64 / 1e9)
    } else if bytes >= 1_000_000 {
        format!("{:.1} MB", bytes as f64 / 1e6)
    } else {
        format!("{} kB", bytes.div_ceil(1000))
    }
}

fn source(offer: &Offer) -> String {
    let mut name = offer.source_name.clone();
    if let Some(installation) = offer.installation {
        name.push_str(match installation {
            Reach::User => " (user)",
            Reach::Machine => " (system)",
        });
    }
    if let Some(repo) = &offer.repository {
        name.push_str(&format!(" / {repo}"));
    }
    if let Some(version) = &offer.version {
        name.push_str(&format!("  ·  {version}"));
    }
    name
}

fn facts(app: &Entry, offer: &Offer, cx: &App) -> Div {
    let mut group = h_flex().flex_wrap().gap(px(24.)).w_full();
    for (name, value) in [
        ("Developer", app.developer.clone()),
        ("Licence", app.license.clone()),
        ("Download", offer.download_size.map(size_of)),
        ("On disk", offer.installed_size.map(size_of)),
        ("Age rating", app.age.map(|age| format!("{age}+"))),
        ("AUR votes", offer.aur.as_ref().map(|a| a.votes.to_string())),
    ] {
        if let Some(value) = value {
            group = group.child(v_flex().gap(px(4.)).child(note(name, cx)).child(text(value)));
        }
    }
    group
}

impl View {
    fn refusal_reason(&self, error: &Error) -> String {
        let mut why = match error {
            Error::NotFound(_) => "This version isn’t available from this source.".into(),
            _ => crate::transaction::reason(error),
        };
        if !why.ends_with(['.', '!', '?']) {
            why.push('.');
        }
        if self.page != crate::Page::Updates && self.store.engine() == EngineKind::FormalSpec {
            why.push_str(" Your spec stays unchanged.");
        }
        why
    }

    fn plan(&self, offer: &Offer) -> String {
        if let Some(here) = &offer.installed {
            let scope = match here.reach {
                Reach::Machine => "on this machine",
                Reach::User => "for this user",
            };
            return match &here.version {
                Some(version) => format!("Version {version} is installed {scope}."),
                None => format!("Installed {scope}."),
            };
        }
        if self.recorded.contains(&offer.id) {
            return "Saved in the spec. Waiting for installation.".into();
        }
        if self.checking {
            return "Checking availability…".into();
        }
        if let Some(error) = self.refused.get(&offer.id) {
            return self.refusal_reason(error);
        }
        let Some(scope) = self.scopes.get(&offer.id) else {
            return "Checking availability…".into();
        };
        let reach = match scope.reach {
            Reach::User => "for this user",
            Reach::Machine => "for everyone on this machine",
        };
        let effect = match offer.id.source {
            SourceId::Flatpak(_) => format!("Installs a Flatpak {reach}."),
            SourceId::Distro => format!("Installs {reach}."),
            SourceId::Aur => format!("Builds as this user, then installs {reach}."),
        };
        let Some(entry) = &scope.entry else { return effect };
        let list = if entry.list == StoreList::User { "user" } else { "machine" };
        format!(
            "{effect} FormalSpec commits the change to the {list} list {} in {}, applies it and pushes it.",
            entry.key, entry.file
        )
    }

    fn actions(&self, app: &Entry, offer: &Offer, cx: &Context<Self>) -> Div {
        let mut line = h_flex().flex_wrap().gap(px(12.)).items_center();
        if app.offers.len() == 1 {
            line = line.child(text(source(offer)));
        } else {
            let choices = select("source", app.offers.iter().map(source))
                .tab_stop(!self.checking_removal)
                .disabled(self.checking_removal)
                .label("Source")
                .selected(app.offers.iter().position(|o| o.id == offer.id).unwrap_or_default())
                .on_change(cx.listener(|this, event: &SelectChanged, _, cx| {
                    this.source = this.current().and_then(|app| app.offers.get(event.index)).map(|o| o.id.clone());
                    cx.notify();
                }));
            line = line.child(choices);
        }
        let busy = self.running.is_some() || self.loading || self.checking_removal || self.settings.saving;
        let name = app.name.clone();
        let target = offer.clone();
        if offer.installed.is_none() && self.recorded.contains(&offer.id) {
            line = line.child(self.refresh_button(cx));
        } else if offer.installed.is_none() {
            let busy = busy || self.checking || !self.scopes.contains_key(&offer.id);
            let caption = if offer.id.source == SourceId::Aur { "Review PKGBUILD" } else { "Install" };
            line = line.child(button("install", caption).accent().tab_stop(!busy).disabled(busy).on_click(
                cx.listener(move |this, _: &ClickEvent, _, cx| {
                    if !busy {
                        this.begin(Change::Install(name.clone(), target.clone()), cx);
                    }
                }),
            ));
        } else {
            line = line.child(
                button("remove", if self.checking_removal { "Checking…" } else { "Remove…" })
                    .tab_stop(!busy)
                    .disabled(busy)
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.request_removal(name.clone(), target.clone(), cx);
                    })),
            );
            if offer.has_update() {
                line = line.child(
                    button("see-updates", "View updates")
                        .focusable()
                        .accent()
                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.show(crate::Page::Updates, cx))),
                );
            }
        }
        let actions = v_flex().gap(px(10.)).child(line).child(note(self.plan(offer), cx));
        if matches!(self.refused.get(&offer.id), Some(Error::Spec(_) | Error::Failed { .. } | Error::TimedOut(_))) {
            actions.child(h_flex().child(self.refresh_button(cx)))
        } else {
            actions
        }
    }

    pub(crate) fn request_removal(&mut self, name: String, offer: Offer, cx: &mut Context<Self>) {
        if self.checking_removal || self.loading || self.running.is_some() || self.settings.saving {
            return;
        }
        if self.store.engine() == EngineKind::Direct {
            self.removal_route(name, offer, Ok(Removal::Direct));
        } else {
            self.checking_removal = true;
            self.page_request += 1;
            let request = self.page_request;
            let (store, send) = (self.store.clone(), self.send.clone());
            std::thread::spawn(move || {
                let route = store.removal(&offer);
                let _ = send.send_blocking(crate::News::Removal(request, name, Box::new(offer), route));
            });
        }
        cx.notify();
    }

    pub(crate) fn removal_route(&mut self, name: String, offer: Offer, route: Result<Removal, Error>) {
        self.checking_removal = false;
        let body = match route {
            Ok(Removal::Direct) if self.store.engine() == EngineKind::Direct => {
                match offer.installed.as_ref().map(|i| i.reach) {
                    Some(Reach::User) => format!("Remove the {} copy for this user.", offer.source_name),
                    _ => format!("Remove the {} copy for everyone on this machine.", offer.source_name),
                }
            }
            Ok(Removal::FormalSpec) => "FormalSpec commits the removal to the spec, applies it and pushes it.".into(),
            Ok(Removal::Declared(file)) => {
                self.dismiss();
                self.notice = Some(Notice::new(
                    format!("Can’t remove {name}."),
                    format!("Edit {file}, where the app is declared. Your spec stays unchanged."),
                ));
                return;
            }
            Ok(Removal::Direct | Removal::Unmanaged) => {
                self.dismiss();
                self.notice = Some(Notice::new(
                    format!("Can’t remove {name}."),
                    "It isn’t in your apps list. Your spec stays unchanged.",
                ));
                return;
            }
            Err(error) => {
                self.dismiss();
                self.notice = Some(Notice::new(format!("Couldn’t check {name}."), crate::transaction::reason(&error)));
                self.failure = Some((Change::Remove(name, offer), error));
                return;
            }
        };
        self.confirmation = Some((name, offer, body));
    }

    pub(crate) fn confirm_removal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((name, offer, body)) = self.confirmation.take() else { return };
        let view = cx.entity();
        window.confirm(cx, format!("Remove {name}?"), Some(body.into()), "Remove", move |yes, cx| {
            cx.defer(move |cx| {
                view.update(cx, |v, cx| {
                    if yes {
                        v.begin(Change::Remove(name, offer), cx);
                    } else {
                        v.focus = Some("remove");
                        cx.notify();
                    }
                })
            });
        });
    }

    pub(crate) fn details(&self, app: &Entry, layout: Layout, cx: &Context<Self>) -> AnyElement {
        let mut page = v_flex().gap(px(24.)).w_full().child(identity(app, true, cx).w_full());
        let chosen = self
            .source
            .as_ref()
            .and_then(|id| app.offers.iter().find(|o| &o.id == id))
            .or_else(|| app.offers.iter().find(|o| o.installed.is_some() || self.recorded.contains(&o.id)))
            .or_else(|| app.offers.first());
        if let Some(offer) = chosen {
            page = page.child(self.actions(app, offer, cx)).child(facts(app, offer, cx));
        }
        if let Some(shot) = app.screenshots.get(self.picture)
            && let Some(view) = picture(shot, &app.name, layout.width - 24., if layout.narrow { 190. } else { 320. })
        {
            let mut gallery = surface_box(cx).p(px(12.)).gap(px(10.)).items_center().child(view);
            let count = app.screenshots.len();
            if count > 1 {
                let previous = icon_button("previous", Icon::ChevronLeft)
                    .focusable()
                    .tooltip("Previous picture")
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.picture = (this.picture + count - 1) % count;
                        cx.notify();
                    }));
                let next = icon_button("next", Icon::ChevronRight).focusable().tooltip("Next picture").on_click(
                    cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.picture = (this.picture + 1) % count;
                        cx.notify();
                    }),
                );
                gallery = gallery.child(
                    h_flex()
                        .gap(px(12.))
                        .justify_center()
                        .items_center()
                        .child(previous)
                        .child(text(format!("{} of {count}", self.picture + 1)).tabular_nums())
                        .child(next),
                );
            }
            page = page.child(gallery);
        }
        if !app.description.is_empty() {
            page = page.child(section("About").child(paragraphs(&app.description)));
        }
        if !app.releases.is_empty() {
            let mut releases = section("Releases");
            for release in &app.releases {
                releases = releases
                    .child(text(release.version.clone()).font_weight(FontWeight::SEMIBOLD))
                    .child(paragraphs(&release.notes));
            }
            page = page.child(releases);
        }
        page.into_any_element()
    }

    pub(crate) fn updates(&self, cx: &Context<Self>) -> AnyElement {
        let updates = dwerg_store::updates(&self.catalog);
        if self.loading {
            return status_page("Checking for updates…").icon(Icon::Clock).into_any_element();
        }
        if updates.is_empty() && !self.catalog.failed.is_empty() {
            return status_page("Couldn’t check every source").icon(Icon::Globe).into_any_element();
        }
        if updates.is_empty() {
            return status_page("Everything is up to date")
                .icon(Icon::CircleCheck)
                .child(self.refresh_button(cx))
                .into_any_element();
        }
        let (system, apps): (Vec<_>, Vec<_>) = updates.iter().partition(|u| u.together);
        let system_error = system.iter().find_map(|u| self.refused.get(&u.offer));
        let group: Vec<_> = system.iter().map(|u| u.offer.clone()).collect();
        let mut allowed: Vec<_> =
            apps.iter().filter(|u| !self.refused.contains_key(&u.offer)).map(|u| u.offer.clone()).collect();
        let actions = allowed.len() + usize::from(!group.is_empty() && system_error.is_none());
        if system_error.is_none() {
            allowed.extend_from_slice(&group);
        }
        let mut controls = h_flex().gap(px(12.));
        if actions > 1 {
            let caption = if allowed.len() == updates.len() { "Update all" } else { "Update others" };
            controls = controls.child(self.update_button("update-all", caption, allowed, cx).accent());
        }
        controls = controls.child(self.refresh_button(cx));
        let mut rows = section("Updates").child(controls);
        if self.checking {
            rows = rows.child(note("Checking availability…", cx));
        }
        if self.store.engine() == EngineKind::FormalSpec && actions > 0 {
            rows = rows.child(note("FormalSpec commits updates to the spec, applies them and pushes them.", cx));
        }
        let count = self.batches * crate::browse::BATCH;
        for update in apps.iter().take(count) {
            let Some(row) = self.update_row(update, cx) else { continue };
            rows = rows.child(surface_box(cx).p(px(16.)).child(row));
        }
        if !group.is_empty() && count > apps.len() {
            let title = text("System packages").font_weight(FontWeight::BOLD);
            let mut heading = h_flex().w_full().items_center().justify_between().flex_wrap().gap(px(8.)).child(title);
            if system_error.is_none() {
                let button = self.update_button("update-system", "Update system", group, cx);
                heading = heading.child(if actions == 1 { button.accent() } else { button });
            }
            let mut packages = surface_box(cx).p(px(16.)).gap(px(14.)).child(heading);
            if let Some(error) = system_error {
                packages = packages.child(label(self.refusal_reason(error)).wraps());
            }
            for update in system.iter().take(count - apps.len()) {
                if let Some(row) = self.update_row(update, cx) {
                    packages = packages.child(separator()).child(row);
                }
            }
            rows = rows.child(packages);
        }
        rows.when(updates.len() > count, |rows| rows.child(self.more(cx))).into_any_element()
    }

    fn update_button(
        &self,
        id: impl Into<SharedString>,
        caption: &'static str,
        offers: Vec<OfferId>,
        cx: &Context<Self>,
    ) -> Button {
        let busy = self.running.is_some() || self.checking || self.loading || self.settings.saving;
        button(id, caption).tab_stop(!busy).disabled(busy).on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
            if !busy {
                this.begin(Change::Update(offers.clone()), cx);
            }
        }))
    }

    fn update_row(&self, update: &Update, cx: &Context<Self>) -> Option<Div> {
        let app = self.catalog.get(&update.app)?;
        let version = match (&update.from, &update.to) {
            (Some(a), Some(b)) if a == b => "Update available".into(),
            (Some(a), Some(b)) => format!("{a} → {b}"),
            (_, Some(b)) => b.clone(),
            _ => "Update available".into(),
        };
        let mut info = v_flex()
            .flex_1()
            .min_w_0()
            .gap(px(6.))
            .child(identity(app, false, cx))
            .child(div().pl(px(58.)).child(note(version, cx)));
        let mut action = None;
        if !update.together {
            if let Some(error) = self.refused.get(&update.offer) {
                info = info.child(div().pl(px(58.)).child(label(self.refusal_reason(error)).wraps()));
            } else {
                action = Some(
                    self.update_button(format!("apply-{}", update.offer), "Update", vec![update.offer.clone()], cx)
                        .tooltip(format!("Update {}", update.name)),
                );
            }
        }
        let id = update.app.clone();
        let offer = update.offer.clone();
        let open = icon_button(format!("update-{offer}"), Icon::ChevronRight)
            .focusable()
            .tooltip(format!("View {}", update.name))
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                this.show(crate::Page::App(id.clone()), cx);
                this.source = Some(offer.clone());
            }));
        Some(h_flex().items_center().gap(px(12.)).child(info).children(action).child(open))
    }
}
