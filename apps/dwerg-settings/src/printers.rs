//! CUPS snapshots and driverless discovery live only while their page is visible.
use std::{sync::Arc, time::Duration};

use async_channel::{Receiver, Sender};
use dwerg_services::printers::{Cups, Error, Found, Job, JobState, Printer, State, Trouble};
use dwerg_settings::Page;
use nd::prelude::*;

use super::{Shown, View, prefs};

/// One request to the print server.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PrintRequest {
    /// Refresh the list and the active jobs.
    Read,
    /// Add a printer from discovery or a typed address.
    Add(Found),
    /// Change the machine default.
    Default(String),
    /// Send a test page.
    Test(String),
    /// Cancel an active job.
    Cancel(i32),
    /// Delete a queue after confirmation.
    Remove(String),
}

/// What is visible to the current user.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct PrintState {
    /// Installed queues.
    pub printers: Vec<Printer>,
    /// Active jobs.
    pub jobs: Vec<Job>,
}

impl PrintRequest {
    async fn run(&mut self, server: Option<Server>) -> Result<PrintState, Error> {
        let cups = Cups::default();
        match (&*self, &server) {
            (Self::Read, _) => {}
            (request, Some(send)) => drop(send(request.clone())?),
            (Self::Add(found), None) => drop(cups.add(found).await?),
            (Self::Default(name), None) => cups.set_default(name).await?,
            (Self::Test(name), None) => {
                cups.print_test_page(name).await?;
            }
            (Self::Cancel(id), None) => cups.cancel(*id).await?,
            (Self::Remove(name), None) => cups.remove(name).await?,
        }
        // A failed refresh must not repeat a successful Add or print a second test page.
        *self = Self::Read;
        if let Some(send) = server {
            return send(self.clone());
        }
        let printers = cups.printers().await?;
        let jobs = if printers.is_empty() { Vec::new() } else { cups.queue(None).await? };
        Ok(PrintState { printers, jobs })
    }
}

type Server = Arc<dyn Fn(PrintRequest) -> Result<PrintState, Error> + Send + Sync>;

#[derive(Default)]
pub(super) struct Printing {
    server: Option<Server>,
    state: Option<PrintState>,
    error: Option<(Error, PrintRequest)>,
    busy: bool,
    visible: bool,
    visit: u64,
    request: u64,
    discovery: u64,
    discovering: Option<Sender<()>>,
    nearby: Vec<Found>,
    discovery_failed: bool,
}

impl Printing {
    pub(super) fn retry_address(&self) -> Option<&str> {
        match &self.error {
            Some((_, PrintRequest::Add(found))) if Found::at(&found.uri).is_some() => Some(&found.uri),
            _ => None,
        }
    }

    fn missing(&self) -> bool {
        matches!(self.error, Some((Error::Missing, _)))
    }

    fn failed_action(&self) -> bool {
        self.error.as_ref().is_some_and(|(_, request)| *request != PrintRequest::Read)
    }

    fn retry_here(&self, shown: &Shown) -> bool {
        let Some((error, request)) = &self.error else { return false };
        if *error == Error::AlreadyAdded {
            return *shown == Shown::AddPrinter;
        }
        match (request, shown) {
            (PrintRequest::Read, _) | (PrintRequest::Add(_), Shown::AddPrinter | Shown::Page(_)) => true,
            (
                PrintRequest::Default(id) | PrintRequest::Test(id) | PrintRequest::Remove(id),
                Shown::Printer(name, _),
            ) => id == name,
            (PrintRequest::Cancel(id), Shown::Printer(name, _)) => self
                .state
                .as_ref()
                .is_some_and(|state| state.jobs.iter().any(|job| job.id == *id && job.printer == *name)),
            _ => false,
        }
    }
}

fn status(printer: &Printer) -> String {
    let mut parts = vec![match printer.state {
        State::Idle => "Idle",
        State::Printing => "Printing",
        State::Stopped => "Stopped",
    }];
    if !printer.accepts {
        parts.push("Not accepting jobs");
    }
    parts.extend(printer.troubles.iter().map(|what| match what {
        Trouble::NoPaper => "Out of paper",
        Trouble::LittlePaper => "Paper low",
        Trouble::NoInk => "Out of ink or toner",
        Trouble::LittleInk => "Ink or toner low",
        Trouble::Jam => "Paper jam",
        Trouble::Open => "Cover open",
        Trouble::NoTray => "Tray missing",
        Trouble::WasteFull => "Waste container full",
        Trouble::Offline => "Offline",
    }));
    parts.join(" · ")
}

fn printer_icon() -> Icon {
    Icon::symbolic("printer-symbolic", Icon::Inbox)
}

