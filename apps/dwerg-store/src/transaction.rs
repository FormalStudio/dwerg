use crate::{News, View, layout::*};
use dwerg_store::{
    Catalog, EngineKind, Error, Event, Offer, OfferId, Outcome, Phase, Progress, Question, QuestionId, Transaction,
};
use nd::{native::Role, prelude::*};
use std::{collections::HashMap, sync::Arc, thread};

pub(crate) struct Notice {
    pub(crate) title: String,
    pub(crate) details: String,
}

impl Notice {
    pub(crate) fn new(title: impl Into<String>, details: impl Into<String>) -> Self {
        Self { title: title.into(), details: details.into() }
    }

    pub(crate) fn strip(&self, id: &'static str, buttons: Div, narrow: bool, cx: &App) -> Div {
        let content = v_flex().min_w_0().child(banner(id, self.title.clone())).when(!self.details.is_empty(), |d| {
            d.child(div().w_full().px(px(18.)).pb(px(10.)).child(text(self.details.clone()).w_full().text_center()))
        });
        let strip = if narrow {
            v_flex().items_center().child(content.w_full()).child(buttons.pb(px(10.)))
        } else {
            h_flex().items_center().pr(px(12.)).child(content.flex_1()).child(buttons)
        };
        strip.w_full().flex_none().bg(cx.theme().surface.banner)
    }
}

#[derive(Clone)]
pub(crate) enum Change {
    Install(String, Offer),
    Remove(String, Offer),
    Undo(String, Offer),
    Update(Vec<OfferId>),
}

pub(crate) struct Running {
    job: Transaction,
    change: Change,
    progress: Option<Progress>,
    question: Option<Review>,
    stopping: bool,
}

struct Review {
    id: QuestionId,
    question: Question,
    input: crate::review_input::Input,
}

fn step(phase: Phase) -> &'static str {
    match phase {
        Phase::Waiting => "Waiting",
        Phase::Preparing => "Preparing",
        Phase::Authorizing => "Waiting for permission",
        Phase::Downloading => "Downloading",
        Phase::Building => "Building",
        Phase::Installing => "Installing",
        Phase::Removing => "Removing",
        Phase::Recording => "Saving to FormalSpec",
    }
}

pub(crate) fn complete(question: &Question) -> bool {
    match question {
        Question::Built(packages) => !packages.is_empty() && packages.iter().all(|p| !p.items.is_empty()),
        Question::Build(files) => {
            !files.is_empty()
                && files.iter().all(|s| {
                    s.is_shown() && s.files.iter().any(|(file, body)| file == "PKGBUILD" && !body.trim().is_empty())
                })
        }
    }
}

pub(crate) fn reason(error: &Error) -> String {
    match error {
        Error::Offline(_) => "You’re offline. Reconnect and try again.".into(),
        Error::NoSpace => "Free up disk space and try again.".into(),
        Error::Denied => "You don’t have permission to change system software.".into(),
        Error::Busy => "Another app is changing system software. Try again when it finishes.".into(),
        Error::TimedOut(program) => format!("{program} didn’t respond in time."),
        Error::Unknown(_) => "The result couldn’t be confirmed.".into(),
        Error::Stale => {
            "The package lists are out of date. Refresh them and update the system before trying again.".into()
        }
        Error::Build { .. } => "The build failed.".into(),
        Error::Cancelled => "The change was cancelled.".into(),
        Error::Partly { done, error } => format!("Already changed {}. {}", names(done), reason(error)),
        _ => error.to_string(),
    }
}

fn names(items: &[String]) -> String {
    match items {
        [a, b] => format!("{a} and {b}"),
        [a, b, rest @ ..] if rest.len() > 1 => format!("{a}, {b} and {} more", rest.len()),
        _ => items.join(", "),
    }
}

fn pending_updates(catalog: &Catalog) -> HashMap<&OfferId, &str> {
    let mut pending = HashMap::new();
    for app in catalog.installed() {
        for offer in app.offers.iter().filter(|offer| offer.has_update()) {
            pending.entry(&offer.id).or_insert(app.name.as_str());
        }
    }
    pending
}

