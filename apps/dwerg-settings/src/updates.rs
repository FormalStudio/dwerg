//! Software belongs to the store, firmware to fwupd. An installation belongs to the app across windows.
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
    RestartFailed(String),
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
                    Err(error) => UpdateStatus::RestartFailed(format!("Couldn’t restart: {error}")),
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
                    result.map_err(|error| format!("Couldn’t update {item}: {error}"))?;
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
        *restart |= result.map_err(|error| format!("Couldn’t update {}: {error}", update.name))?;
    }
    Ok(())
}

fn versions(from: &str, to: &str) -> String {
    match (from, to) {
        ("", "") => "Update available".into(),
        ("", to) => format!("Version {to}"),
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
    narrow: bool,
    cx: &Context<View>,
) -> Option<prefs::Group> {
    let state = model.read(cx);
    let software = &state.software;
    let found = software.found.as_ref().filter(|found| available(found))?;
    // The store counts a system transaction once. Here each package has its own row and version.
    let count = found.software.as_ref().map_or(0, Vec::len).saturating_sub(found.refused.len())
        + found.firmware.as_ref().map_or(0, Vec::len);
    let busy = software.busy();
    let checking = matches!(software.status, UpdateStatus::Checking);
    let failed = !found.failed.is_empty() || found.offline;
    let title = match count {
        _ if checking => "Checking for updates…".to_owned(),
        _ if failed => "Couldn’t check for updates".into(),
        0 if !found.refused.is_empty() => "Some updates are unavailable".into(),
        0 if found.restart => "Updates installed".into(),
        0 if found.checked.is_none() => "Ready to check for updates".into(),
        0 => "Software is up to date".into(),
        1 => "1 update available".into(),
        n => format!("{n} updates available"),
    };
    let detail = found
        .checked
        .map(|at| format!("Last checked {}", local(at, "%b %d, %Y at %H:%M")))
        .unwrap_or_else(|| "Not checked yet".into());
    let mut row = prefs::row("updates-status".into(), title).help([detail]);
    if !checking && failed {
        row = row.help(found.failed.iter().map(|(who, why)| format!("{who}: {why}")));
        if found.failed.is_empty() {
            row = row.help(["No network connection.".into()]);
        }
    }
    let check = model.clone();
    let label = if failed { "Try Again" } else { "Check for Updates" };
    let check = button("check-updates", label)
        .tab_stop(!busy)
        .disabled(busy)
        .on_click(move |_: &ClickEvent, _, cx| check.update(cx, Model::check));
    let mut rows = vec![action(row, check, narrow, cx)];
    if found.restart {
        let restart = model.clone();
        let (title, label) = match &software.status {
            UpdateStatus::RestartFailed(message) => (message.as_str(), "Try Again"),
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
        rows.push(action(prefs::row("restart-row".into(), title.to_owned()), button, narrow, cx));
    }
    if let UpdateStatus::Installing(label, done) = &software.status {
        let reduced = cx.reduce_motion() || state.now("motion.reduced").and_then(toml::Value::as_bool) == Some(true);
        let mut row = prefs::row("update-activity".into(), label.clone());
        if done.is_some() || !reduced {
            row = row.below(progress(*done).id("update-progress").label(label.clone()).w_full().into_any_element());
        }
        if let Some(done) = done {
            row = row.control(text(format!("{:.0}%", done * 100.)).tabular_nums());
        }
        rows.push(row.build(cx));
    } else if count > 0 || matches!(software.status, UpdateStatus::Failed(_)) {
        let (title, label) = if let UpdateStatus::Failed(message) = &software.status {
            (message.as_str(), "Try Again")
        } else if found.firmware.as_ref().is_some_and(|items| !items.is_empty()) {
            ("Keep this device plugged in during firmware updates.", "Update All")
        } else {
            ("Install available updates", "Update All")
        };
        let install = model.clone();
        let update = button("update-all", label).accent().tab_stop(!busy).disabled(busy).on_click(
            move |_: &ClickEvent, _, cx| {
                install.update(cx, Model::install);
            },
        );
        rows.push(action(prefs::row("install-row".into(), title.to_owned()), update, narrow, cx));
    }
    rows.push(schedule);
    for fw in found.firmware.iter().flatten() {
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
    for (index, update) in found.software.iter().flatten().enumerate() {
        let version = versions(update.from.as_deref().unwrap_or_default(), update.to.as_deref().unwrap_or_default());
        let refusal = found.refused.iter().find(|(offer, _)| offer == &update.offer).map(|(_, why)| why.to_string());
        let kind = if update.together { "System" } else { "App" };
        rows.push(
            prefs::row(format!("software-{index}"), update.name.clone())
                .icon(Icon::symbolic(
                    if update.together { "computer-symbolic" } else { "application-x-executable-symbolic" },
                    Icon::Settings,
                ))
                .help([format!("{kind} · {version}")])
                .help(refusal)
                .build(cx),
        );
    }
    Some(prefs::group(Some(heading.into())).rows(rows))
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
