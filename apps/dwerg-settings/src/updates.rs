//! Software belongs to the store, firmware to fwupd. An installation belongs to the app across windows.
use std::collections::HashMap;

use async_channel::{Receiver, Sender};
use dwerg_services::{
    machine::off::Off,
    updates::{Firmware, Found, Phase, Updates},
};
use dwerg_store::{Event, Phase as Stage};
use nd::prelude::*;

use crate::{Model, Shown, View, battery_data::local, prefs};

#[derive(Default, Debug)]
pub enum UpdateStatus {
    #[default]
    Idle,
    Checking,
    Installing(String, Option<f32>),
    Failed(String),
    Restarting,
    RestartFailed,
}

#[derive(Default)]
pub(crate) struct Software {
    service: Option<Updates>,
    found: Option<Found>,
    reading: bool,
    status: UpdateStatus,
}

impl Software {
    pub fn supports(&self, key: &str) -> bool {
        key != "updates.check" || self.found.as_ref().is_some_and(available)
    }

    fn busy(&self) -> bool {
        matches!(self.status, UpdateStatus::Checking | UpdateStatus::Installing(..) | UpdateStatus::Restarting)
    }
}

fn available(found: &Found) -> bool {
    found.software.is_some() || found.firmware.is_some() || !found.failed.is_empty() || found.offline
}

impl Model {
    pub fn offer_updates(
        &mut self,
        service: Option<Updates>,
        found: Found,
        status: UpdateStatus,
        cx: &mut Context<Self>,
    ) {
        self.software = Software { service, found: Some(found), status, reading: false };
        cx.notify();
    }

    pub(crate) fn read_updates(&mut self, cx: &mut Context<Self>) {
        let software = &mut self.software;
        if software.reading
            || !matches!(software.status, UpdateStatus::Idle)
            || (software.found.is_some() && software.service.is_none())
        {
            return;
        }
        software.reading = true;
        let service = software.service.clone();
        let model = cx.weak_entity();
        nd::system::spawn(
            async move {
                let service = service.unwrap_or_else(Updates::of_machine);
                let found = service.look().await;
                (service, found)
            },
            move |(service, mut found), cx| {
                let _ = model.update(cx, |model, cx| {
                    if model.software.reading {
                        found.restart |= model.software.found.as_ref().is_some_and(|last| last.restart);
                        model.offer_updates(Some(service), found, UpdateStatus::Idle, cx);
                    }
                });
            },
        );
    }

    fn check(&mut self, cx: &mut Context<Self>) {
        let Some(service) = self.software.service.clone() else { return };
        if self.software.busy() {
            return;
        }
        self.software.reading = false;
        self.software.status = UpdateStatus::Checking;
        cx.notify();
        let model = cx.weak_entity();
        nd::system::spawn(async move { service.check().await }, move |mut found, cx| {
            let _ = model.update(cx, |model, cx| {
                found.restart |= model.software.found.as_ref().is_some_and(|last| last.restart);
                model.software.found = Some(found);
                model.software.status = UpdateStatus::Idle;
                cx.notify();
            });
        });
    }

    fn install(&mut self, cx: &mut Context<Self>) {
        let Some(service) = self.software.service.clone() else { return };
        if self.software.busy() {
            return;
        }
        let Some(found) = &self.software.found else { return };
        let firmware = found.firmware.clone().unwrap_or_default();
        let mut restart = found.restart;
        self.software.reading = false;
        self.software.status = UpdateStatus::Installing("Preparing updates…".into(), None);
        cx.set_quit_when_windows_close(false);
        cx.notify();
        let (send, receive) = async_channel::bounded(1);
        follow(cx.entity(), receive);
        nd::system::spawn(
            async move {
                let result = install(&service, firmware, &send, &mut restart).await;
                let mut found = service.look().await;
                found.restart |= restart;
                let _ = send.force_send(Report::Finished(Box::new(found), result));
            },
            |(), _| {},
        );
    }