fn listen(view: WeakEntity<View>, visit: u64, receiver: Receiver<Vec<Found>>) {
    nd::system::spawn(async move { (receiver.recv().await, receiver) }, move |(result, receiver), cx| {
        let Ok(found) = result else { return };
        let _ = view.update(cx, |view, cx| {
            if view.printing.discovery == visit && view.printing.discovering.is_some() {
                view.printing.nearby = found;
                cx.notify();
                listen(cx.weak_entity(), visit, receiver);
            }
        });
    });
}

impl View {
    /// Supplies a print server and the printers it can discover.
    pub fn offer_printing(
        &mut self,
        server: impl Fn(PrintRequest) -> Result<PrintState, Error> + Send + Sync + 'static,
        nearby: Vec<Found>,
        cx: &mut Context<Self>,
    ) {
        self.printing = Printing { server: Some(Arc::new(server)), nearby, ..Default::default() };
        cx.notify();
    }

    pub(super) fn visit_printing(&mut self, visible: bool, cx: &mut Context<Self>) {
        let printing = &mut self.printing;
        let here = visible && self.shown.page() == Some(Page::Printers.id());
        let adding = here && self.shown == Shown::AddPrinter;
        if !here || (!printing.missing() && !printing.retry_here(&self.shown)) {
            printing.error = None;
        }
        if !adding && printing.discovering.take().is_some() {
            printing.nearby.clear();
            printing.discovery_failed = false;
        }
        if here != printing.visible {
            printing.visible = here;
            printing.visit += 1;
            if here {
                self.print_request(PrintRequest::Read, cx);
            }
        }
        let printing = &mut self.printing;
        if adding && printing.server.is_none() && printing.discovering.is_none() {
            let (stop, closed) = async_channel::bounded::<()>(1);
            let (send, receive) = async_channel::unbounded();
            printing.discovering = Some(stop);
            printing.discovery += 1;
            let visit = printing.discovery;
            listen(cx.weak_entity(), visit, receive);
            let view = cx.weak_entity();
            nd::system::spawn(
                async move {
                    let cups = Cups::default();
                    let discover = cups.discover(move |found| {
                        let _ = send.try_send(found);
                    });
                    futures_lite::future::or(discover, async {
                        let _ = closed.recv().await;
                        Ok(())
                    })
                    .await
                },
                move |result, cx| {
                    if result.is_err() {
                        let _ = view.update(cx, |view, cx| {
                            if view.printing.discovery == visit {
                                view.printing.discovery_failed = true;
                                cx.notify();
                            }
                        });
                    }
                },
            );
        }
    }

    fn print_request(&mut self, mut request: PrintRequest, cx: &mut Context<Self>) {
        let read = request == PrintRequest::Read;
        if self.printing.busy {
            return;
        }
        self.printing.busy = !read;
        if !read {
            self.printing.error = None;
            cx.notify();
        }
        let view = cx.weak_entity();
        let server = self.printing.server.clone();
        let shown = self.shown.clone();
        let back = matches!(request, PrintRequest::Remove(_) | PrintRequest::Add(_));
        let visit = self.printing.visit;
        self.printing.request += 1;
        let sequence = self.printing.request;
        nd::system::spawn(
            async move { request.run(server).await.map_err(|error| (error, request)) },
            move |result, cx| {
                let _ = view.update(cx, |view, cx| {
                    let printing = &mut view.printing;
                    if !read {
                        printing.busy = false;
                    }
                    if printing.visit != visit || sequence != printing.request {
                        if !read && printing.visible {
                            view.print_request(PrintRequest::Read, cx);
                        }
                        return;
                    }
                    let mut changed = !read;
                    if back && view.shown == shown && matches!(result, Ok(_) | Err((_, PrintRequest::Read))) {
                        view.shown = Shown::Page(Page::Printers.id());
                    }
                    match result {
                        Ok(state) => {
                            changed |= printing.state.as_ref() != Some(&state);
                            printing.state = Some(state);
                            if !printing.failed_action() || printing.missing() {
                                changed |= printing.error.take().is_some();
                            }
                        }
                        Err(_) if read && printing.failed_action() => {}
                        Err(error) => {
                            changed |= printing.error.as_ref() != Some(&error);
                            printing.error = Some(error);
                        }
                    }
                    if changed {
                        cx.notify();
                    }
                    if printing.server.is_none() && !printing.missing() {
                        let weak = cx.weak_entity();
                        nd::system::spawn(async_io::Timer::after(Duration::from_secs(5)), move |_, cx| {
                            let _ = weak.update(cx, |view, cx| {
                                if view.printing.visit == visit
                                    && view.printing.visible
                                    && view.printing.request == sequence
                                {
                                    view.print_request(PrintRequest::Read, cx);
                                }
                            });
                        });
                    }
                });
            },
        );
    }

