//! Kimpanel's lookup table. The framework owns the conversion and the selection.

use async_channel::Sender;
use dwerg_protocol::client::dwerg_desktop_v1::FieldState;
use dwerg_services::bus::{Inbox, hear_from};
use dwerg_ui::gpui::{
    App, AppContext, Context, Entity, InteractiveElement, IntoElement, ParentElement, Render, Role, SharedString,
    StatefulInteractiveElement, Styled, Window, div, px, size,
};
use zbus::{
    Connection, MatchRule,
    fdo::DBusProxy,
    interface,
    message::{Body, Header, Type},
};

use crate::{
    look::Look,
    model::Desktop,
    surface::{self, Purpose, Surface, SurfaceOptions},
};

const SENDER: &str = "org.kde.kimpanel.inputmethod";
const PANEL: &str = "org.kde.impanel";
const PATH: &str = "/org/kde/impanel";

#[derive(Default)]
pub(super) struct Panel(Option<Entity<List>>);

#[derive(Default)]
struct Table {
    visible: bool,
    entries: Vec<(String, String)>,
    index: i32,
    previous: bool,
    next: bool,
}

impl Table {
    fn read(body: &Body) -> Option<Self> {
        type Call = (Vec<String>, Vec<String>, Vec<String>, bool, bool, i32, i32);
        let (labels, texts, _, previous, next, index, _): Call = body.deserialize().ok()?;
        let entries: Vec<_> = texts
            .into_iter()
            .take(32)
            .enumerate()
            .map(|(i, text)| {
                let label = labels.get(i).map_or_else(|| (i + 1).to_string(), |s| s.chars().take(12).collect());
                (label, text.chars().take(256).collect())
            })
            .collect();
        Some(Self { visible: !entries.is_empty(), entries, index, previous, next })
    }

    fn take_in(&mut self, message: Message) {
        match message {
            Message::List(table) => *self = table,
            Message::Show(show) => self.visible = show,
            Message::Cursor(index) => self.index = index,
        }
    }
}

enum Message {
    List(Table),
    Show(bool),
    Cursor(i32),
}

/// Answers the calls. [`Says`] is what reads them.
struct Input;

#[interface(name = "org.kde.impanel2")]
impl Input {
    #[allow(clippy::too_many_arguments, reason = "Kimpanel's D-Bus signature")]
    async fn set_lookup_table(
        &self,
        _labels: Vec<String>,
        _texts: Vec<String>,
        _attributes: Vec<String>,
        _previous: bool,
        _next: bool,
        _index: i32,
        _layout: i32,
        #[zbus(connection)] bus: &Connection,
        #[zbus(header)] header: Header<'_>,
    ) -> zbus::fdo::Result<()> {
        let owner = DBusProxy::new(bus).await?.get_name_owner(SENDER.try_into().map_err(zbus::Error::from)?).await?;
        if !header.sender().is_some_and(|sender| *sender == *owner) {
            return Err(zbus::fdo::Error::AccessDenied("Not the current input method".into()));
        }
        Ok(())
    }
}

/// The list, whether it is shown and which entry is chosen, as the input method said last.
///
/// The list comes by a call and the rest by signals. All of it is read from one stream, because a change of input method
/// takes away the list before it and not the one after it, and only the order of the bus tells which is which.
#[derive(Default)]
struct Says {
    list: Option<Table>,
    show: Option<bool>,
    cursor: Option<i32>,
}

impl Inbox for Says {
    fn put(&mut self, message: &zbus::Message) {
        let body = message.body();
        match message.header().member().map(|member| member.as_str()) {
            // What another input method had to choose from has gone with it.
            Some("NameOwnerChanged") => *self = Self { list: Some(Table::default()), ..Self::default() },
            Some("SetLookupTable") => {
                if let Some(list) = Table::read(&body) {
                    *self = Self { list: Some(list), ..Self::default() };
                }
            }
            Some("ShowLookupTable") => self.show = body.deserialize().ok().or(self.show),
            Some("UpdateLookupTableCursor") => self.cursor = body.deserialize().ok().or(self.cursor),
            _ => {}
        }
    }
}

impl Says {
    fn take(&mut self) -> Option<Message> {
        let list = self.list.take().map(Message::List);
        list.or_else(|| self.show.take().map(Message::Show)).or_else(|| self.cursor.take().map(Message::Cursor))
    }
}