    fn restart(&mut self, cx: &mut Context<Self>) {
        if self.software.busy() {
            return;
        }
        self.software.status = UpdateStatus::Restarting;
        cx.notify();
        let model = cx.weak_entity();
        nd::system::spawn(Off::Restart.begin(), move |answer, cx| {
            let _ = model.update(cx, |model, cx| {
                model.software.status = match answer {
                    Ok(()) => UpdateStatus::Idle,
                    Err(_) => UpdateStatus::RestartFailed,
                };
                cx.notify();
            });
        });
    }
}

enum Report {
    Progress(String, Option<f32>),
    Finished(Box<Found>, Result<(), String>),
}

fn follow(model: Entity<Model>, receive: Receiver<Report>) {
    let next = receive.clone();
    nd::system::spawn(async move { next.recv().await }, move |report, cx| {
        if let Ok(Report::Progress(label, done)) = report {
            model.update(cx, |model, cx| {
                model.software.status = UpdateStatus::Installing(label, done);
                cx.notify();
            });
            follow(model, receive);
            return;
        }
        model.update(cx, |model, cx| {
            let result = if let Ok(Report::Finished(found, result)) = report {
                model.software.found = Some(*found);
                result
            } else {
                Err("The update stopped unexpectedly.".to_owned())
            };
            model.software.status = result.err().map_or(UpdateStatus::Idle, UpdateStatus::Failed);
            cx.notify();
        });
        cx.set_quit_when_windows_close(true);
        if cx.window_ids().next().is_none() {
            cx.quit();
        }
    });
}

async fn install(
    service: &Updates,
    firmware: Vec<Firmware>,
    send: &Sender<Report>,
    restart: &mut bool,
) -> Result<(), String> {
    let tell = |phase: &str, item: &str, done: Option<f64>| {
        let done = done.filter(|n| n.is_finite()).map(|n| n.clamp(0., 1.) as f32);
        let _ = send.force_send(Report::Progress(format!("{phase} {item}"), done));
    };
    if let Some(job) = service.update_software().await {
        let mut item = String::from("software");
        let mut review = false;
        loop {
            let event = job.events().recv().await.map_err(|_| "The software update stopped unexpectedly.")?;
            match event {
                Event::Progress(step) => {
                    let phase = match step.phase {
                        Stage::Waiting => "Waiting to update",
                        Stage::Preparing => "Preparing",
                        Stage::Authorizing => "Waiting for permission to update",
                        Stage::Downloading => "Downloading",
                        Stage::Building => "Building",
                        Stage::Installing => "Installing",
                        Stage::Removing => "Removing",
                        Stage::Recording => "Recording",
                    };
                    item = step
                        .item
                        .or_else(|| step.offer.map(|offer| offer.reference))
                        .unwrap_or_else(|| "software".into());
                    tell(phase, &item, step.done);
                }
                Event::Question(question, _) => {
                    // Only the Store shows the build scripts that an approval would run.
                    review = true;
                    job.answer(question, false);
                }
                Event::Ended(_) if review => {
                    return Err("Review the package build scripts in Store before updating.".into());
                }
                Event::Ended(result) => {
                    result.map_err(|error| format!("Couldn’t update {item}. {}", software_error(&error)))?;
                    break;
                }
            }
        }
    }
    for update in firmware {
        let result = service
            .install_firmware(&update, |step| {
                let phase = match step.phase {
                    Phase::Downloading => "Downloading",
                    Phase::Authorizing => "Waiting for permission to update",
                    Phase::Preparing => "Preparing",
                    Phase::Writing => "Installing",
                    Phase::Restarting => "Restarting",
                    Phase::Verifying => "Verifying",
                };
                tell(phase, &update.name, step.done);
            })
            .await;
        *restart |= result.map_err(|error| format!("Couldn’t update {}: {}.", update.name, firmware_error(error)))?;
    }
    Ok(())
}