fn partial(change: &Change, done: &[String], cause: &Error, catalog: &Catalog) -> Notice {
    let (title, unfinished) = match change {
        Change::Install(name, _) => ("Install incomplete", format!("Couldn’t finish installing {name}.")),
        Change::Remove(name, _) => ("Removal incomplete", format!("Couldn’t finish removing {name}.")),
        Change::Undo(name, _) => ("Undo incomplete", format!("Couldn’t finish undoing the change to {name}.")),
        Change::Update(ids) => {
            let updates = pending_updates(catalog);
            let remaining: Vec<_> = ids.iter().filter_map(|id| updates.get(id).map(|name| name.to_string())).collect();
            let pending = if remaining.is_empty() {
                "Couldn’t finish the update.".into()
            } else {
                format!("Couldn’t update {}.", names(&remaining))
            };
            ("Updates incomplete", pending)
        }
    };
    let mut labels: HashMap<_, _> = done.iter().map(|name| (name.as_str(), (name, false))).collect();
    for app in catalog.apps() {
        for offer in &app.offers {
            if let Some((label, updated)) = labels.get_mut(offer.id.name())
                && !*updated
            {
                *label = &app.name;
                *updated = offer.installed.is_some() && !offer.has_update();
            }
        }
    }
    let changed: Vec<_> = done.iter().map(|name| labels[name.as_str()].0.clone()).collect();
    let verb = if matches!(change, Change::Update(_)) && labels.values().all(|(_, updated)| *updated) {
        "Updated"
    } else {
        "Already changed"
    };
    Notice::new(title, format!("{verb} {}. {unfinished} {}", names(&changed), reason(cause)))
}

fn updating<'a>(progress: Option<&'a Progress>, catalog: &'a Catalog) -> Option<&'a str> {
    let step = progress?;
    if let Some(id) = &step.offer {
        return Some(catalog.with_offer(id).map_or_else(|| id.name(), |(app, _)| &app.name));
    }
    step.item.as_deref()
}

impl View {
    fn installed(&mut self, id: &OfferId) {
        self.recorded.remove(id);
        if self.source.as_ref() == Some(id) {
            self.source = None;
        }
        for entry in &mut self.previous {
            if entry.source.as_ref() == Some(id) {
                entry.source = None;
            }
        }
    }

    pub(crate) fn replace_catalog(&mut self, catalog: Arc<Catalog>) {
        for id in self.recorded.clone() {
            let mut target = id.clone();
            if let dwerg_store::SourceId::Flatpak(remote) = &mut target.source {
                remote.reach = dwerg_store::Reach::Machine;
            }
            if catalog.with_offer(&target).is_some_and(|(_, offer)| offer.installed.is_some()) {
                if self.undo.as_ref().is_some_and(|(_, offer)| offer.id == id) {
                    self.dismiss();
                }
                self.installed(&id);
            }
        }
        self.catalog = catalog;
    }

    pub(crate) fn begin(&mut self, change: Change, cx: &mut Context<Self>) {
        if self.running.is_some() || self.loading || self.settings.busy() || self.checking_removal {
            return;
        }
        let job = match &change {
            Change::Install(_, offer) => self.store.install(offer),
            Change::Remove(_, offer) => self.store.remove(offer),
            Change::Undo(_, offer) => self.store.undo(offer),
            Change::Update(offers) => self.store.update(offers),
        };
        let events = job.events().clone();
        let send = self.send.clone();
        thread::spawn(move || {
            while let Ok(event) = events.recv_blocking() {
                let ended = matches!(event, Event::Ended(_));
                if send.send_blocking(News::Transaction(event)).is_err() || ended {
                    return;
                }
            }
            let _ = send.send_blocking(News::Transaction(Event::Ended(Err(Error::Failed {
                program: "Store".into(),
                said: "The transaction stopped unexpectedly.".into(),
            }))));
        });
        self.running = Some(Running { job, change, progress: None, question: None, stopping: false });
        self.dismiss();
        cx.notify();
    }