    fn print_error(&self, cx: &Context<Self>) -> Vec<prefs::Group> {
        let Some((error, request)) = &self.printing.error else { return Vec::new() };
        let row = if *error == Error::Missing {
            prefs::row("cups-missing".into(), "CUPS is not installed or running.")
        } else if *error == Error::AlreadyAdded {
            prefs::row("print-error".into(), error.to_string())
        } else {
            let retry = button("retry-printing", "Try Again").focusable().on_click(cx.listener(
                |view, _: &ClickEvent, _, cx| {
                    if let Some((_, request)) = view.printing.error.take() {
                        view.print_request(request, cx);
                        cx.notify();
                    }
                },
            ));
            let row = match error {
                Error::Refused => prefs::row("print-error".into(), "Printer access denied."),
                Error::NoReply if matches!(request, PrintRequest::Test(_)) => {
                    prefs::row("print-error".into(), "The test page may already have been sent.")
                        .help([error.to_string()])
                }
                _ if *request == PrintRequest::Read => {
                    prefs::row("print-error".into(), "Couldn’t Refresh Printers").help([error.to_string()])
                }
                _ => prefs::row("print-error".into(), "Couldn’t Complete Printer Request").help([error.to_string()]),
            };
            let row = match request {
                PrintRequest::Add(found) => row.help([format!("Try again with {}", found.uri)]),
                _ => row,
            };
            row.control(retry)
        };
        vec![prefs::group(None).rows([row.build(cx)])]
    }

    pub(super) fn printers(&self, cx: &Context<Self>) -> AnyElement {
        let page = |groups: Vec<prefs::Group>| {
            prefs::page("printers".into(), self.is_narrow, groups.into_iter().map(|group| group.build(cx)).collect())
        };
        let mut groups = self.print_error(cx);
        if self.printing.missing() {
            return page(groups);
        }
        let Some(state) = &self.printing.state else {
            if groups.is_empty() {
                groups.push(
                    prefs::group(None).rows([prefs::row("reading-printers".into(), "Looking for Printers…").build(cx)]),
                );
            }
            return page(groups);
        };
        let add = button("add-printer", "Add Printer…")
            .focusable()
            .on_click(cx.listener(|view, _: &ClickEvent, window, cx| view.show(Shown::AddPrinter, window, cx)));
        if state.printers.is_empty() && groups.is_empty() {
            return status_page("No Printers Found")
                .icon(printer_icon())
                .description("Search nearby or add a printer by its address.")
                .child(add.accent())
                .into_any_element();
        }
        if state.printers.is_empty() {
            let empty = prefs::row("no-printers".into(), "No Printers Found")
                .help(["Search nearby or add a printer by its address.".to_owned()])
                .control(add)
                .build(cx);
            groups.push(prefs::group(None).rows([empty]));
            return page(groups);
        }
        let rows = state.printers.iter().map(|printer| {
            let to = Shown::Printer(printer.name.clone(), printer.label.clone());
            let page = to.clone();
            let open = icon_button(format!("printer-{}", printer.name), Icon::ChevronRight)
                .tooltip(format!("Open {}", printer.label))
                .focusable()
                .on_click(cx.listener(move |view, _: &ClickEvent, window, cx| view.show(page.clone(), window, cx)));
            let weak = cx.weak_entity();
            prefs::row(format!("printer-{}-row", printer.name), printer.label.clone())
                .icon(printer_icon())
                .help([status(printer)])
                .note(printer.is_default.then_some("Default"))
                .control(open)
                .on_press(move |window, cx| {
                    let _ = weak.update(cx, |view, cx| view.show(to.clone(), window, cx));
                })
                .build(cx)
        });
        groups.push(prefs::group(Some("Printers".into())).beside(Some(add.into_any_element())).rows(rows));
        page(groups)
    }

    pub(super) fn add_printer(&self, cx: &Context<Self>) -> Vec<prefs::Group> {
        let mut groups = self.print_error(cx);
        if self.printing.missing() {
            return groups;
        }
        let input = self.address.read(cx).text();
        let found = Found::at(input);
        let invalid = !input.trim().is_empty() && found.is_none();
        let add = self.add_found("add-address".into(), found, cx);
        let field = text_field("printer-address")
            .bind(&self.address)
            .label("Printer Address")
            .placeholder("Name, IP address or IPP URL")
            .on_submit(cx.listener(|view, event: &TextSubmitted, _, cx| {
                if let Some(found) = Found::at(&event.text) {
                    view.print_request(PrintRequest::Add(found), cx);
                }
            }));
        let line = h_flex().items_center().gap(px(12.)).child(div().flex_1().min_w_0().child(field)).child(add);
        let row = prefs::row("address-row".into(), "Printer Address")
            .help(invalid.then(|| "Enter a host name, IP address or IPP URL.".into()))
            .below(line.into_any_element());
        groups.push(prefs::group(None).rows([row.build(cx)]));
        let mut nearby = prefs::group(Some("Nearby Printers".into()));
        if self.printing.nearby.is_empty() {
            let title = if self.printing.discovery_failed { "Discovery Unavailable" } else { "No Printers Found" };
            nearby = nearby.rows([prefs::row("none-nearby".into(), title).dimmed(true).build(cx)]);
        }
        groups.push(nearby.rows(self.printing.nearby.iter().enumerate().map(|(index, found)| {
            let add = self.add_found(format!("add-found-{index}"), Some(found.clone()), cx);
            let place = if found.place.is_empty() { &found.model } else { &found.place };
            prefs::row(format!("found-{index}"), found.name.clone())
                .icon(printer_icon())
                .help((!place.is_empty()).then(|| place.clone()))
                .control(add)
                .build(cx)
        })));
        groups
    }