fn software_error(error: &dwerg_store::Error) -> &'static str {
    use dwerg_store::Error;
    match error {
        Error::Offline(_) => "There’s no connection to the update server.",
        Error::Denied => "Permission was denied.",
        Error::NoSpace => "There’s not enough disk space.",
        Error::Busy => "Another app is changing system software.",
        Error::Stale => "Check for new updates first.",
        Error::Cancelled => "The update was cancelled.",
        Error::OldFormalSpec => "Update FormalSpec first.",
        Error::Spec(_) => "FormalSpec didn’t approve this change.",
        Error::Unapproved(_) => "Review the build scripts in Store first.",
        Error::Missing(_) => "The required software isn’t installed.",
        Error::NotFound(_) => "The package is no longer available.",
        Error::Conflict(_) => "The update conflicts with another package.",
        Error::TimedOut(_) => "The service didn’t respond in time.",
        Error::Unsupported(_) => "This update isn’t supported on this device.",
        Error::Build { .. } => "The package didn’t build.",
        Error::Failed { program, .. } if program == "fspec" => "FormalSpec couldn’t verify the change.",
        Error::Failed { program, .. } if program == "fwupd" => "The firmware service couldn’t check for updates.",
        Error::Partly { error, .. } => software_error(error),
        _ => "The update service couldn’t complete the request.",
    }
}

fn firmware_error(error: dwerg_services::updates::Error) -> &'static str {
    use dwerg_services::updates::Error;
    match error {
        Error::Power => "connect the power supply first",
        Error::Refused => "permission denied",
        Error::Missing => "firmware updates aren’t set up on this device",
        Error::Invalid => "the firmware file didn’t pass verification",
        Error::Offline(_) => "the firmware couldn’t be downloaded",
        Error::Storage(_) => "the firmware couldn’t be saved",
        Error::Failed(_) => "try again later",
    }
}

fn versions(from: &str, to: &str) -> String {
    match (from, to) {
        ("", "") => "Update available".into(),
        (from, to) if from.is_empty() || from == to => format!("Version {to}"),
        (from, "") => format!("Installed version {from}"),
        _ => format!("{from} → {to}"),
    }
}

fn action(row: prefs::Row, button: impl IntoElement, narrow: bool, cx: &App) -> AnyElement {
    let row = if narrow {
        row.below(h_flex().pt(px(6.)).pb(px(4.)).child(button).into_any_element())
    } else {
        row.control(button)
    };
    row.build(cx)
}