    pub(crate) fn transaction(&mut self, event: Event) {
        let Some(active) = self.running.as_mut() else { return };
        match event {
            Event::Progress(p) => active.progress = Some(p),
            Event::Question(id, question) => {
                if active.stopping {
                    active.job.answer(id, false);
                } else {
                    self.restore = matches!(question, Question::Built(_)).then_some(0.);
                    self.files_focused = false;
                    active.question = Some(Review { id, question, input: Default::default() });
                    self.focus = Some("decline");
                }
            }
            Event::Ended(result) => {
                let Some(active) = self.running.take() else { return };
                let local = active.job.is_unpushed() || active.job.outcome() == Some(Outcome::NotPushed);
                let mut notice = match result {
                    Ok(()) => {
                        let outcome = active.job.outcome().unwrap_or_default();
                        let recorded = outcome == Outcome::Recorded;
                        let title = match active.change {
                            Change::Install(name, offer) => {
                                if recorded {
                                    self.recorded.insert(offer.id.clone());
                                } else {
                                    self.installed(&offer.id);
                                }
                                if active.job.engine() == EngineKind::FormalSpec {
                                    self.undo = Some((name.clone(), offer));
                                }
                                if recorded {
                                    format!("Added {name} to the spec.")
                                } else {
                                    format!("Installed {name}.")
                                }
                            }
                            Change::Remove(name, _) => {
                                if recorded {
                                    format!("Removed {name} from the spec.")
                                } else {
                                    format!("Removed {name}.")
                                }
                            }
                            Change::Undo(name, offer) => {
                                self.recorded.remove(&offer.id);
                                format!("Undid the change to {name}.")
                            }
                            Change::Update(_) => {
                                if recorded {
                                    "Saved updates to the spec.".into()
                                } else {
                                    "Updates installed.".into()
                                }
                            }
                        };
                        let mut details = match outcome {
                            Outcome::Recorded => "An administrator needs to apply the change.",
                            Outcome::NotPushed | Outcome::Applied => "",
                        }
                        .to_owned();
                        if self.undo.is_some() {
                            if !details.is_empty() {
                                details.push(' ');
                            }
                            details.push_str("Undo commits the removal.");
                        }
                        Notice::new(title, details)
                    }
                    Err(Error::Partly { done, error }) => {
                        let message = partial(&active.change, &done, &error, &self.store.catalog());
                        if !matches!(*error, Error::Unsupported(_)) {
                            self.failure = Some((active.change, *error));
                        }
                        message
                    }
                    Err(error) => {
                        let (verb, name) = match &active.change {
                            Change::Install(name, _) => ("install", name.as_str()),
                            Change::Remove(name, _) => ("remove", name.as_str()),
                            Change::Undo(name, _) => ("undo the installation of", name.as_str()),
                            Change::Update(ids) => match updating(active.progress.as_ref(), &self.catalog) {
                                Some(name) => ("update", name),
                                None if ids.iter().any(|id| id.source == dwerg_store::SourceId::Distro) => {
                                    ("update", "system packages")
                                }
                                None => ("install", "updates"),
                            },
                        };
                        if error == Error::Cancelled {
                            Notice::new(format!("Cancelled the change to {name}."), "")
                        } else {
                            let mut message = if matches!(error, Error::Offline(_)) {
                                Notice::new("You’re offline", format!("Reconnect to {verb} {name}."))
                            } else {
                                Notice::new(format!("Couldn’t {verb} {name}."), reason(&error))
                            };
                            if matches!(error, Error::TimedOut(_) | Error::Unknown(_)) {
                                message = Notice::new(
                                    format!("Check the change to {name}."),
                                    format!("{} The change may still be running.", reason(&error)),
                                );
                            }
                            if !local
                                && active.job.engine() == EngineKind::FormalSpec
                                && (matches!(error, Error::Unsupported(_))
                                    || (matches!(error, Error::Offline(_))
                                        && matches!(active.change, Change::Install(..))))
                            {
                                message.details.push_str(" Your spec stays unchanged.");
                            }
                            if !matches!(error, Error::Unsupported(_)) {
                                self.failure = Some((active.change, error));
                            }
                            message
                        }
                    }
                };
                if local {
                    if !notice.details.is_empty() {
                        notice.details.push(' ');
                    }
                    notice.details.push_str("FormalSpec saved the change locally but couldn’t push the commit.");
                }
                self.notice = Some(notice);
                self.replace_catalog(self.store.catalog());
                self.search();
            }
        }
    }

