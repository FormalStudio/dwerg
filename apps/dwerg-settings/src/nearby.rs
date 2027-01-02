//! AirDrop and Quick Share. All of it is PolyDrop's own, and nothing is kept here.

use std::thread;

use async_channel::{Receiver, Sender};
pub use dwerg_services::nearby::{Change, Now, Protocol, Sharing};
use dwerg_services::{bus, nearby};
use nd::prelude::*;

use crate::{Model, News, prefs};

/// The group, for whoever wants to come to it.
pub const SHARING: &str = "nearby-sharing";
const NAME: &str = "nearby-name";
const FOLDER: &str = "nearby-folder";

/// Tells of it from now on, and changes what is wanted.
pub(crate) fn follow(news: Sender<News>) -> Sender<Change> {
    let (wants, wanted) = async_channel::unbounded();
    let run = move || {
        if let Err(error) = async_io::block_on(work(wanted, &news)) {
            tracing::warn!("nothing is known of PolyDrop: {}", bus::name_of(&error));
        }
    };
    if let Err(error) = thread::Builder::new().name("nearby".into()).spawn(run) {
        tracing::error!("nothing is known of PolyDrop: {error}");
    }
    wants
}

async fn work(wanted: Receiver<Change>, news: &Sender<News>) -> zbus::Result<()> {
    let bus = zbus::Connection::session().await?;
    let (tells, told) = async_channel::unbounded();
    let passes = async {
        while let Ok((now, wrong)) = told.recv().await {
            news.send(News::Nearby(now, wrong)).await.ok();
        }
        Ok(())
    };
    futures_lite::future::or(nearby::settings(&bus, wanted, tells), passes).await
}

/// A switch for each of them, the computer's name and the folder for what comes. Nothing without PolyDrop.
pub fn group(model: &Entity<Model>, is_marked: bool, cx: &App) -> prefs::Group {
    let (now, wrong) = model.read(cx).nearby();
    let wrong = wrong.map(ToOwned::to_owned);
    let rows = match now {
        Now::Absent => return prefs::group(None),
        // It starts when the page is shown, which is over in a moment.
        Now::Rests => match wrong {
            Some(wrong) => vec![prefs::row("nearby-trouble-row".into(), wrong).dimmed(true).build(cx)],
            None => return prefs::group(None),
        },
        Now::Unsupported => {
            let says = "This version of PolyDrop is not supported";
            vec![prefs::row("nearby-trouble-row".into(), says).dimmed(true).build(cx)]
        }
        Now::Runs(sharing) => rows(sharing, wrong, model, cx),
    };
    prefs::group(Some("Nearby Sharing".into())).rows(rows).target(format!("{SHARING}-row"), is_marked)
}

fn rows(sharing: &Sharing, wrong: Option<String>, model: &Entity<Model>, cx: &App) -> Vec<AnyElement> {
    let mut rows: Vec<_> = Protocol::ALL.into_iter().map(|protocol| side(protocol, sharing, model, cx)).collect();
    let (of, was) = (model.clone(), sharing.name.clone());
    let name = text_field(NAME).text(sharing.name.clone()).label("Name").w(px(220.)).on_end_editing(
        move |to: &TextEditingEnded, _, cx| {
            if *to.text != *was {
                of.update(cx, |model, cx| model.change_nearby(Change::Name(to.text.trim().to_owned()), cx));
            }
        },
    );
    rows.push(prefs::row(format!("{NAME}-row"), "Name").control(name).build(cx));
    let of = model.clone();
    let choose = button(FOLDER, "Choose…").tooltip("Choose Folder").on_click(move |_: &ClickEvent, window, cx| {
        let of = of.clone();
        let dialog = OpenDialog::directory().title("Choose a Folder for Received Files").prompt("Choose");
        dwerg_setup_ui::chooser::open(FOLDER, window, cx, dialog, move |chosen, cx| {
            // PolyDrop takes a text, so it can have no folder that is none.
            if let Some(folder) = chosen.and_then(|folder| folder.into_os_string().into_string().ok()) {
                of.update(cx, |model, cx| model.change_nearby(Change::Folder(folder), cx));
            }
        });
    });
    let help = dwerg_setup_ui::chooser::error(FOLDER, cx);
    let folder = prefs::row(format!("{FOLDER}-row"), "Save Files To").subtitle(sharing.folder.clone());
    rows.push(folder.help(help).control(choose).build(cx));
    rows.extend(wrong.map(|wrong| prefs::row("nearby-trouble-row".into(), wrong).dimmed(true).build(cx)));
    rows
}

/// A protocol has its switch, or says why it cannot run here.
fn side(protocol: Protocol, sharing: &Sharing, model: &Entity<Model>, cx: &App) -> AnyElement {
    let (id, devices) = match protocol {
        Protocol::AirDrop => ("nearby-airdrop", "Apple devices"),
        Protocol::QuickShare => ("nearby-quick-share", "Android and Windows devices"),
    };
    let side = sharing.of(protocol);
    let row = prefs::row(format!("{id}-row"), protocol.name());
    if let Some(why) = &side.lacks {
        return row.help([why.clone()]).dimmed(true).build(cx);
    }
    let of = model.clone();
    let control = switch(id).label(protocol.name()).checked(side.is_on).on_toggle(move |to: &Toggled, _, cx| {
        let change = Change::Use(protocol, to.checked);
        of.update(cx, |model, cx| model.change_nearby(change, cx));
    });
    row.help([devices.to_owned()]).control(control).build(cx)
}
