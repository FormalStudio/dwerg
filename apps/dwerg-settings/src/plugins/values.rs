//! What a plugin lets the user choose, on its own page. The password of an account goes to the keyring and to no file.

use std::sync::Arc;

use dwerg_plugin_api::{self as api, Account, Kind, Manifest, Setting, is_address};
use dwerg_services::{
    bus,
    calendars::{Login, Password},
};
use nd::{native::Role, prelude::*};
use toml::{Table, Value};
use zeroize::Zeroizing;

use super::{Change, Plugins, elsewhere::Moves};
use crate::prefs;

/// Keeps the password of an account, or forgets it when there is none. Whether that was done. It may block.
pub type Keyring = Arc<dyn Fn(&Login, Option<&Password>) -> bool + Send + Sync>;

/// The user's own keyring.
pub(super) fn session() -> Keyring {
    Arc::new(|login, password| {
        let done = async_io::block_on(async {
            let bus = bus::session().await?;
            match password {
                Some(password) => login.save(&bus, password).await,
                None => login.forget(&bus).await,
            }
        });
        done.inspect_err(|error| tracing::warn!("the keyring does not take an account: {}", bus::name_of(error)))
            .is_ok()
    })
}

pub(super) fn login(account: &Account) -> Login {
    Login { url: account.url.clone(), user: account.user.clone() }
}

/// The accounts in the settings of a plugin.
pub(super) fn accounts(manifest: &Manifest, values: &Table) -> Vec<Account> {
    let all = manifest.settings.iter().filter(|setting| setting.kind == Kind::Accounts);
    all.flat_map(|setting| Account::all(values.get(&setting.id))).collect()
}

/// What is typed for a new entry of a list: an address, and for an account also a name and a password.
#[derive(Clone, Default)]
pub(super) struct Typing(Vec<Entity<TextFieldState>>);

impl Typing {
    pub fn new(setting: &Setting, cx: &mut Context<Plugins>) -> Option<Self> {
        let count = match setting.kind {
            Kind::Links => 1,
            Kind::Accounts => 3,
            _ => return None,
        };
        let field = |index| {
            let field = cx.new(|_| TextFieldState::default());
            cx.observe(&field, move |_, field, cx| {
                if index == 2 && !field.read(cx).text().is_empty() {
                    cx.set_global(dwerg_setup_ui::user_form::PasswordEntered);
                }
                cx.notify();
            })
            .detach();
            field
        };
        Some(Self((0..count).map(field).collect()))
    }

    pub(super) fn clear_password(&self, window: &mut Window, cx: &mut App) {
        if let Some(password) = self.0.get(2) {
            password.update(cx, |field, cx| field.set_text("", window, cx));
        }
    }

    fn text(&self, at: usize, cx: &App) -> String {
        self.0.get(at).map(|field| field.read(cx).text().trim().to_owned()).unwrap_or_default()
    }

    /// People leave out what a browser does not show.
    fn address(&self, cx: &App) -> Option<String> {
        let text = self.text(0, cx);
        let text = if text.is_empty() || text.contains("://") { text } else { format!("https://{text}") };
        is_address(&text).then_some(text)
    }

    fn account(&self, cx: &App) -> Option<(Account, Password)> {
        let account = Account { url: self.address(cx)?, user: self.text(1, cx) };
        // A password can begin with a space.
        let password = Zeroizing::new(self.0.get(2)?.read(cx).text().to_string());
        (!account.user.is_empty() && !password.is_empty()).then_some((account, password))
    }

    fn clear(&self, window: &mut Window, cx: &mut App) {
        for field in &self.0 {
            field.update(cx, |field, cx| field.set_text("", window, cx));
        }
    }
}

/// What the shell does for the plugin.
pub(super) fn uses(manifest: &Manifest) -> Option<String> {
    let may = &manifest.permissions;
    let parts = [
        may.places.then(|| "world clock cities".to_owned()),
        may.location.then(|| "current location".to_owned()),
        may.events.then(|| "your calendars".to_owned()),
    ];
    let all: Vec<_> = parts.into_iter().flatten().chain(may.network.iter().cloned()).collect();
    let text = all.join(", ");
    let mut letters = text.chars();
    Some(letters.next()?.to_uppercase().chain(letters).collect())
}

/// The end of an address, which is what tells one from another.
fn host(address: &str) -> String {
    let rest = address.split_once("://").map_or(address, |(_, rest)| rest);
    rest.split(['/', '?', '#']).next().unwrap_or(rest).to_owned()
}

/// Everything on the page of one plugin, for its rows.
pub(super) struct Page<'a> {
    pub plugins: &'a Entity<Plugins>,
    pub manifest: &'a Manifest,
    pub values: &'a Table,
    pub elsewhere: Option<&'a Moves>,
    pub typing: &'a dyn Fn(&str) -> Option<Typing>,
    pub busy: bool,
}