    pub(crate) fn reviewing(&self) -> bool {
        self.question().is_some()
    }

    pub(crate) fn question(&self) -> Option<(QuestionId, &Question)> {
        let review = self.running.as_ref()?.question.as_ref()?;
        Some((review.id, &review.question))
    }

    pub(crate) fn show_question(&mut self, window: &Window, cx: &Context<Self>) {
        if let Some(review) = self.running.as_mut().and_then(|job| job.question.as_mut()) {
            review.input.show(review.id, window, cx);
        }
    }

    pub(crate) fn answer_key(&mut self, id: QuestionId, yes: bool) {
        let Some(review) = self.running.as_ref().and_then(|job| job.question.as_ref()) else { return };
        if review.id == id && review.input.key(yes) {
            self.answer_to(id, yes);
        }
    }

    pub(crate) fn decline(&mut self) {
        if let Some((id, _)) = self.question() {
            self.answer_to(id, false);
        }
    }

    pub(crate) fn answer_to(&mut self, id: QuestionId, yes: bool) {
        let Some(active) = self.running.as_mut() else { return };
        let Some(review) = active.question.as_ref() else { return };
        if id != review.id || (yes && !review.input.ready()) {
            return;
        }
        let accept = yes && complete(&review.question);
        if !active.job.answer(id, accept) {
            return;
        }
        active.question = None;
        active.stopping = !accept;
        self.restore = None;
        self.focus = None;
    }

    pub(crate) fn review(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let (id, question) = self.question()?;
        let Question::Build(scripts) = question else { return None };
        let mut page = v_flex().gap(px(18.)).w_full();
        for script in scripts {
            let mut group = section(script.package.clone());
            for (file, body) in &script.files {
                let recipe = label("").rich(RichText::new([span(body.clone()).mono()])).wraps().selectable();
                group = group
                    .child(text(file.clone()).font_weight(FontWeight::SEMIBOLD))
                    .child(surface_box(cx).p(px(16.)).child(recipe));
            }
            let words = crate::words::current();
            for file in &script.not_text {
                group = group.child(
                    v_flex()
                        .gap(px(4.))
                        .role(Role::Group, file.name.clone())
                        .child(text(file.name.clone()).font_weight(FontWeight::SEMIBOLD))
                        .child(text(words.non_text))
                        .child(crate::built::mono(&format!("{}   ·   SHA-256 {}", words.size(file.size), file.sha256))),
                );
            }
            for file in &script.unreadable {
                group = group.child(label(format!("Couldn’t display {file}.")).wraps());
            }
            page = page.child(group);
        }
        let ready = complete(question);
        if !ready {
            page = page.child(text("Couldn’t read every build script. Cancel and try again."));
        }
        Some(page.child(self.review_buttons(id, ready, "Cancel", "Build and install", cx)).into_any_element())
    }

