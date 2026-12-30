//! The apps that may record the screen without asking again, as the portal's frontend remembers them. One thread talks to
//! the store that it has for that.

use std::{collections::HashMap, thread};

use async_channel::{Receiver, Sender};
use nd::prelude::*;
use zbus::{
    Connection,
    export::ordered_stream::OrderedStreamExt,
    proxy,
    zvariant::{OwnedValue, Structure, Value},
};

use crate::{Model, News, bar::picture, prefs};

/// The table of the store that is about recording the screen.
const TABLE: &str = "screencast";
/// Who wrote what an app may record, and how: the portal of this desktop.
const FROM: (&str, u32) = ("dwerg", 3);
/// What the portal writes of a share that ends with its app.
const WHILE_IT_RUNS: u32 = 1;

#[proxy(
    interface = "org.freedesktop.impl.portal.PermissionStore",
    default_service = "org.freedesktop.impl.portal.PermissionStore",
    default_path = "/org/freedesktop/impl/portal/PermissionStore",
    gen_blocking = false
)]
trait Store {
    fn list(&self, table: &str) -> zbus::Result<Vec<String>>;

    fn lookup(&self, table: &str, id: &str) -> zbus::Result<(HashMap<String, Vec<String>>, OwnedValue)>;

    fn delete(&self, table: &str, id: &str) -> zbus::Result<()>;

    #[zbus(signal)]
    fn changed(
        &self,
        table: &str,
        id: &str,
        deleted: bool,
        data: Value<'_>,
        permissions: HashMap<String, Vec<String>>,
    ) -> zbus::Result<()>;
}

/// Something that an app may record.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Recorded {
    /// A display, by its name.
    Display(String),
    /// A window, by the id of its app.
    Window(String),
}

/// What an app may record without asking.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Share {
    /// What the store has it under.
    pub id: String,
    /// The id of the app.
    pub app: String,
    /// Whether that ends when the app does.
    pub ends_with_app: bool,
    /// What it may record.
    pub of: Vec<Recorded>,
}

/// Something for the thread.
#[derive(Debug)]
pub(crate) enum Order {
    /// Look what there is.
    Look,
    /// Have an app ask again, by the id of its share.
    Forget(String),
}

/// Tells of the shares from now on.
pub(crate) fn follow(news: Sender<News>) -> Sender<Order> {
    let (orders, asked) = async_channel::unbounded();
    let looks = orders.clone();
    let run = move || {
        if let Err(error) = async_io::block_on(work(looks, &asked, &news)) {
            tracing::warn!("nothing is known of the apps that may record the screen: {error}");
        }
    };
    if let Err(error) = thread::Builder::new().name("shares".into()).spawn(run) {
        tracing::error!("nothing is known of the apps that may record the screen: {error}");
    }
    orders
}

async fn work(looks: Sender<Order>, asked: &Receiver<Order>, news: &Sender<News>) -> zbus::Result<()> {
    let bus = Connection::session().await?;
    let store = StoreProxy::new(&bus).await?;
    // Before the first look, or what changes in between is not seen.
    let mut changes = store.receive_changed_with_args(&[(0, TABLE)]).await?;
    looks.send(Order::Look).await.ok();
    let hears = async move {
        while changes.next().await.is_some() {
            looks.send(Order::Look).await.ok();
        }
    };
    let _hears = bus.executor().spawn(hears, "shares");
    while let Ok(order) = asked.recv().await {
        if let Order::Forget(id) = order
            && let Err(error) = store.delete(TABLE, &id).await
        {
            tracing::warn!("an app can record the screen still: {error}");
            news.send(News::StillShares(id)).await.ok();
            continue;
        }
        news.send(News::Shares(shares(&store).await?)).await.ok();
    }
    Ok(())
}

async fn shares(store: &StoreProxy<'_>) -> zbus::Result<Vec<Share>> {
    // There is no table before the first share.
    let ids = store.list(TABLE).await.unwrap_or_default();
    let mut all = Vec::new();
    for id in ids {
        // It can be gone since.
        let Ok((_, data)) = store.lookup(TABLE, &id).await else { continue };
        all.extend(share(id, data));
    }
    all.sort_by(|one, other| (&one.app, &one.id).cmp(&(&other.app, &other.id)));
    Ok(all)
}