impl Page<'_> {
    fn change(&self, setting: &Setting) -> impl Fn(Value, &mut App) + Clone + 'static {
        let (plugins, id, key) = (self.plugins.clone(), self.manifest.id.clone(), setting.id.clone());
        move |value, cx| plugins.update(cx, |list, cx| list.set(&id, &key, value, cx))
    }

    pub fn groups(&self, cx: &App) -> Vec<prefs::Group> {
        let is_list = |setting: &&Setting| !matches!(setting.kind, Kind::Toggle | Kind::Choice);
        let settings = &self.manifest.settings;
        let one = prefs::group(None).rows(settings.iter().filter(|one| !is_list(one)).map(|one| self.one(one, cx)));
        let lists = settings
            .iter()
            .filter(is_list)
            .map(|setting| prefs::group(Some(setting.label.clone().into())).rows(self.list(setting, cx)));
        std::iter::once(one).filter(|group| !group.is_empty()).chain(lists).collect()
    }

    fn one(&self, setting: &Setting, cx: &App) -> AnyElement {
        let id = format!("plugin-setting-{}", setting.id);
        let (now, change) = (self.values.get(&setting.id), self.change(setting));
        let row = prefs::row(format!("{id}-row"), setting.label.clone()).help(setting.help.clone());
        if setting.kind == Kind::Toggle {
            let is_on = now.and_then(Value::as_bool).unwrap_or_default();
            let toggle = switch(id).label(setting.label.clone()).checked(is_on).tab_stop(true);
            return row.control(toggle.on_toggle(move |to: &Toggled, _, cx| change(to.checked.into(), cx))).build(cx);
        }
        let ids: Vec<_> = setting.options.iter().map(|option| option.id.clone()).collect();
        let at = ids.iter().position(|id| now.and_then(Value::as_str) == Some(id)).unwrap_or_default();
        let labels: Vec<_> = setting.options.iter().map(|option| option.label.clone()).collect();
        let list = select(id, labels).label(setting.label.clone()).selected(at).tab_stop(true);
        let list = list.on_change(move |to: &SelectChanged, _, cx| {
            if let Some(id) = ids.get(to.index) {
                change(Value::String(id.clone()), cx);
            }
        });
        row.control(list).build(cx)
    }

    fn list(&self, setting: &Setting, cx: &App) -> Vec<AnyElement> {
        let entries = self.values.get(&setting.id).and_then(Value::as_array).cloned().unwrap_or_default();
        let id = format!("plugin-setting-{}", setting.id);
        let mut rows: Vec<_> =
            entries.iter().enumerate().map(|(at, entry)| self.entry(setting, &entries, at, entry, cx)).collect();
        rows.push(match setting.kind {
            Kind::Files => {
                let change = self.change(setting);
                let title = "Choose a Calendar File";
                let key = format!("{}-{id}", self.manifest.id);
                let error = dwerg_setup_ui::chooser::error(&key, cx);
                let choose =
                    button(id.clone(), "Choose File…").tab_stop(true).on_click(move |_: &ClickEvent, window, cx| {
                        let (change, entries) = (change.clone(), entries.clone());
                        dwerg_setup_ui::chooser::open(
                            &key,
                            window,
                            cx,
                            OpenDialog::file().title(title).prompt("Add"),
                            move |chosen, cx| {
                                let Some(path) = chosen.and_then(|path| path.into_os_string().into_string().ok())
                                else {
                                    return;
                                };
                                let path = Value::String(path);
                                if !entries.contains(&path) {
                                    change(entries.iter().cloned().chain([path]).collect::<Vec<_>>().into(), cx);
                                }
                            },
                        );
                    });
                prefs::row(format!("{id}-row"), "Add a File")
                    .help(setting.help.clone())
                    .help(error)
                    .control(choose)
                    .build(cx)
            }
            Kind::Links => self.new_link(setting, entries, &id, cx),
            _ => self.new_account(setting, &id, cx),
        });
        rows
    }

    fn entry(&self, setting: &Setting, all: &[Value], at: usize, entry: &Value, cx: &App) -> AnyElement {
        let account = Account::all(Some(&Value::Array(vec![entry.clone()]))).pop();
        let address = entry.as_str().unwrap_or_default();
        let (label, help) = match (&account, setting.kind) {
            (Some(account), _) => (account.user.clone(), host(&account.url)),
            (None, Kind::Files) => {
                let path = std::path::Path::new(address);
                let part = |part: Option<&std::ffi::OsStr>| part.unwrap_or_default().to_string_lossy().into_owned();
                (part(path.file_name()), part(path.parent().map(AsRef::as_ref)))
            }
            // The rest of the address can be what lets somebody read it.
            _ => (host(address), "Checked every 30 minutes".into()),
        };
        let id = format!("plugin-setting-{}-{at}", setting.id);
        let server = account.as_ref().and_then(|account| self.elsewhere?.get(&login(account)));
        let elsewhere = server.map(|server| {
            let said: SharedString =
                format!("The calendars are on another server, so add this account again with {server} as the server.")
                    .into();
            let line = text(said.clone()).text_size(px(13.)).line_height(px(17.));
            let line = line.text_color(cx.theme().text.secondary);
            div().id(format!("{id}-elsewhere")).role(Role::Status, said).child(line).into_any_element()
        });
        let (plugins, plugin, key) = (self.plugins.clone(), self.manifest.id.clone(), setting.id.clone());
        let left: Vec<_> =
            all.iter().enumerate().filter(|(index, _)| *index != at).map(|(_, one)| one.clone()).collect();
        let remove = icon_button(format!("remove-{id}"), Icon::Trash)
            .tooltip(format!("Remove {label}"))
            .tab_stop(!self.busy)
            .disabled(self.busy)
            .on_click(move |_: &ClickEvent, _, cx| {
                let value = Value::Array(left.clone());
                plugins.update(cx, |list, cx| match &account {
                    Some(account) => {
                        let account = account.clone();
                        list.run(Change::RemoveAccount { id: plugin.clone(), key: key.clone(), value, account }, cx);
                    }
                    None => list.set(&plugin, &key, value, cx),
                });
            });
        let row = prefs::row(id, label).help([help]).control(remove);
        match elsewhere {
            Some(line) => row.below(line),
            None => row,
        }
        .build(cx)
    }

    fn new_link(&self, setting: &Setting, entries: Vec<Value>, id: &str, cx: &App) -> AnyElement {
        let typing = (self.typing)(&setting.id).unwrap_or_default();
        let address = typing.address(cx).map(Value::String).filter(|address| !entries.contains(address));
        let is_ready = address.is_some();
        let change = self.change(setting);
        let add = {
            let typing = typing.clone();
            move |window: &mut Window, cx: &mut App| {
                if let Some(address) = address.clone() {
                    change(entries.iter().cloned().chain([address]).collect::<Vec<_>>().into(), cx);
                    typing.clear(window, cx);
                }
            }
        };
        let submit = add.clone();
        let field = typing.0.first().map(|state| {
            text_field(id.to_owned())
                .bind(state)
                .label("Calendar Address")
                .placeholder("https://example.com/calendar.ics")
                .on_submit(move |_: &TextSubmitted, window, cx| submit(window, cx))
        });
        let button = button(format!("add-{id}"), "Add")
            .tab_stop(is_ready)
            .disabled(!is_ready)
            .on_click(move |_: &ClickEvent, window, cx| add(window, cx));
        let line = h_flex().w_full().gap(px(8.)).items_center().mt(px(4.));
        let line = line.child(div().flex_1().min_w_0().children(field)).child(button);
        let row = prefs::row(format!("{id}-row"), "Add a Calendar").help(setting.help.clone());
        row.below(line.into_any_element()).build(cx)
    }

    fn new_account(&self, setting: &Setting, id: &str, cx: &App) -> AnyElement {
        let typing = (self.typing)(&setting.id).unwrap_or_default();
        let is_ready = !self.busy && typing.account(cx).is_some();
        let (plugins, plugin, key) = (self.plugins.clone(), self.manifest.id.clone(), setting.id.clone());
        let add = {
            let typing = typing.clone();
            move |window: &mut Window, cx: &mut App| {
                let Some((account, password)) = typing.account(cx).filter(|_| is_ready) else { return };
                let change = Change::AddAccount { id: plugin.clone(), key: key.clone(), account, password };
                plugins.update(cx, |list, cx| list.run(change, cx));
                typing.clear(window, cx);
            }
        };
        let (names, hints) = (["Server", "User Name", "Password"], ["https://example.com", "", ""]);
        let fields = typing.0.iter().enumerate().map(|(at, state)| {
            let name = format!("{id}-{}", ["server", "user", "password"][at]);
            let field = if at == 2 { secure_field(name) } else { text_field(name) };
            let submit = add.clone();
            let field = field.bind(state).label(names[at]).placeholder(if at == 0 { hints[0] } else { names[at] });
            field.on_submit(move |_: &TextSubmitted, window, cx| submit(window, cx))
        });
        let fields = v_flex().w_full().gap(px(8.)).mt(px(4.)).children(fields);
        let press = add.clone();
        let button = button(format!("add-{id}"), "Add Account")
            .tab_stop(is_ready)
            .disabled(!is_ready)
            .on_click(move |_: &ClickEvent, window, cx| press(window, cx));
        let row = prefs::row(format!("{id}-row"), "Add an Account").help(setting.help.clone());
        row.below(fields.child(h_flex().justify_end().child(button)).into_any_element()).build(cx)
    }
}

/// Adds an account once the keyring has its password.
pub(super) fn add(
    root: &std::path::Path,
    manifest: &Manifest,
    key: &str,
    (account, password): (&Account, &Password),
    keyring: &Keyring,
) -> std::io::Result<()> {
    if !keyring(&login(account), Some(password)) {
        return Err(std::io::Error::other("The keyring didn’t save the password. Try again."));
    }
    let mut all = Account::all(api::values(root, manifest)?.get(key));
    if !all.contains(account) {
        all.push(account.clone());
    }
    let all: Vec<_> = all.iter().map(Account::to_value).collect();
    api::set_value(root, manifest, key, Some(all.into()))
}