    pub(crate) fn review_buttons(
        &self,
        question: QuestionId,
        ready: bool,
        cancel: &'static str,
        install: &'static str,
        cx: &Context<Self>,
    ) -> Div {
        let ready =
            ready && self.running.as_ref().and_then(|job| job.question.as_ref()).is_some_and(|r| r.input.ready());
        let choice = |id, name, yes| {
            button(id, name)
                .key_context("StoreChoice")
                .on_action(cx.listener(move |this, _: &nd::actions::Confirm, _, cx| {
                    this.answer_key(question, yes);
                    cx.notify();
                }))
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.answer_to(question, yes);
                    cx.notify();
                }))
        };
        h_flex()
            // Both native buttons must lose any pointer down from the preceding question.
            .id(format!("answers-{question:?}"))
            .gap(px(12.))
            .child(choice("decline", cancel, false).focusable())
            .child(choice("approve", install, true).tab_stop(ready).accent().disabled(!ready))
    }

    pub(crate) fn activity(&self, narrow: bool, cx: &Context<Self>) -> Option<AnyElement> {
        if let Some(active) = &self.running {
            let phase = active.progress.as_ref();
            let name = match &active.change {
                Change::Install(name, _) | Change::Remove(name, _) | Change::Undo(name, _) => name.as_str(),
                Change::Update(_) => updating(phase, &self.catalog).unwrap_or("Updates"),
            };
            let verb = if active.stopping { "Cancelling" } else { phase.map_or("Preparing", |p| step(p.phase)) };
            let done = phase.and_then(|p| p.done).filter(|n| n.is_finite()).map(|d| d.clamp(0., 1.) as f32);
            let title = format!("{verb}  ·  {name}");
            let mut words = v_flex().flex_1().min_w_0().gap(px(6.)).child(text(title.clone()));
            if done.is_some() || !cx.reduce_motion() {
                let meter = progress(done).id("progress").label(title.clone());
                let percent = done.map(|value| text(format!("{:.0}%", value * 100.)).tabular_nums().text_size(px(13.)));
                words = words.child(h_flex().gap(px(10.)).child(meter).children(percent));
            }
            let can_cancel = !active.stopping && phase.is_some_and(|p| p.can_cancel);
            let cancel = button("cancel", "Cancel").tab_stop(can_cancel).disabled(!can_cancel).on_click(cx.listener(
                |this, _: &ClickEvent, _, cx| {
                    if let Some(active) = &mut this.running {
                        active.stopping = active.job.cancel();
                    }
                    cx.notify();
                },
            ));
            return Some(
                h_flex()
                    .role(Role::Status, title)
                    .w_full()
                    .flex_none()
                    .items_center()
                    .gap(px(16.))
                    .px(px(20.))
                    .py(px(10.))
                    .child(words)
                    .child(cancel)
                    .into_any_element(),
            );
        }
        if self.settings.busy() {
            return None;
        }
        let notice = self.notice.as_ref()?;
        let action = match (&self.undo, &self.failure) {
            (Some(_), _) => "Undo",
            (_, Some((_, Error::Stale | Error::TimedOut(_) | Error::Unknown(_)))) => "Refresh",
            (_, Some(_)) => "Try again",
            _ => "Dismiss",
        };
        let primary = button("notice", action)
            .focusable()
            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.notice_action(cx)));
        let mut row =
            h_flex().items_center().gap(px(6.)).flex_none().child(div().key_context("StoreNotice").child(primary));
        if let Some((_, Error::Build { log, .. })) = &self.failure {
            let path = log.clone();
            row = row.child(button("open-log", "Open log").focusable().on_click(cx.listener(
                move |this, _: &ClickEvent, _, cx| {
                    if nd::system::open_path(&path).is_err() {
                        this.notice = Some(Notice::new("Couldn’t open log", path.display().to_string()));
                        cx.notify();
                    }
                },
            )));
        }
        if action != "Dismiss" {
            row = row.child(icon_button("dismiss", Icon::X).focusable().tooltip("Dismiss").on_click(cx.listener(
                |this, _: &ClickEvent, _, cx| {
                    this.dismiss();
                    cx.notify();
                },
            )));
        }
        Some(notice.strip("notice-title", row, narrow, cx).into_any_element())
    }

    pub(crate) fn dismiss(&mut self) {
        self.notice = None;
        self.failure = None;
        self.undo = None;
    }

    pub(crate) fn notice_action(&mut self, cx: &mut Context<Self>) {
        if self.running.is_some() || self.loading || self.settings.busy() || self.checking_removal {
            return;
        }
        if let Some((name, offer)) = self.undo.clone() {
            self.begin(Change::Undo(name, offer), cx);
        } else if let Some((change, error)) = self.failure.clone() {
            if matches!(error, Error::TimedOut(_) | Error::Unknown(_)) {
                self.dismiss();
                self.load(true);
            } else if error == Error::Stale {
                self.dismiss();
                self.show(crate::Page::Updates, cx);
                self.load(true);
            } else if let Change::Update(mut ids) = change {
                let pending = pending_updates(&self.catalog);
                ids.retain(|id| pending.contains_key(id));
                if ids.is_empty() {
                    self.dismiss();
                    self.show(crate::Page::Updates, cx);
                    self.load(true);
                } else {
                    self.begin(Change::Update(ids), cx);
                }
            } else if let Change::Remove(name, offer) = change {
                self.request_removal(name, offer, cx);
            } else {
                self.begin(change, cx);
            }
        } else {
            self.dismiss();
        }
        cx.notify();
    }
}