    fn add_found(&self, id: String, found: Option<Found>, cx: &Context<Self>) -> Button {
        let disabled = found.is_none() || self.printing.busy;
        button(id, "Add").tab_stop(!disabled).disabled(disabled).on_click(cx.listener(
            move |view, _: &ClickEvent, _, cx| {
                if let Some(found) = &found {
                    view.print_request(PrintRequest::Add(found.clone()), cx);
                }
            },
        ))
    }

    pub(super) fn queue(&self, name: &str, cx: &Context<Self>) -> Vec<prefs::Group> {
        let mut groups = self.print_error(cx);
        if self.printing.missing() {
            return groups;
        }
        let Some(state) = &self.printing.state else { return groups };
        let Some(printer) = state.printers.iter().find(|printer| printer.name == name) else {
            groups.push(prefs::group(None).rows([prefs::row("printer-gone".into(), "Printer Removed").build(cx)]));
            return groups;
        };
        let busy = self.printing.busy;
        let mut info = prefs::row("printer-status".into(), printer.label.clone())
            .icon(printer_icon())
            .help([status(printer)])
            .note(printer.is_default.then_some("Default"));
        if !printer.is_default {
            let id = name.to_owned();
            info = info.control(button("make-default", "Make Default").tab_stop(!busy).disabled(busy).on_click(
                cx.listener(move |view, _: &ClickEvent, _, cx| {
                    view.print_request(PrintRequest::Default(id.clone()), cx)
                }),
            ));
        }
        let levels = printer.levels.iter().enumerate().map(|(index, level)| {
            prefs::row(format!("ink-{index}"), level.name.clone()).note(Some(format!("{}%", level.left))).build(cx)
        });
        groups.push(prefs::group(None).rows([info.build(cx)]).rows(levels));
        let mut rows = Vec::new();
        for job in state.jobs.iter().filter(|job| job.printer == name) {
            let id = job.id;
            let label = job.name.clone().unwrap_or_else(|| format!("Job {id}"));
            let state = match job.state {
                JobState::Waiting => "Waiting",
                JobState::Printing => "Printing",
                JobState::Held => "Held",
                JobState::Stopped => "Stopped",
                JobState::Failed | JobState::Done | JobState::Cancelled => continue,
            };
            let mut row = prefs::row(format!("job-{id}"), label).subtitle(state);
            if job.is_own {
                let cancel = button(format!("cancel-job-{id}"), "Cancel").tab_stop(!busy).disabled(busy).on_click(
                    cx.listener(move |view, _: &ClickEvent, _, cx| view.print_request(PrintRequest::Cancel(id), cx)),
                );
                row = row.control(cancel);
            }
            rows.push(row.build(cx));
        }
        if rows.is_empty() {
            rows.push(prefs::row("empty-queue".into(), "No Active Jobs").dimmed(true).build(cx));
        }
        groups.push(prefs::group(Some("Print Queue".into())).rows(rows));
        let id = name.to_owned();
        let disabled = busy || !printer.accepts;
        let test = button("test-page", "Print Test Page").tab_stop(!disabled).disabled(disabled).on_click(
            cx.listener(move |view, _: &ClickEvent, _, cx| view.print_request(PrintRequest::Test(id.clone()), cx)),
        );
        let (id, label) = (name.to_owned(), printer.label.clone());
        let view = cx.weak_entity();
        let remove = button("remove-printer", "Remove…").tab_stop(!busy).disabled(busy).on_click(
            move |_: &ClickEvent, window, cx| {
                let (weak, id) = (view.clone(), id.clone());
                window.confirm(
                    cx,
                    format!("Remove “{label}”?"),
                    Some("This also cancels all jobs in its queue.".into()),
                    "Remove",
                    move |yes, cx| {
                        if yes {
                            let _ = weak.update(cx, |view, cx| view.print_request(PrintRequest::Remove(id), cx));
                        }
                    },
                );
            },
        );
        let actions = h_flex().justify_center().gap(px(12.)).child(test).child(remove);
        groups.push(prefs::group(None).above(actions.into_any_element()));
        groups
    }
}