pub(crate) fn group(
    heading: &'static str,
    model: &Entity<Model>,
    schedule: AnyElement,
    expanded: bool,
    narrow: bool,
    cx: &Context<View>,
) -> Option<prefs::Group> {
    let state = model.read(cx);
    let software = &state.software;
    let found = software.found.as_ref().filter(|found| available(found))?;
    // The store counts a system transaction once. Here each package has its own row and version.
    let offers = found.software.as_deref().unwrap_or_default();
    let reasons: HashMap<_, _> = found.refused.iter().map(|(id, error)| (id, software_error(error))).collect();
    let firmware = found.firmware.as_deref().unwrap_or_default();
    let refused = offers.iter().filter(|update| reasons.contains_key(&update.offer)).count();
    let count = offers.len() - refused + firmware.len();
    let busy = software.busy();
    let failed = !found.failed.is_empty() || found.offline;
    let blocked = if refused == 1 {
        "1 update can’t be installed".to_owned()
    } else {
        format!("{refused} updates can’t be installed")
    };
    let mut issues = Vec::new();
    if refused > 0 {
        if count > 0 || found.restart || matches!(software.status, UpdateStatus::Failed(_)) {
            issues.push(blocked.clone());
        }
        if let Some(reason) = reasons.values().next()
            && reasons.values().all(|other| other == reason)
        {
            issues.push((*reason).to_owned());
        }
    }
    let sources = found.failed.iter().map(|(name, error)| {
        let source = if name == "fwupd" { "Firmware" } else { name };
        format!("Couldn’t check {source}. {}", software_error(error))
    });
    issues.extend(sources);
    if found.offline && found.failed.is_empty() && (count > 0 || refused > 0 || found.restart) {
        issues.push("No network connection.".to_owned());
    }
    let last = found
        .checked
        .map(|at| format!("Last checked {}", local(at, "%b %d, %Y at %H:%M")))
        .unwrap_or_else(|| "Not checked yet".into());
    let title = match count {
        _ if matches!(software.status, UpdateStatus::Checking) => "Checking for updates…".to_owned(),
        0 if refused > 0 => blocked,
        0 if found.offline => "No network connection".into(),
        0 if failed => "Couldn’t check for updates".into(),
        0 if found.checked.is_none() => "Ready to check for updates".into(),
        0 => "Software is up to date".into(),
        1 => "1 update available".into(),
        n => format!("{n} updates available"),
    };
    let check = model.clone();
    let label = if failed { "Try Again" } else { "Check for Updates" };
    let check = button("check-updates", label)
        .tab_stop(!busy)
        .disabled(busy)
        .on_click(move |_: &ClickEvent, _, cx| check.update(cx, Model::check));
    let mut rows = Vec::new();
    if let UpdateStatus::Installing(label, done) = &software.status {
        let reduced = cx.reduce_motion() || state.now("motion.reduced").and_then(toml::Value::as_bool) == Some(true);
        let mut row = prefs::row("update-activity".into(), label.clone()).help([last.clone()]);
        if done.is_some() || !reduced {
            row = row.below(progress(*done).id("update-progress").label(label.clone()).w_full().into_any_element());
        }
        if let Some(done) = done {
            row = row.control(text(format!("{:.0}%", done * 100.)).tabular_nums());
        }
        rows.push(row.build(cx));
    } else if found.restart && !matches!(software.status, UpdateStatus::Checking) {
        let restart = model.clone();
        let (title, label) = match software.status {
            UpdateStatus::RestartFailed => ("Couldn’t restart this device", "Try Again"),
            UpdateStatus::Restarting => ("Restarting…", "Restart to Finish"),
            _ => ("Restart required", "Restart to Finish"),
        };
        let button = button("restart-updates", label).accent().tab_stop(!busy).disabled(busy).on_click(
            move |_: &ClickEvent, window, cx| {
                let restart = restart.clone();
                window.confirm(
                    cx,
                    "Restart to Finish?",
                    Some("Save your work before restarting.".into()),
                    "Restart",
                    move |yes, cx| {
                        if yes {
                            restart.update(cx, Model::restart);
                        }
                    },
                );
            },
        );
        let row = prefs::row("restart-row".into(), title).help([last.clone()]);
        rows.push(action(row, button, narrow, cx));
    }
    if !busy && (count > 0 || matches!(software.status, UpdateStatus::Failed(_))) {
        let (message, label) = match &software.status {
            UpdateStatus::Failed(message) => (message.as_str(), "Try Again"),
            _ => (title.as_str(), "Update All"),
        };
        let install = model.clone();
        let update = button("update-all", label).accent().focusable().on_click(move |_: &ClickEvent, _, cx| {
            install.update(cx, Model::install);
        });
        let mut row = prefs::row("install-row".into(), message.to_owned());
        if rows.is_empty() {
            row = row.help([last.clone()]);
        }
        if matches!(software.status, UpdateStatus::Failed(_)) && count > 0 {
            row = row.help([title.clone()]);
        } else if !firmware.is_empty() {
            row = row.help(["Keep this device plugged in during firmware updates.".into()]);
        }
        rows.push(action(row.help(std::mem::take(&mut issues)), update, narrow, cx));
    }
    if rows.is_empty() {
        let row = prefs::row("updates-status".into(), title).help(issues).help([last]);
        rows.push(action(row, check, narrow, cx));
    } else if !busy && (expanded || !issues.is_empty()) {
        let row = prefs::row("updates-status".into(), "Check for new updates").help(issues);
        rows.push(action(row, check, narrow, cx));
    }
    let group = prefs::group(Some(heading.into())).rows(rows).rows([schedule]);
    if offers.is_empty() && firmware.is_empty() && !found.restart && !matches!(software.status, UpdateStatus::Failed(_))
    {
        return Some(group);
    }
    let (icon, name) =
        if expanded { (Icon::ChevronDown, "Hide Update Details") } else { (Icon::ChevronRight, "Show Update Details") };
    let details = icon_button("update-details", icon).tooltip(name).focusable().on_click(cx.listener(
        |view, _: &ClickEvent, _, cx| {
            view.update_details = !view.update_details;
            cx.notify();
        },
    ));
    let group = group.beside(Some(details.into_any_element()));
    if !expanded {
        return Some(group);
    }
    let mut rows = Vec::new();
    for fw in firmware {
        let open = {
            let view = cx.weak_entity();
            let device = fw.device.clone();
            move |window: &mut Window, cx: &mut App| {
                let _ = view.update(cx, |view, cx| view.show(Shown::Firmware(device.clone()), window, cx));
            }
        };
        let press = open.clone();
        let button = icon_button(format!("notes-{}", fw.device), Icon::ChevronRight)
            .tooltip(format!("{} Release Notes", fw.name))
            .focusable()
            .on_click(move |_: &ClickEvent, window, cx| open(window, cx));
        rows.push(
            prefs::row(format!("firmware-{}", fw.device), fw.name.clone())
                .icon(Icon::symbolic("computer-chip-symbolic", Icon::Settings))
                .help([format!("Firmware · {}", versions(&fw.from, &fw.to))])
                .control(button)
                .on_press(press)
                .build(cx),
        );
    }
    for (index, update) in offers.iter().enumerate() {
        let version = versions(update.from.as_deref().unwrap_or_default(), update.to.as_deref().unwrap_or_default());
        let kind = if update.together { "System" } else { "App" };
        rows.push(
            prefs::row(format!("software-{index}"), update.name.clone())
                .icon(Icon::symbolic(
                    if update.together { "computer-symbolic" } else { "application-x-executable-symbolic" },
                    Icon::Settings,
                ))
                .help([format!("{kind} · {version}")])
                .help(reasons.get(&update.offer).map(|reason| format!("Can’t install this update. {reason}")))
                .build(cx),
        );
    }
    Some(group.rows(rows))
}