async fn listen(bus: &Connection, tx: Sender<Message>) -> zbus::Result<()> {
    bus.object_server().at(PATH, Input).await?;
    let rule = MatchRule::builder().msg_type(Type::Signal).sender(SENDER)?.path("/kimpanel")?.interface(SENDER)?;
    let calls = MatchRule::builder().msg_type(Type::MethodCall).path(PATH)?.interface("org.kde.impanel2")?;
    let calls = calls.member("SetLookupTable")?;
    let mut says = hear_from(bus, SENDER, [rule.build(), calls.build()], Says::default()).await?;
    bus.request_name(PANEL).await?;
    bus.emit_signal(None::<&str>, PATH, PANEL, "PanelCreated", &()).await?;
    while let Some(msg) = says.next_of(Says::take).await {
        if tx.send(msg).await.is_err() {
            break;
        }
    }
    Ok(())
}

struct List {
    desktop: Entity<Desktop>,
    bus: Option<Connection>,
    surface: Option<Surface>,
    output: Option<u32>,
    table: Table,
    start: usize,
    count: usize,
}

impl Panel {
    pub fn start(desktop: &Entity<Desktop>, cx: &mut App) -> Self {
        let list = cx.new(|_| List {
            desktop: desktop.clone(),
            bus: None,
            surface: None,
            output: None,
            table: Table::default(),
            start: 0,
            count: 0,
        });
        let (tx, rx) = async_channel::bounded(16);
        let to = list.downgrade();
        cx.spawn(async move |cx| {
            let Ok(bus) = Connection::session().await else { return };
            to.update(cx, |list, _| list.bus = Some(bus.clone())).ok();
            cx.background_spawn(async move {
                if let Err(error) = listen(&bus, tx).await {
                    tracing::debug!("no candidate panel: {error}");
                }
            })
            .detach();
            while let Ok(msg) = rx.recv().await {
                if to
                    .update(cx, |list, cx| {
                        list.table.take_in(msg);
                        list.show(cx);
                    })
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
        Self(Some(list))
    }

    pub fn field(&self, field: Option<(FieldState, u32, Purpose)>, cx: &mut App) {
        if let Some(list) = &self.0 {
            list.update(cx, |list, cx| {
                list.output = field
                    .filter(|(_, _, purpose)| !matches!(purpose, Purpose::Password | Purpose::Pin))
                    .map(|(_, output, _)| output);
                list.table = Table::default();
                list.show(cx);
            });
        }
    }
}

impl List {
    fn show(&mut self, cx: &mut Context<Self>) {
        if !self.table.visible || self.table.entries.is_empty() || self.output.is_none() {
            if let Some(surface) = self.surface.take() {
                surface.close();
                surface.window().update(cx, |_, window, _| window.remove_window()).ok();
            }
            return;
        }
        let desktop = self.desktop.read(cx);
        let Some(output) = self.output.and_then(|id| desktop.outputs.get(&id)) else { return };
        let Some(display) = desktop.display(output, cx) else { return };
        let count = self.table.entries.len();
        self.count = count.min(((output.size.1 - 160) / 40).clamp(1, 9) as usize);
        self.start = (self.table.index.max(0) as usize + 1).min(count).saturating_sub(self.count);
        let room = size(
            px(260.),
            px(12. + 40. * self.count as f32 + if self.table.previous || self.table.next { 40. } else { 0. }),
        );
        if let Some(surface) = self.surface.clone() {
            surface.window().update(cx, |_, window, _| surface.fit(window, room)).ok();
            cx.notify();
            return;
        }
        let options =
            SurfaceOptions { role: surface::Role::Osd, name: "candidates".into(), display: Some(display), size: room };
        let view = cx.entity();
        // Opening the window renders this list synchronously.
        cx.defer(move |cx| {
            let list = view.read(cx);
            if list.surface.is_some() || !list.table.visible || list.table.entries.is_empty() || list.output.is_none() {
                return;
            }
            match surface::open_surface(cx, options, |_, _| {}, |_, _| view.clone()) {
                Ok(surface) => {
                    surface.role().set_radius(15.);
                    surface.open();
                    view.update(cx, |list, _| list.surface = Some(surface));
                }
                Err(error) => tracing::warn!("cannot open candidates: {error}"),
            }
        });
    }

    fn send(&self, action: &'static str, index: Option<i32>, cx: &App) {
        let Some(bus) = self.bus.clone() else { return };
        cx.background_spawn(async move {
            let result = if let Some(index) = index {
                bus.emit_signal(None::<&str>, PATH, PANEL, action, &(index,)).await
            } else {
                bus.emit_signal(None::<&str>, PATH, PANEL, action, &()).await
            };
            if let Err(error) = result {
                tracing::warn!("cannot choose candidate: {error}");
            }
        })
        .detach();
    }
}

impl Render for List {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let style = Look::of(cx).desktop.on(window);
        let s = &style.shell;
        let mut list = div()
            .id("candidates")
            .role(Role::ListBox)
            .aria_label("Candidates")
            .size_full()
            .flex()
            .flex_col()
            .bg(s.surface)
            .text_color(s.text)
            .font_family(style.font())
            .text_size(style.em(16.).min(px(22.)))
            .p(px(6.));
        for (i, (label, text)) in self.table.entries.iter().enumerate().skip(self.start).take(self.count) {
            let selected = self.table.index == i as i32;
            let row = style
                .row()
                .id(("candidate", i))
                .role(Role::ListBoxOption)
                .aria_label(format!("{label} {text}"))
                .aria_selected(selected)
                .w_full()
                .h(px(40.))
                .rounded(px(9.))
                .items_center()
                .px(px(10.))
                .bg(if selected { s.accent[0] } else { s.surface })
                .text_color(if selected { s.on_accent } else { s.text })
                .child(div().w(px(32.)).truncate().child(SharedString::from(label.clone())))
                .child(div().flex_1().truncate().child(SharedString::from(text.clone())))
                .on_click(cx.listener(move |list, _, _, cx| list.send("SelectCandidate", Some(i as i32), cx)));
            list = list.child(row);
        }
        let mut buttons = style.row().w_full().gap(px(4.));
        for (available, name, action) in
            [(self.table.previous, "Previous", "LookupTablePageUp"), (self.table.next, "Next", "LookupTablePageDown")]
        {
            if available {
                buttons = buttons.child(
                    div()
                        .id(action)
                        .role(Role::Button)
                        .aria_label(name)
                        .flex_1()
                        .text_center()
                        .line_height(px(40.))
                        .bg(s.control[0])
                        .rounded(px(9.))
                        .child(name)
                        .on_click(cx.listener(move |list, _, _, cx| list.send(action, None, cx))),
                );
            }
        }
        list.child(buttons)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn changed() -> zbus::Message {
        let changed = zbus::Message::signal("/", "org.freedesktop.DBus", "NameOwnerChanged").unwrap();
        changed.build(&(SENDER, ":1.1", ":1.2")).unwrap()
    }

    fn lists(text: &str) -> zbus::Message {
        let call = zbus::Message::method_call(PATH, "SetLookupTable").unwrap();
        call.build(&(vec!["1"], vec![text], Vec::<String>::new(), false, false, 0_i32, 0_i32)).unwrap()
    }

    fn shows(show: bool) -> zbus::Message {
        zbus::Message::signal("/kimpanel", SENDER, "ShowLookupTable").unwrap().build(&(show,)).unwrap()
    }

    /// What is shown after these, read one by one or all at once.
    fn after(messages: &[zbus::Message]) -> Option<String> {
        let [one_by_one, at_once] = [1, messages.len()].map(|size| {
            let (mut table, mut says) = (Table::default(), Says::default());
            for some in messages.chunks(size) {
                some.iter().for_each(|message| says.put(message));
                while let Some(message) = says.take() {
                    table.take_in(message);
                }
            }
            table.entries.pop().filter(|_| table.visible).map(|(_, text)| text)
        });
        assert_eq!(one_by_one, at_once);
        at_once
    }

    #[test]
    fn a_change_of_input_method_takes_the_list_before_it_and_not_the_one_after() {
        assert_eq!(after(&[lists("old")]).as_deref(), Some("old"));
        assert_eq!(after(&[lists("old"), changed()]), None);
        assert_eq!(after(&[lists("old"), changed(), shows(true)]), None);
        assert_eq!(after(&[lists("old"), shows(false), changed(), lists("new")]).as_deref(), Some("new"));
        assert_eq!(after(&[lists("new"), shows(false)]), None);
    }
}