/// What is said in the store, if the portal of this desktop wrote it.
fn share(id: String, data: OwnedValue) -> Option<Share> {
    let (vendor, format, what) = <(String, u32, OwnedValue)>::try_from(structure(data)?).ok()?;
    if (vendor.as_str(), format) != FROM {
        return None;
    }
    let (app, lasts, all) =
        <(String, u32, Vec<(String, String, String, String, String)>)>::try_from(structure(what)?).ok()?;
    let recorded = |(kind, first, second, _, connector): (String, String, String, String, String)| match &*kind {
        "display" => {
            let name = [first, second].join(" ").trim().to_owned();
            Some(Recorded::Display(if name.is_empty() { connector } else { name }))
        }
        "window" => Some(Recorded::Window(second)),
        _ => None,
    };
    Some(Share { id, app, ends_with_app: lasts == WHILE_IT_RUNS, of: all.into_iter().filter_map(recorded).collect() })
}

/// A value is one of any type at times.
fn structure(value: OwnedValue) -> Option<Structure<'static>> {
    let value = match Value::from(value) {
        Value::Value(own) => *own,
        own => own,
    };
    Structure::try_from(value).ok()
}

/// The apps that may record the screen, each with what it may record and a button that has it ask again.
pub fn group(model: &Entity<Model>, cx: &App) -> prefs::Group {
    let state = model.read(cx);
    let name = |id: &str| if id.is_empty() { "Unknown App".to_owned() } else { state.name_of(id) };
    let row = |share: &Share| {
        let said = share.of.iter().map(|one| match one {
            Recorded::Display(display) => format!("Display: {display}"),
            Recorded::Window(app) => format!("Window: {}", name(app)),
        });
        let mut help: Vec<_> = said.collect();
        if share.ends_with_app {
            help.push("Until the app closes".to_owned());
        }
        if state.still_shares() == Some(&share.id) {
            help.push("It couldn’t be removed. Try again.".to_owned());
        }
        let (label, of, id) = (name(&share.app), model.clone(), share.id.clone());
        let remove = icon_button(format!("share-{id}"), Icon::Trash)
            .tooltip(format!("Remove {label}"))
            .focusable()
            .on_click(move |_: &ClickEvent, _, cx| of.update(cx, |model, cx| model.forget_share(&id, cx)));
        prefs::row(format!("share-{}-row", share.id), label)
            .before(state.program(&share.app).and_then(picture))
            .help(help)
            .control(remove)
            .build(cx)
    };
    let rows: Vec<_> = state.shares().iter().map(row).collect();
    prefs::group(Some("Screen Sharing".into()))
        .rows(rows)
        .below(Some("These apps can share the screen without asking."))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_share_is_read_as_the_portal_writes_it() {
        let text = |all: [&str; 5]| <(String, String, String, String, String)>::from(all.map(str::to_owned));
        let all = vec![
            text(["display", "Dell", "U2720Q", "1", "DP-1"]),
            text(["display", "", "", "", "HDMI-A-1"]),
            text(["window", "5", "org.gimp.GIMP", "", ""]),
        ];
        let data = |vendor: &str, format: u32| {
            let what = Value::from(("org.obs".to_owned(), 1_u32, all.clone()));
            Value::from((vendor.to_owned(), format, what)).try_into().unwrap()
        };
        let of = vec![
            Recorded::Display("Dell U2720Q".into()),
            Recorded::Display("HDMI-A-1".into()),
            Recorded::Window("org.gimp.GIMP".into()),
        ];
        let wanted = Share { id: "1".into(), app: "org.obs".into(), ends_with_app: true, of };
        assert_eq!(share("1".into(), data("dwerg", 3)), Some(wanted));
        assert_eq!(share("1".into(), data("GNOME", 1)), None);
    }
}