fn paragraphs(markup: &str) -> Vec<String> {
    let xml = format!("<notes>{markup}</notes>");
    let Ok(document) = roxmltree::Document::parse(&xml) else { return vec![markup.trim().to_owned()] };
    let mut lines = Vec::new();
    for block in document.descendants().filter(|node| node.has_tag_name("p") || node.has_tag_name("li")) {
        let content: String =
            block.descendants().filter(|node| node.is_text()).filter_map(|node| node.text()).collect();
        if !content.trim().is_empty() {
            let bullet = if block.has_tag_name("li") { "• " } else { "" };
            lines.push(format!("{bullet}{}", content.trim()));
        }
    }
    if lines.is_empty() && !markup.trim().is_empty() {
        lines.push(markup.trim().to_owned());
    }
    lines
}

pub(crate) fn notes(device: &str, model: &Entity<Model>, narrow: bool, cx: &App) -> AnyElement {
    let found = model.read(cx).software.found.as_ref();
    let firmware =
        found.and_then(|found| found.firmware.as_ref()).and_then(|items| items.iter().find(|fw| fw.device == device));
    let row = if let Some(fw) = firmware {
        let mut lines = paragraphs(&fw.about);
        if lines.is_empty() {
            lines.push("No release notes available.".into());
        }
        let notes = v_flex().w_full().py(px(10.)).gap(px(8.)).children(lines.into_iter().map(text));
        prefs::row("release-notes".into(), fw.name.clone())
            .help([versions(&fw.from, &fw.to)])
            .below(notes.into_any_element())
    } else {
        prefs::row("release-notes".into(), "This update is no longer available.")
    };
    prefs::page("firmware-page".into(), narrow, vec![prefs::group(None).rows([row.build(cx)]).build(cx)])
}
