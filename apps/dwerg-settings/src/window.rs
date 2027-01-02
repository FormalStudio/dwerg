//! The window: the pages at the side, and the one that is shown or what was found.

#[path = "accessibility.rs"]
mod accessibility;
#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "a missing test bus ends the test")]
#[path = "../../../crates/dwerg-setup/tests/daemon/mod.rs"]
mod daemon;
#[path = "default_apps.rs"]
mod default_apps;
#[path = "printers.rs"]
pub(crate) mod printers;
#[path = "region.rs"]
mod region;
mod saver;
#[path = "startup.rs"]
mod startup;
#[path = "users.rs"]
mod users;

use std::{
    collections::BTreeSet,
    rc::Rc,
    time::{Duration, Instant},
};

use dwerg_services::machine::{Ask, bluetooth::Answer};
use dwerg_settings::{Font, Level, Page, Record, records, search};
use nd::prelude::*;
use rustix::process::{DumpableBehavior, set_dumpable_behavior};
use toml::{Table, Value};
use zeroize::Zeroizing;

use crate::{
    Family, Installed, Model, PAGES, appearance,
    bar::{self, EDGE, PINNED, Pin, Program, TILES, picture},
    bluetooth::{self, Pairs},
    cider::{self, Kept, TOKEN},
    control::{Now, open, said_here},
    displays::{self, Displays},
    fingers::{self, AddFinger},
    gestures,
    keyboard::{self, LAYOUTS, MoveLayout, OPTIONS, RemoveLayout},
    nearby::{self, Change, SHARING},
    network::{self, Joining, PASSWORD, Wish},
    pages::{destination, homes, is_there, page, place, title, working},
    plugins::{self, Plugins},
    prefs,
    providers::{self, PROVIDERS},
    row::{Said, dot, has_page, row, set, trouble},
    session::{self, RESTORE},
    shares,
    shortcuts::{self, COMMANDS, Draft, EditCommand, TakeAway},
    sound,
    strip::{self, Held, MoveItem},
    windows::{self, BUTTONS, EditRule, LAYOUT, MoveRule, RULES, RemoveRule, RuleDraft, UseDefaultLayout},
    words, workspaces,
};

/// How wide the window is at least for the pages beside the one that is shown.
const TWO_PANES: f32 = 740.;
/// How long the pointer rests on a gesture before that has the picture.
const RESTS: Duration = Duration::from_millis(200);
const SIDEBAR: Pixels = px(244.);
/// How long a setting that was asked for is marked.
const MARKED: Duration = Duration::from_millis(1500);

/// How long the page of the networks waits to look for them again.
const SCAN: Duration = Duration::from_secs(15);

/// The setting that is all displays, which have a page made for them.
const DISPLAYS: &str = "display";

/// Takes a key out of the user's file.
#[derive(Clone, Debug, PartialEq, Action)]
#[action(namespace = settings, no_json)]
pub struct UseDefault(pub SharedString);

/// Gives a key something else, from a menu.
#[derive(Clone, Debug, PartialEq, Action)]
#[action(namespace = settings, no_json)]
pub struct Put(pub SharedString, pub SharedString);

/// Takes away what the display that is picked has of its own under a name.
#[derive(Clone, Debug, PartialEq, Action)]
#[action(namespace = settings, no_json)]
pub struct UseDisplayDefault(pub SharedString);

/// Shows the page on which a key is chosen.
#[derive(Clone, Debug, PartialEq, Action)]
#[action(namespace = settings, no_json)]
pub struct Choose(pub SharedString);

actions!(settings, [Find, Leave, Back]);

/// The keys of the window.
pub(crate) fn bind_keys(cx: &mut App) {
    region::register(cx);
    prefs::bind_scroll_keys(cx);
    cx.bind_keys([
        KeyBinding::new("ctrl-f", Find, Some("Settings")),
        KeyBinding::new("escape", Leave, Some("Settings")),
        KeyBinding::new("alt-left", Back, Some("Settings")),
    ]);
}

/// What the window shows while nothing is searched for.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Shown {
    /// A page, by its id.
    Page(&'static str),
    /// The page of an app, by the app's id.
    App(String),
    /// Local shell plugins.
    Plugins,
    /// An installed plugin, by id and display name.
    Plugin(String, String),
    /// A CUPS queue, by name and label.
    Printer(String, String),
    /// Driverless discovery and manual address entry.
    AddPrinter,
    Defaults,
    Startup,
    /// MIME types and link schemes.
    FileTypes,
    /// Installed apps that can start with the session.
    AddStartup,
    /// The page on which a setting is chosen, by its key.
    Choice(&'static str),
    /// One of the system pickers on Time and Region.
    Region(&'static str),
    Network(&'static str),
    Device,
    /// Firmware release notes for this device.
    Firmware(String),
    /// A user profile, password or removal.
    User(&'static str),
    /// The step in which a finger is added.
    Finger,
    /// All shortcuts.
    Shortcuts,
    /// One of the user's own shortcuts, by its number.
    Command(usize),
    /// One of the rules for windows, by its number.
    Rule(usize),
}

impl Shown {
    fn form_fields(&self) -> &'static [&'static str] {
        match self {
            Self::AddPrinter => &["printer-address"],
            Self::FileTypes => &["filter-types"],
            Self::AddStartup => &["filter-startup"],
            Self::Shortcuts => &["search-shortcuts"],
            Self::Command(_) => &["command-name"],
            Self::Rule(_) => &["rule-app"],
            Self::Choice(key) if appearance::is_font(key) => &["search-fonts"],
            Self::Choice(key) if key.starts_with(KEYS) => &["typed-shortcut"],
            Self::Choice(LAYOUTS | OPTIONS | PINNED) => &["search-names"],
            Self::Choice(workspaces::NAMES) => &["workspace-name-0"],
            Self::Region(title) => region::form_fields(title),
            Self::User(title) => users::form_fields(title),
            _ => &[],
        }
    }

    fn title(&self, model: &Model) -> SharedString {
        match self {
            Self::Page(id) => page(id).map_or("Settings", |page| title(page, model)).into(),
            Self::Device => "Device Details".into(),
            Self::Finger => fingers::title(Page::Fingerprint, model.reader()).into(),
            Self::Firmware(_) => "Release Notes".into(),
            Self::Region(title) | Self::Network(title) | Self::User(title) => (*title).into(),
            Self::App(app) => model.name_of(app).into(),
            Self::Shortcuts => "Keyboard Shortcuts".into(),
            Self::Plugins => "Plugins".into(),
            Self::Plugin(_, label) | Self::Printer(_, label) => label.clone().into(),
            Self::AddPrinter => "Add Printer".into(),
            Self::Defaults => "Default Apps".into(),
            Self::Startup => "Start at Login".into(),
            Self::FileTypes => "Other File Types".into(),
            Self::AddStartup => "Add a Startup App".into(),
            Self::Command(at) if *at < model.bindings().commands.len() => "Your Own Shortcut".into(),
            Self::Command(_) => "New Shortcut".into(),
            Self::Rule(at) if *at < model.entries(RULES).len() => "Window Rule".into(),
            Self::Rule(_) => "New Rule".into(),
            Self::Choice(key) => record(key).map_or("Settings", |record| record.about.label).into(),
        }
    }

    /// Whether a setting is on it.
    fn has(&self, record: &Record) -> bool {
        match self {
            Self::Page(id) if *id == Page::Screensaver.id() && record.key == "lock.on-screensaver" => true,
            Self::Page(id) => {
                record.key != "bluetooth.auto-connect" && place(record.about.page).id == *id && !is_shortcut(record)
            }
            Self::Shortcuts => is_shortcut(record),
            Self::App(_) => record.key.contains('*'),
            Self::Choice(key) => record.key == *key,
            Self::Plugins
            | Self::Plugin(..)
            | Self::Printer(..)
            | Self::AddPrinter
            | Self::Defaults
            | Self::Startup
            | Self::FileTypes
            | Self::AddStartup
            | Self::Finger
            | Self::Command(_)
            | Self::Rule(_)
            | Self::Region(_)
            | Self::Device
            | Self::Network(_)
            | Self::Firmware(_)
            | Self::User(_) => false,
        }
    }

    /// Whether it says what installed apps are called.
    fn names_apps(&self) -> bool {
        [Page::Apps, Page::Bar, Page::Notifications, Page::Privacy, Page::Windows]
            .iter()
            .any(|page| *self == Self::Page(page.id()))
    }

    /// What it was opened from.
    fn above(&self) -> Option<Self> {
        let page = |page: Page| Some(Self::Page(place(page).id));
        match self {
            Self::Page(_) => None,
            Self::App(_) | Self::Plugins | Self::Defaults | Self::Startup => page(Page::Apps),
            Self::FileTypes => Some(Self::Defaults),
            Self::AddStartup => Some(Self::Startup),
            Self::Plugin(..) => page(Page::Plugins),
            Self::Printer(..) | Self::AddPrinter => page(Page::Printers),
            Self::Choice(key) if key.starts_with(KEYS) => Some(Self::Shortcuts),
            Self::Choice(key) => record(key).and_then(|record| page(record.about.page)),
            Self::Finger => page(Page::Fingerprint),
            Self::Region(_) => page(Page::Region),
            Self::Device => page(Page::Bluetooth),
            Self::Network(_) => page(Page::Network),
            Self::Firmware(_) => page(Page::About),
            Self::User(_) => page(Page::Users),
            Self::Shortcuts => page(Page::Keyboard),
            Self::Command(_) => Some(Self::Shortcuts),
            Self::Rule(_) => page(Page::Windows),
        }
    }

    /// The page at the side that it is of.
    fn page(&self) -> Option<&'static str> {
        match self {
            Self::Page(id) => Some(id),
            Self::Plugins => Some(Page::Plugins.id()),
            shown => shown.above()?.page(),
        }
    }
}

/// Gives something the focus that may only come with what is drawn next.
fn focus(id: &'static str, window: &Window) {
    let window = window.id();
    nd::system::spawn(async {}, move |(), cx| {
        cx.focus_id(window, id);
    });
}

fn nothing_found(wanted: &str) -> AnyElement {
    status_page(format!("No Results for “{wanted}”")).icon(Icon::Search).into_any_element()
}

/// How the keys of all shortcuts begin.
const KEYS: &str = "keys.";

fn is_shortcut(record: &Record) -> bool {
    record.key.starts_with(KEYS)
}

fn record(key: &str) -> Option<&'static Record> {
    records().iter().find(|record| record.key == key)
}

/// Which part of a window without room for two is shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Part {
    List,
    Page,
    /// The page, under a field to search in.
    Finding,
}

struct PageFocus {
    page: Shown,
    query: String,
    control: Option<String>,
    initial: std::cell::OnceCell<Option<nd::core::NodeId>>,
}

impl PageFocus {
    fn new(page: Shown, query: String) -> Self {
        Self { page, query, control: None, initial: Default::default() }
    }

    fn waiting(&self, id: nd::core::WindowId, cx: &mut App) -> bool {
        let focused = cx.focused(id);
        if *self.initial.get_or_init(|| focused) != focused {
            return false;
        }
        match self.control.as_deref() {
            Some(control) => !prefs::focus_first(id, &[control], cx),
            None => !prefs::focus_first(id, self.page.form_fields(), cx),
        }
    }
}

/// The window.
pub struct View {
    model: Entity<Model>,
    shown: Shown,
    searched: Entity<TextFieldState>,
    /// Where "Advanced" is open.
    open: BTreeSet<Shown>,
    part: Part,
    /// Whether there is room for only one of the two.
    is_narrow: bool,
    /// Whether the field to search in gets the focus once it is there.
    is_to_find: bool,
    opening: Option<PageFocus>,
    openers: Vec<PageFocus>,
    /// What there is to choose from, once it has been read.
    installed: Option<Rc<Installed>>,
    engines: dwerg_services::engines::Engines,
    /// How often that was read.
    reads: u64,
    /// The font that is looked at, before it is chosen.
    font: Option<Font>,
    families: Entity<TextFieldState>,
    /// What is searched for among the layouts, the options or the apps.
    names: Entity<TextFieldState>,
    /// The layout that is to be added.
    layout: Option<String>,
    /// The apps there are, once they have been read.
    /// What is searched for among the shortcuts.
    keys: Entity<TextFieldState>,
    /// What is typed of a shortcut.
    draft: Draft,
    rule: RuleDraft,
    displays: Entity<Displays>,
    pub(crate) battery_range: usize,
    pub(crate) update_details: bool,
    pub(crate) system: Option<crate::about::System>,
    pub(crate) device: crate::about::Device,
    region: region::Region,
    people: users::People,
    plugins: Entity<Plugins>,
    printing: printers::Printing,
    applications: default_apps::Applications,
    address: Entity<TextFieldState>,
    filter_apps: Entity<TextFieldState>,
    /// Where in the bar an item is dragged to.
    held: Entity<Held>,
    joining: Joining,
    /// What is typed for the Bluetooth device that is being paired, and what the user is asked about it.
    code: Entity<TextFieldState>,
    pairs: Pairs,
    paired: Option<Entity<bluetooth::Panel>>,
    /// Whether Bluetooth devices are looked for.
    discovers: bool,
    /// Whether the app is kept from being read.
    is_private: bool,
    /// The key for Cider that is typed, and what has become of the last one.
    token: Entity<TextFieldState>,
    kept: Option<Kept>,
    /// Whether one was typed. The field keeps what was in it, to undo.
    had_token: bool,
    /// Whether the window closes as soon as the key is in the keyring.
    closes: bool,
    /// The gesture that has the picture, once one was pointed at or changed.
    gesture: Option<String>,
    saver: saver::Preview,
    /// What each gesture did when that was last looked at.
    gestures: Vec<Option<Value>>,
    /// How often the pointer came to the row of a gesture, or left one.
    hovers: u64,
    /// How wide the window is.
    width: f32,
    /// How often the page of the networks was opened, for what is to end with it.
    scans: u64,
    /// A page or a setting that is to be shown.
    wanted: Option<String>,
    /// The setting that is marked, and how often one was.
    marked: (Option<String>, u64),
    /// The laid-out pane excludes the toolbar and the window shadow.
    sidebar_height: f32,
    /// The selected page, pane height and sidebar length at the last automatic scroll.
    sidebar_at: Option<(&'static str, f32, usize)>,
    /// The size of the window when the marked one was last brought into view.
    seen_in: Option<(f32, f32)>,
    /// The setting that was asked for, which its page has until another one is shown.
    asked: Option<String>,
}

impl View {
    /// The window with a page.
    pub fn new(model: Entity<Model>, first: Page, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let searched = cx.new(|cx| TextFieldState::new(window, cx).placeholder("Search Settings"));
        let (id, mut had_sharing) = (window.id(), false);
        let seen = move |this: &mut Self, model: Entity<Model>, cx: &mut Context<Self>| {
            // PolyDrop may have to start first, and only then there is something to come to.
            let has_sharing = !nearby::group(&model, false, cx).is_empty();
            if !std::mem::replace(&mut had_sharing, has_sharing)
                && has_sharing
                && this.asked.as_deref() == Some(SHARING)
            {
                cx.scroll_into_view(id, &format!("{SHARING}-row"));
            }
            // Somebody else may have changed the list of which one entry is open.
            let place = |key: &str, was: &Option<Value>, at: usize| model.read(cx).place(key, was.as_ref(), at);
            match this.shown {
                Shown::Command(at) => {
                    this.shown = place(COMMANDS, &this.draft.was, at).map_or(Shown::Shortcuts, Shown::Command);
                }
                Shown::Rule(at) => {
                    let page = Shown::Page(Page::Windows.id());
                    this.shown = place(RULES, &this.rule.was, at).map_or(page, Shown::Rule);
                }
                _ => {}
            }
            this.look_at_gestures(cx);
            cx.notify();
        };
        cx.observe(&model, seen).detach();
        let search = |this: &mut Self, _, cx: &mut Context<Self>| {
            if this.is_searching(cx) {
                this.end_step(cx);
            }
            cx.notify();
        };
        cx.observe(&searched, search).detach();
        let mut field = |hint: &'static str| {
            let field = cx.new(|cx| TextFieldState::new(window, cx).placeholder(hint));
            cx.observe(&field, |_, _, cx| cx.notify()).detach();
            field
        };
        let (families, keys, names) = (field("Search Fonts"), field("Search Shortcuts"), field("Search"));
        let joining = Joining {
            to: None,
            password: field("Password"),
            visible: false,
            submitted: false,
            visit: None,
            details: None,
        };
        let address = field("Printer address");
        let filter_apps = field("Search");
        let (code, token) = (field("Code"), field("App Token"));
        let (name, command) = (field("Terminal"), field("foot --maximized"));
        let draft = Draft { name, command, shortcut: field("Super+Shift+A"), was: None };
        let rule = RuleDraft { app: field("Name or ID"), title: field("Any Title"), does: Table::new(), was: None };
        cx.observe(&joining.password, |this, field, cx| {
            if !field.read(cx).text().is_empty() {
                cx.set_global(dwerg_setup_ui::user_form::PasswordEntered);
            }
            this.joining.submitted = field.read(cx).last_event() == Some(nd::components::TextEvent::Submitted);
        })
        .detach();
        cx.observe(&token, |this, token, cx| this.had_token |= !token.read(cx).text().is_empty()).detach();
        // One that is chosen may be in the list no longer.
        cx.observe(&names, |this, _, _| this.layout = None).detach();
        let displays = cx.new(|cx| Displays::new(model.clone(), cx));
        cx.observe(&displays, |_, _, cx| cx.notify()).detach();
        let plugins = cx.new(|_| Plugins::default());
        cx.observe(&plugins, |_, _, cx| cx.notify()).detach();
        plugins.update(cx, Plugins::refresh);
        let held = cx.new(|_| Held::default());
        cx.observe(&held, |_, _, cx| cx.notify()).detach();
        // Whether the file can be written changes without a word of it in the file, and a reader says not when it is there.
        let looks = model.clone();
        window.on_activate(move |_, cx| {
            looks.update(cx, |model, cx| {
                model.look(cx);
                model.look_for_reader();
            });
        });
        // The app ends with its window, and a key that is on its way to the keyring would not get there. Who closes it
        // twice does not want to wait for that.
        let this = cx.weak_entity();
        window.on_should_close(move |_, cx| {
            let waits = this.update(cx, |this, cx| {
                let waits = this.kept == Some(Kept::Saving) && !std::mem::replace(&mut this.closes, true);
                // The app outlives its window while it installs updates, and polkit's authorization with it.
                this.close_users(waits, cx);
                waits
            });
            !waits.unwrap_or(false)
        });
        let shown = Shown::Page(place(first).id);
        if first == Page::Headphones {
            model.update(cx, |model, cx| model.ask(Ask::RetryHeadphones, cx));
        }
        if first == Page::About {
            Self::read_system(cx);
            model.update(cx, Model::read_updates);
        }
        if first == Page::Privacy {
            model.update(cx, |model, cx| model.change_nearby(Change::Open, cx));
        }
        if first == Page::Region {
            Self::read_region(cx);
        }
        if shown.names_apps() {
            Self::read_programs(cx);
        }
        Self {
            model,
            shown,
            searched,
            open: BTreeSet::new(),
            part: Part::Page,
            is_narrow: false,
            is_to_find: false,
            opening: None,
            openers: Vec::new(),
            installed: None,
            engines: Default::default(),
            reads: 0,
            font: None,
            families,
            names,
            layout: None,
            keys,
            draft,
            rule,
            displays,
            battery_range: 0,
            update_details: false,
            system: None,
            device: Default::default(),
            region: region::Region::default(),
            people: users::People::default(),
            plugins,
            printing: Default::default(),
            applications: Default::default(),
            address,
            filter_apps,
            held,
            joining,
            code,
            pairs: Pairs::default(),
            paired: None,
            discovers: false,
            is_private: false,
            token,
            kept: None,
            had_token: false,
            closes: false,
            gesture: None,
            saver: saver::Preview::default(),
            gestures: Vec::new(),
            hovers: 0,
            width: 0.,
            scans: 0,
            wanted: None,
            marked: (None, 0),
            sidebar_height: 0.,
            sidebar_at: None,
            seen_in: None,
            asked: None,
        }
    }

    /// Uses an alternate installation directory for local plugins.
    pub fn use_plugins(&mut self, root: std::path::PathBuf, cx: &mut Context<Self>) {
        self.plugins = cx.new(|_| Plugins::at(root));
        cx.observe(&self.plugins, |_, _, cx| cx.notify()).detach();
        self.plugins.update(cx, Plugins::refresh);
    }

    /// Has the passwords of plugins' accounts kept by somebody else than the user's keyring.
    pub fn keep_passwords_with(&mut self, keyring: plugins::Keyring, cx: &mut Context<Self>) {
        self.plugins.update(cx, |plugins, _| plugins.keep_passwords_with(keyring));
    }

    /// Shows a page by its id, or a setting by its key, as soon as the window draws.
    pub fn open(&mut self, wanted: &str, cx: &mut Context<Self>) {
        self.wanted = Some(wanted.to_owned());
        cx.notify();
    }

    /// The setting that is marked, by its key.
    pub fn marked(&self) -> Option<&str> {
        self.marked.0.as_deref()
    }

    fn go_to(&mut self, wanted: &str, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(page) = page(wanted) {
            return self.show(Shown::Page(page.id()), window, cx);
        }
        match wanted {
            "default-apps" => return self.show(Shown::Defaults, window, cx),
            "startup-apps" => return self.show(Shown::Startup, window, cx),
            "other-file-types" => return self.show(Shown::FileTypes, window, cx),
            "add-startup" => return self.show(Shown::AddStartup, window, cx),
            _ => {}
        }
        if wanted == "workspace-names" {
            return self.choose(workspaces::NAMES, window, cx);
        }
        if wanted == SHARING {
            self.show(Shown::Page(Page::Privacy.id()), window, cx);
            return self.mark(wanted, window, cx);
        }
        if wanted == TOKEN {
            self.show(Shown::Page(place(Page::Bar).id), window, cx);
            return self.mark(wanted, window, cx);
        }
        let model = self.model.read(cx);
        let of_app = |record: &Record| {
            let is_it = |app: &&str| record.key.contains('*') && record.key_of(app) == wanted;
            model.apps().into_iter().find(is_it).map(ToOwned::to_owned)
        };
        let found = working().find_map(|record| match of_app(record) {
            Some(app) => Some((record, Shown::App(app))),
            None if is_shortcut(record) => (record.key == wanted).then_some((record, Shown::Shortcuts)),
            None => (record.key == wanted).then(|| (record, Shown::Page(record.about.page.id()))),
        });
        let Some((record, shown)) = found else {
            return tracing::warn!("there is no page and no setting {wanted}");
        };
        if record.about.level == Level::File {
            return open(self.model.read(cx).file());
        }
        self.show(shown, window, cx);
        self.keys.update(cx, |keys, cx| keys.set_text("", window, cx));
        // What can be set for each app has its place on the page of an app.
        if record.key.contains('*') && !matches!(self.shown, Shown::App(_)) {
            return;
        }
        if record.about.level == Level::Advanced {
            self.open.insert(self.shown.clone());
        }
        if gestures::is_gesture(wanted) {
            self.gesture = Some(wanted.to_owned());
        }
        self.mark(wanted, window, cx);
    }

    /// Brings a row into view and marks it for a while.
    fn mark(&mut self, wanted: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.opening = None;
        self.asked = Some(wanted.to_owned());
        window.scroll_into_view(cx, &format!("{wanted}-row"));
        let mark = self.marked.1 + 1;
        self.marked = (Some(wanted.to_owned()), mark);
        let this = cx.weak_entity();
        nd::system::after(MARKED, move |cx| {
            let _ = this.update(cx, |this, cx| {
                if this.marked.1 == mark {
                    this.marked.0 = None;
                    cx.notify();
                }
            });
        });
    }

    /// Shows a page.
    pub fn show(&mut self, shown: Shown, window: &mut Window, cx: &mut Context<Self>) {
        let searching = self.is_searching(cx) && shown.above().is_some();
        let returning = self.openers.last().is_some_and(|opener| opener.page == shown);
        if !returning
            && let Some(parent) = shown.above()
            && (searching
                || parent == self.shown
                || matches!((&self.shown, &shown), (Shown::Plugins, Shown::Plugin(..))))
        {
            if searching {
                self.openers.clear();
            }
            let page = if searching { parent } else { self.shown.clone() };
            let query = self.searched.read(cx).text().to_string();
            let index = self.openers.len();
            self.openers.push(PageFocus::new(page, query));
            let view = cx.weak_entity();
            let id = window.id();
            // The dispatch tree is borrowed until the action returns, before the next page mounts.
            cx.defer(move |cx| {
                let Some(node) = cx.focused(id) else { return };
                let Some(tree) = cx.semantic_window(id) else { return };
                if let Some(key) = tree.root.find(node).and_then(|n| n.test_id.clone()) {
                    let _ = view.update(cx, |this, _| {
                        if let Some(opener) = this.openers.get_mut(index) {
                            opener.control = Some(key);
                        }
                    });
                }
            });
        } else if !returning {
            self.openers.clear();
        }
        if self.shown.page() == Some(Page::Region.id()) && shown.page() != self.shown.page() {
            self.leave_region();
        }
        if shown.page() == Some(Page::Region.id()) && self.shown.page() != shown.page() {
            Self::read_region(cx);
        }
        if shown.page() != Some(Page::About.id()) {
            self.update_details = false;
        }
        if shown != Shown::Finger {
            self.model.update(cx, Model::stop_adding);
        }
        // Who comes back from one of them finds the list as it was.
        if shown == Shown::Shortcuts && !matches!(self.shown, Shown::Choice(_) | Shown::Command(_)) {
            self.keys.update(cx, |keys, cx| keys.set_text("", window, cx));
        }
        if shown == Shown::AddPrinter {
            let uri = self.printing.retry_address().unwrap_or_default();
            self.address.update(cx, |address, cx| address.set_text(uri.to_owned(), window, cx));
        }
        if matches!(shown, Shown::FileTypes | Shown::AddStartup) {
            self.filter_apps.update(cx, |filter, cx| filter.set_text("", window, cx));
        }
        let is_of_apps = |shown: &Shown| shown.page() == Some(Page::Apps.id()) || *shown == Shown::Plugins;
        if !is_of_apps(&self.shown) || !is_of_apps(&shown) {
            self.names.update(cx, |names, cx| names.set_text("", window, cx));
        }
        self.stop_joining(window, cx);
        self.token.update(cx, |token, cx| token.set_text("", window, cx));
        self.kept = self.kept.filter(|kept| *kept == Kept::Saving);
        if matches!(&shown, Shown::Choice(key) if appearance::is_wallpaper(key)) {
            self.model.update(cx, |model, _| model.scan_wallpapers(true));
        }
        if matches!(self.shown, Shown::Plugin(..)) {
            self.plugins.update(cx, |plugins, cx| plugins.clear_passwords(window, cx));
        }
        if matches!(self.shown, Shown::User(_)) {
            self.leave_editor(cx);
        }
        self.paired = None;
        self.opening =
            (!returning && !shown.form_fields().is_empty()).then(|| PageFocus::new(shown.clone(), String::new()));
        self.shown = shown;
        self.gesture = None;
        self.hovers += 1;
        self.scans += 1;
        self.part = Part::Page;
        self.font = None;
        self.layout = None;
        self.asked = None;
        self.marked.0 = None;
        self.clear(window, cx);
        if self.shown == Shown::Page(Page::Network.id()) {
            self.scan(self.scans, cx);
        }
        if self.shown == Shown::Page(Page::Headphones.id()) {
            self.model.update(cx, |model, cx| model.ask(Ask::RetryHeadphones, cx));
        }
        if self.shown == Shown::Page(Page::About.id()) {
            if self.system.is_none() {
                Self::read_system(cx);
            }
            self.model.update(cx, Model::read_updates);
        }
        if self.shown == Shown::Page(Page::Privacy.id()) {
            self.model.update(cx, |model, cx| model.change_nearby(Change::Open, cx));
        }
        if matches!(self.shown, Shown::Plugins | Shown::Page("plugins" | "windows")) {
            self.plugins.update(cx, Plugins::refresh);
        }
        if self.shown.names_apps() {
            Self::read_programs(cx);
        }
    }

    /// Whether a page is on the screen.
    fn sees(&self, page: Page, cx: &App) -> bool {
        let is_list = self.is_narrow && self.part == Part::List;
        self.shown == Shown::Page(page.id()) && !is_list && !self.is_searching(cx)
    }

    fn clear_code(&mut self, cx: &mut Context<Self>) {
        self.code = cx.new(|_| TextFieldState::default());
        cx.observe(&self.code, |_, _, cx| cx.notify()).detach();
        cx.notify();
    }

    /// Has Bluetooth devices looked for while their page can be seen, and ends what nobody can see any more.
    fn follow_bluetooth(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.shown == Shown::Device && self.paired_device(cx).is_none() {
            self.finish_page(window, cx);
        }
        let is_seen = self.sees(Page::Bluetooth, cx);
        let machine = self.model.read(cx).machine();
        let bluetooth = &machine.known().bluetooth;
        // An adapter that is only on its way to be on refuses to look.
        let discovers = is_seen && bluetooth.is_on && !bluetooth.turns;
        // A moment after it is asked for there is no word of it yet.
        let is_pairing = bluetooth.pairing.is_some() || machine.is_asked(|ask| matches!(ask, Ask::Pair(_)));
        let wants = bluetooth.pairing.as_ref().map(|pairing| pairing.wants.clone());
        if discovers != std::mem::replace(&mut self.discovers, discovers) {
            self.model.update(cx, |model, cx| {
                model.ask(Ask::Discover(discovers), cx);
                if is_pairing && !is_seen {
                    model.ask(Ask::Answer(Answer::No), cx);
                }
            });
        }
        let asks_code = wants.as_ref().is_some_and(bluetooth::asks_code);
        if self.pairs.hear(wants, Instant::now()) {
            self.clear_code(cx);
            if asks_code {
                focus(bluetooth::CODE, window);
            }
        }
    }

    /// Keeps the app from being read by the user's other programs, and from leaving a core dump, while it can know a password
    /// or a code.
    fn keep_private(&mut self, cx: &App) {
        let machine = self.model.read(cx).machine();
        let is_private = self.joining.to.is_some()
            || self.joining.details.is_some()
            || self.joining.visit.as_ref().is_some_and(|visit| visit.read(cx).private(cx))
            || matches!(self.shown, Shown::User(_) | Shown::Plugin(..) | Shown::AddPrinter)
            || cx.try_global::<dwerg_setup_ui::user_form::PasswordEntered>().is_some()
            || machine.wants_password().is_some()
            || machine.known().bluetooth.pairing.is_some()
            || self.had_token
            || self.sees(Page::Bar, cx) && self.takes_token(cx)
            || machine.is_asked(|ask| matches!(ask, Ask::Join(..) | Ask::Pair(_)));
        if is_private == std::mem::replace(&mut self.is_private, is_private) {
            return;
        }
        let behavior = if is_private { DumpableBehavior::NotDumpable } else { DumpableBehavior::Dumpable };
        if let Err(error) = set_dumpable_behavior(behavior) {
            tracing::warn!("other programs can read this one's memory: {error}");
        }
    }

    fn paired_device<'a>(&self, cx: &'a App) -> Option<&'a dwerg_services::machine::bluetooth::Device> {
        let selected = &self.paired.as_ref()?.read(cx).device;
        let radio = &self.model.read(cx).machine().known().bluetooth;
        radio.devices.iter().find(|d| radio.is_on && d.path == selected.path && d.address == selected.address)
    }

    /// Answers the device that is being paired.
    fn answer(&mut self, wish: bluetooth::Wish, window: &mut Window, cx: &mut Context<Self>) {
        let pairing = self.model.read(cx).machine().known().bluetooth.pairing.as_ref();
        let is_meant = self.pairs.is_for(pairing.map(|pairing| &pairing.wants), Instant::now());
        let answer = match wish {
            bluetooth::Wish::Open(path) => {
                let Some(device) =
                    self.model.read(cx).machine().known().bluetooth.devices.iter().find(|d| d.path == path).cloned()
                else {
                    return;
                };
                self.show(Shown::Device, window, cx);
                let panel = bluetooth::Panel::new(device, None, cx);
                cx.observe(&panel, |_, _, cx| cx.notify()).detach();
                self.paired = Some(panel);
                cx.notify();
                return;
            }
            bluetooth::Wish::Yes | bluetooth::Wish::Send if !is_meant => return,
            bluetooth::Wish::Yes => Answer::Yes,
            bluetooth::Wish::Send => Answer::Code(Zeroizing::new(self.code.read(cx).text().to_string())),
            bluetooth::Wish::No => Answer::No,
        };
        self.clear_code(cx);
        self.model.update(cx, |model, cx| model.ask(Ask::Answer(answer), cx));
    }

    /// Looks for networks, and again and again until another page is shown.
    fn scan(&self, scans: u64, cx: &mut Context<Self>) {
        let is_seen = self.sees(Page::Network, cx);
        self.model.update(cx, |model, cx| {
            if is_seen && model.machine().known().network.as_ref().is_some_and(|network| network.wifi_enabled) {
                model.ask(Ask::Scan, cx);
            }
        });
        let this = cx.weak_entity();
        nd::system::after(SCAN, move |cx| {
            let _ = this.update(cx, |this, cx| {
                if this.scans == scans {
                    this.scan(scans, cx);
                }
            });
        });
    }

    fn visit_network(&mut self, hidden: bool, window: &mut Window, cx: &mut Context<Self>) {
        if matches!(self.shown, Shown::Network(_)) {
            if hidden {
                self.stop_joining(window, cx);
                self.shown = Shown::Page(Page::Network.id());
            } else if self.joining.details.as_ref().is_none_or(|d| d.update(cx, |page, cx| page.sync(&self.model, cx)))
            {
                self.show(Shown::Page(Page::Network.id()), window, cx);
            }
        }
        if self.sees(Page::Network, cx) {
            let visit = self.joining.visit.get_or_insert_with(|| {
                let visit = network::Visit::new(cx);
                cx.observe(&visit, |_, _, cx| cx.notify()).detach();
                visit
            });
            visit.update(cx, |visit, cx| visit.sync(&self.model, cx));
        } else {
            self.joining.visit = None;
        }
        let field = self.joining.password.read(cx);
        if std::mem::take(&mut self.joining.submitted) && !hidden && self.joining.details.is_none() {
            let machine = self.model.read(cx).machine();
            let target = self
                .joining
                .to
                .as_ref()
                .and_then(|(name, _)| machine.network(name))
                .or_else(|| machine.wants_password());
            if let Some(n) = target
                && self.joining.asks(n, machine)
                && dwerg_setup::wifi::can_be_password(n.security, field.text())
            {
                self.join(Wish::Send(n.ssid.clone()), window, cx);
            }
        }
    }

    /// Forgets the password that is typed, and what it was for.
    fn stop_joining(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.joining.to = None;
        self.joining.visible = false;
        self.joining.submitted = false;
        self.joining.details = None;
        self.joining.password.update(cx, |password, cx| password.set_text("", window, cx));
        self.model.update(cx, Model::forget_refused);
    }

    /// Whether a key for Cider can be typed: it is installed, or the shell asks for the key.
    fn takes_token(&self, cx: &App) -> bool {
        self.asked.as_deref() == Some(TOKEN) || cider::is_installed(self.model.read(cx))
    }

    /// Where the key for Cider is typed.
    fn token(&self, cx: &mut Context<Self>) -> Option<prefs::Group> {
        if !self.takes_token(cx) {
            return None;
        }
        let this = cx.weak_entity();
        let save = move |window: &mut Window, cx: &mut App| {
            let _ = this.update(cx, |this, cx| this.save_token(window, cx));
        };
        Some(cider::group(&self.token, self.kept, self.marked() == Some(TOKEN), save, cx))
    }

    /// Puts the key for Cider that is typed in the keyring.
    fn save_token(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let key = Zeroizing::new(self.token.read(cx).text().trim().to_owned());
        self.token.update(cx, |token, cx| token.set_text("", window, cx));
        self.kept = Some(Kept::Saving);
        let (this, window) = (cx.weak_entity(), window.id());
        nd::system::spawn(cider::keep(key), move |is_kept, cx| {
            let closes = this.update(cx, |this, cx| {
                this.kept = Some(if is_kept { Kept::Saved } else { Kept::Refused });
                cx.notify();
                let closes = std::mem::take(&mut this.closes) && is_kept;
                if closes {
                    // Nobody is asked whether it closes this time.
                    this.close_users(false, cx);
                }
                closes
            });
            if closes.unwrap_or(false) {
                cx.close_window(window);
            }
        });
        cx.notify();
    }

    /// Joins or leaves a network.
    fn join(&mut self, wish: Wish, window: &mut Window, cx: &mut Context<Self>) {
        match &wish {
            Wish::Reveal => {
                self.joining.visible = !self.joining.visible;
                cx.notify();
                return;
            }
            Wish::Open(target) => {
                self.show(Shown::Network(target.title()), window, cx);
                let details = network::Details::new(target.clone(), self.joining.password.clone(), cx);
                cx.observe(&details, |_, _, cx| cx.notify()).detach();
                self.joining.details = Some(details);
                cx.notify();
                return;
            }
            Wish::SignIn(name) => {
                if let Some(visit) = &self.joining.visit {
                    visit.update(cx, |v, cx| v.open(name, cx));
                }
                return;
            }
            _ => {}
        }
        let machine = self.model.read(cx).machine();
        let network = match &wish {
            Wish::Join(name, security) => machine.network(name).filter(|it| it.security == *security).cloned(),
            Wish::Send(name) | Wish::Leave(name) => machine.network(name).cloned(),
            _ => None,
        };
        let is_its = network.as_ref().is_some_and(|network| self.joining.asks(network, machine));
        if matches!(wish, Wish::Stop)
            && let Some(name) =
                self.joining.to.as_ref().map(|(name, _)| name).or_else(|| machine.wants_password().map(|n| &n.ssid))
        {
            let row = format!("network-{name}-row");
            window.focus(format!("network-{name}"));
            window.scroll_into_view(cx, &row);
        }
        let typed = Zeroizing::new(self.joining.password.read(cx).text().to_string());
        self.stop_joining(window, cx);
        let ask = network.and_then(|network| match wish {
            Wish::Join(..) if network.known || !network.security.is_secured() || network.security.is_enterprise() => {
                Some(Ask::Join(network, None))
            }
            Wish::Join(name, _) => {
                self.joining.to = Some((name, network.security));
                focus(PASSWORD, window);
                None
            }
            Wish::Send(_) => is_its.then(|| Ask::Join(network, Some(typed))),
            Wish::Leave(_) => Some(Ask::Leave(network)),
            _ => None,
        });
        if let Some(ask) = ask {
            network::ask_before_disconnect(ask, &self.model, window, cx);
        }
        cx.notify();
    }

    /// Opens the page on which a setting is chosen.
    fn choose(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(record) = record(key).filter(|record| has_page(record)) else { return };
        self.show(Shown::Choice(&record.key), window, cx);
        self.families.update(cx, |families, cx| families.set_text("", window, cx));
        self.draft.shortcut.update(cx, |typed, cx| typed.set_text("", window, cx));
        self.names.update(cx, |names, cx| names.set_text("", window, cx));
        if key == PINNED || key == PROVIDERS {
            Self::read_programs(cx);
        }
        if key == PROVIDERS {
            let this = cx.weak_entity();
            nd::system::spawn(async { providers::all() }, move |providers, cx| {
                let _ = this.update(cx, |this, cx| this.offer_providers(providers, cx));
            });
        }
        if key == LAYOUTS {
            let this = cx.weak_entity();
            nd::system::spawn(async { dwerg_services::engines::Engines::read() }, move |engines, cx| {
                let _ = this.update(cx, |this, cx| this.offer_engines(engines, cx));
            });
        }
        if appearance::has_page(record) && !appearance::is_wallpaper(key) {
            // Something may have been installed since the last time. What was there is shown until this is read.
            self.reads += 1;
            let read = self.reads;
            let size = self.model.read(cx).now("appearance.cursor-size").and_then(Value::as_integer);
            let size = size.and_then(|size| size.try_into().ok()).unwrap_or(24);
            let this = cx.weak_entity();
            nd::system::spawn(async move { Installed::read(size) }, move |installed, cx| {
                let _ = this.update(cx, |this, cx| {
                    if this.reads == read {
                        this.offer(installed, cx);
                    }
                });
            });
        }
    }

    fn read_system(cx: &mut Context<Self>) {
        let this = cx.weak_entity();
        nd::system::spawn(crate::about::System::read(), move |system, cx| {
            let _ = this.update(cx, |this, cx| {
                this.system.get_or_insert(system);
                cx.notify();
            });
        });
    }

    fn read_programs(cx: &mut Context<Self>) {
        let this = cx.weak_entity();
        nd::system::spawn(async { Program::all() }, move |programs, cx| {
            let _ = this.update(cx, |this, cx| this.offer_programs(programs, cx));
        });
    }

    /// Takes the apps that are installed.
    pub fn offer_programs(&mut self, programs: Vec<Program>, cx: &mut Context<Self>) {
        self.model.update(cx, |model, cx| model.offer_programs(programs, cx));
    }

    /// Takes the apps that find something for the overview, each with whether it does so unasked.
    pub fn offer_providers(&mut self, providers: Vec<(String, bool)>, cx: &mut Context<Self>) {
        self.model.update(cx, |model, cx| model.offer_providers(providers, cx));
    }

    /// Takes what there is to choose from.
    pub fn offer(&mut self, installed: Installed, cx: &mut Context<Self>) {
        self.installed = Some(Rc::new(installed));
        cx.notify();
    }

    fn clear(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.searched.update(cx, |searched, cx| searched.set_text("", window, cx));
        cx.notify();
    }

    /// Lets go of the reader, which nobody would see any more.
    fn end_step(&mut self, cx: &mut Context<Self>) {
        if self.shown == Shown::Finger {
            self.model.update(cx, Model::stop_adding);
            self.shown = Shown::Page(place(Page::Fingerprint).id);
        }
    }

    fn find(&mut self, cx: &mut Context<Self>) {
        self.end_step(cx);
        if self.part == Part::Page || !self.is_narrow {
            self.part = Part::Finding;
        }
        self.is_to_find = true;
        cx.notify();
    }

    /// Ends the search. Says whether there was one.
    fn leave(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let was = self.is_searching(cx) || self.part == Part::Finding;
        if self.part == Part::Finding {
            self.part = Part::Page;
        }
        if was {
            self.clear(window, cx);
        }
        was
    }

    fn back(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.leave(window, cx) {
            self.finish_page(window, cx);
        }
    }

    /// Saving or removing an item always closes its editor, even with an empty search open.
    fn finish_page(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let parent = self.openers.last().map(|opener| opener.page.clone()).or_else(|| self.shown.above());
        if let Some(above) = parent {
            let left = self.openers.last().map(|opener| opener.query.clone()).unwrap_or_default();
            if let Shown::Choice(key) = &self.shown
                && above == Shown::Shortcuts
            {
                window.scroll_into_view(cx, &format!("{key}-row"));
            }
            self.show(above, window, cx);
            if !left.is_empty() {
                self.part = Part::Finding;
            }
            self.searched.update(cx, |searched, cx| searched.set_text(left, window, cx));
        } else {
            self.part = Part::List;
            cx.notify();
        }
    }

    fn is_searching(&self, cx: &App) -> bool {
        !self.searched.read(cx).text().trim().is_empty()
    }

    fn field(&self, cx: &App) -> TextField {
        let length = self.searched.read(cx).text().chars().count();
        search_field("search", &self.searched).label("Search Settings").select_on_focus(0..length)
    }

    fn list(&mut self, selected: Option<&'static str>, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let model = self.model.read(cx);
        let mut nodes = Vec::new();
        for (group, pages) in PAGES {
            let mut visible = pages.iter().copied().filter(|page| is_there(*page, model)).peekable();
            if visible.peek().is_none() {
                continue;
            }
            if !nodes.is_empty() {
                nodes.push(source_separator(format!("group-{group}"), ""));
            }
            nodes.extend(visible.map(|page| {
                let place = place(page);
                let icon = match page {
                    Page::Power if model.battery().is_some() => Icon::symbolic("battery-symbolic", Icon::Settings),
                    Page::Network if !model.machine().has_wifi() => {
                        Icon::symbolic("network-wired-symbolic", Icon::Globe)
                    }
                    _ => place.icon,
                };
                source_node(place.id, crate::pages::short_title(page, title(page, model))).icon(icon)
            }));
        }
        let height = self.sidebar_height;
        let fades = height > 0. && dwerg_setup_ui::navigation::list_height(&nodes, cx) > px(height);
        let selection = selected.map(|key| (key, height, nodes.len()));
        if selection != self.sidebar_at {
            self.sidebar_at = selection;
            if let Some(key) = selected {
                window.scroll_into_view(cx, &dwerg_setup_ui::navigation::row_id("pages", key));
            }
        }
        let view = cx.weak_entity();
        let list = dwerg_setup_ui::navigation::results(
            "pages",
            nodes,
            selected.map(Into::into),
            move |to, activate, window, cx| {
                if activate && let Some(page) = page(&to.id) {
                    let _ = view.update(cx, |this, cx| this.show(Shown::Page(place(page).id), window, cx));
                }
            },
        );
        let pane = div()
            .relative()
            .size_full()
            .on_resize(cx.listener(|this, size: &nd_ui::Resized, _, cx| {
                if this.sidebar_height != size.height {
                    this.sidebar_height = size.height;
                    cx.notify();
                }
            }))
            .child(list);
        if !fades {
            return pane.into_any_element();
        }
        Self::fade_edges(pane, cx.theme().surface.sidebar)
    }

    fn fade_edges(pane: Div, ground: gpui::Hsla) -> AnyElement {
        let fade = |angle| {
            div().absolute().left_0().right_0().h(px(20.)).bg(gpui::linear_gradient(
                angle,
                gpui::linear_color_stop(ground, 0.),
                gpui::linear_color_stop(ground.opacity(0.), 1.),
            ))
        };
        pane.child(fade(180.).top_0()).child(fade(0.).bottom_0()).into_any_element()
    }

    fn page(&self, is_narrow: bool, cx: &mut Context<Self>) -> AnyElement {
        let mut groups = Vec::new();
        let mut advanced = Vec::new();
        let on = |level: Level| {
            let is_it = move |record: &&Record| record.about.level == level && self.shown.has(record);
            working().filter(is_it)
        };
        match &self.shown {
            Shown::Choice(key) => return self.choice(key, is_narrow, cx),
            Shown::Firmware(device) => return crate::updates::notes(device, &self.model, is_narrow, cx),
            Shown::User(_) => return self.users_page(is_narrow, cx),
            Shown::Region(title) => return self.region_picker(title, is_narrow, cx),
            Shown::Device => {
                if let (Some(panel), Some(device)) = (&self.paired, self.paired_device(cx).cloned()) {
                    let weak = cx.weak_entity();
                    let headphones = move |w: &mut Window, cx: &mut App| {
                        let _ = weak.update(cx, |this, cx| this.show(Shown::Page(Page::Headphones.id()), w, cx));
                    };
                    groups.extend(panel.update(cx, |panel, cx| panel.groups(&device, &self.model, headphones, cx)));
                }
            }
            Shown::Network(_) => {
                if let Some(details) = &self.joining.details {
                    let weak = cx.weak_entity();
                    let back = Rc::new(move |window: &mut Window, cx: &mut App| {
                        let _ = weak.update(cx, |this, cx| this.show(Shown::Page(Page::Network.id()), window, cx));
                    });
                    let reduced = cx.reduce_motion()
                        || self.model.read(cx).now("motion.reduced").and_then(Value::as_bool) == Some(true);
                    return details.update(cx, |details, cx| details.page(is_narrow, reduced, back, cx));
                }
            }
            Shown::AddPrinter => groups.extend(self.add_printer(cx)),
            Shown::Printer(name, _) => groups.extend(self.queue(name, cx)),
            Shown::Defaults => groups.extend(self.default_apps(cx)),
            Shown::Startup => groups.extend(self.startup(cx)),
            Shown::FileTypes => groups.extend(self.file_types(cx)),
            Shown::AddStartup => groups.extend(self.choose_startup(cx)),
            Shown::Plugin(id, _) => {
                let layout = record(plugins::LAYOUT).map(|record| self.row(record, &record.key, is_narrow, cx));
                groups.extend(plugins::details(&self.plugins, id, layout, cx));
            }
            Shown::Plugins | Shown::Page("plugins") => {
                let layout = record(plugins::LAYOUT)
                    .filter(|_| self.plugins.read(cx).has_layouts(self.model.read(cx)))
                    .map(|record| self.row(record, &record.key, is_narrow, cx));
                groups.extend(plugins::groups(&self.plugins, &self.model, layout, cx));
            }
            Shown::Finger => return self.finger(cx),
            Shown::Command(at) => return self.command(*at, is_narrow, cx),
            Shown::Rule(at) => return self.rule(*at, is_narrow, cx),
            Shown::Shortcuts => {
                groups.push(prefs::group(None).above(self.keys_field(cx)));
                groups.extend(self.shortcuts(is_narrow, cx));
            }
            Shown::App(app) => {
                let rows = |level| {
                    on(level).map(|record| self.row(record, &record.key_of(app), is_narrow, cx)).collect::<Vec<_>>()
                };
                groups.push(prefs::group(None).rows(rows(Level::Shown)));
                advanced = rows(Level::Advanced);
            }
            Shown::Page(id) => {
                if *id == place(Page::Apps).id {
                    groups.push(self.app_choices(cx));
                    groups.push(self.apps(cx));
                }
                if *id == place(Page::Fingerprint).id {
                    groups.extend(fingers::groups(&self.model, cx));
                }
                match page(id) {
                    Some(Page::Users) => return self.users_page(is_narrow, cx),
                    Some(Page::Network) => {
                        let this = cx.weak_entity();
                        let does: network::Does = Rc::new(move |wish, window, cx| {
                            let _ = this.update(cx, |this, cx| this.join(wish, window, cx));
                        });
                        groups.extend(network::groups(&self.joining, &does, &self.model, cx));
                    }
                    Some(Page::Bluetooth) => {
                        let this = cx.weak_entity();
                        let does: bluetooth::Does = Rc::new(move |wish, window, cx| {
                            let _ = this.update(cx, |this, cx| this.answer(wish, window, cx));
                        });
                        groups.extend(bluetooth::groups(&self.code, &does, &self.model, cx));
                    }
                    Some(Page::Headphones) => groups.extend(crate::headphones::groups(&self.model, cx)),
                    Some(Page::About) => groups.push(crate::about::identity(cx)),
                    Some(Page::Power) => {
                        if let Some(battery) = self.model.read(cx).battery() {
                            groups.extend(crate::battery::groups(battery, self.battery_range, is_narrow, cx));
                        }
                        groups.extend(crate::battery::modes(&self.model, cx));
                    }
                    Some(Page::Sound) => groups.extend(sound::groups(&self.model, cx)),
                    Some(Page::Printers) => return self.printers(cx),
                    _ => {}
                }
                let displays = if *id == place(Page::Displays).id {
                    displays::groups(&self.displays, is_narrow, self.marked() == Some(DISPLAYS), cx)
                } else {
                    Vec::new()
                };
                let has_displays = !displays.is_empty();
                groups.extend(displays);
                if *id == Page::Screensaver.id() {
                    groups.push(prefs::group(None).above(self.saver_screen(is_narrow, cx)));
                }
                for (title, mut records) in page(id).map(homes).unwrap_or_default() {
                    if let Some(record) = records.iter().find(|r| r.key == "updates.check") {
                        let schedule = self.row(record, &record.key, is_narrow, cx);
                        groups.extend(crate::updates::group(
                            title,
                            &self.model,
                            schedule,
                            self.update_details,
                            is_narrow,
                            cx,
                        ));
                        continue;
                    }
                    if *id == Page::Screensaver.id()
                        && records.iter().any(|r| r.key == "power.screensaver")
                        && let Some(lock) = record("lock.on-screensaver")
                    {
                        records.push(lock);
                    }
                    records.retain(|record| {
                        !is_shortcut(record)
                            && self.model.read(cx).care.supports(&record.key)
                            && (record.key != plugins::LAYOUT || self.plugins.read(cx).has_layouts(self.model.read(cx)))
                    });
                    let is_playing = records.iter().any(|record| record.key.starts_with("now-playing."));
                    let is_asked = |record: &Record| self.asked.as_ref() == Some(&record.key);
                    let is_here = |record: &&Record| is_asked(record) || words::is_shown(record, self.model.read(cx));
                    let here = records.into_iter().filter(is_here);
                    let here = here.filter(|record| !has_displays || record.key != DISPLAYS);
                    let has_pictures =
                        |record: &&Record| [appearance::STYLE, LAYOUT, EDGE, saver::STYLE].contains(&&*record.key);
                    let (pictures, here): (Vec<_>, Vec<_>) = here.partition(has_pictures);
                    if *id == Page::Region.id() {
                        if !here.is_empty() {
                            groups.push(self.region_group(title, &here, is_narrow, cx));
                        }
                        continue;
                    }
                    if here.iter().any(|record| record.key == RULES) {
                        let is_marked = self.marked() == Some(RULES);
                        groups.push(windows::rules(is_marked, self.is_locked(cx), &self.model, cx));
                        continue;
                    }
                    if here.iter().any(|record| strip::is_list(&record.key)) {
                        groups.push(strip::group(&self.held, self.marked(), self.is_locked(cx), &self.model, cx));
                        continue;
                    }
                    let mut rows = Vec::new();
                    if pictures.iter().any(|record| record.key == LAYOUT) {
                        rows.extend(windows::layouts_of_displays(self.is_locked(cx), &self.model, cx));
                    }
                    let is_of_gestures = here.iter().any(|record| gestures::is_gesture(&record.key));
                    for record in here {
                        let row = self.row(record, &record.key, is_narrow, cx);
                        let is_gesture = gestures::is_gesture(&record.key);
                        rows.push(if is_gesture { self.row_of_gesture(row, &record.key, cx) } else { row });
                        if record.key == RESTORE {
                            rows.push(session::forget(&self.model, cx));
                        }
                        if record.key == "accessibility.large-text" {
                            rows.push(self.accessibility_link("fonts.scale", "Text Size", cx));
                        }
                        if record.key == BUTTONS {
                            rows.extend(windows::own_buttons(self.is_locked(cx), &self.model, cx));
                        }
                    }
                    if *id == Page::Accessibility.id() && title == "Typing" {
                        rows.push(self.accessibility_link("keyboard.repeat", "Repeat Keys", cx));
                    }
                    let mut group = prefs::group((!title.is_empty()).then(|| title.into())).rows(rows);
                    if let Some(picture) = is_of_gestures.then(|| self.gesture(cx)).flatten() {
                        group = group.above(picture);
                    }
                    for record in pictures {
                        let draw = match &*record.key {
                            LAYOUT => windows::layouts,
                            EDGE => bar::edges,
                            saver::STYLE => saver::gallery,
                            _ => appearance::styles,
                        };
                        let pictures = self.with(record, cx, |now, set| draw(now, is_narrow, set, &self.model, cx));
                        let trouble = trouble(&record.key, &self.model, cx);
                        let mark = (self.marked() == Some(&*record.key)).then(|| prefs::mark(cx).inset(px(-8.)));
                        let pictures = v_flex()
                            .id(format!("{}-row", record.key))
                            .relative()
                            .w_full()
                            .gap(px(8.))
                            .children(mark)
                            .child(pictures)
                            .children(trouble);
                        group = group.beside(dot(record, self.model.read(cx), cx)).above(pictures.into_any_element());
                    }
                    groups.push(group);
                    if is_playing {
                        groups.extend(self.token(cx));
                    }
                }
                if *id == Page::About.id() {
                    groups.extend(crate::about::device(self, is_narrow, cx));
                    groups.extend(crate::about::groups(self.system.as_ref(), is_narrow, cx));
                }
                if *id == place(Page::Privacy).id {
                    groups.push(shares::group(&self.model, cx));
                    groups.push(nearby::group(&self.model, self.marked() == Some(SHARING), cx));
                }
                if *id == place(Page::Keyboard).id {
                    groups.push(self.to_shortcuts(cx));
                }
                for record in on(Level::Shown).filter(|record| record.key.contains('*') && page(id) != Some(Page::Apps))
                {
                    let row = |app: String| {
                        let state = self.model.read(cx);
                        let (label, picture) = (state.name_of(&app), state.program(&app).and_then(picture));
                        row(Said { label, picture, ..Said::default() }, record, &record.key_of(&app), &self.model, cx)
                    };
                    groups.push(self.of_apps("Apps", row, cx));
                }
                let of_all = on(Level::Advanced).filter(|record| !record.key.contains('*'));
                advanced.extend(of_all.map(|record| {
                    let row = self.row(record, &record.key, is_narrow, cx);
                    let is_gesture = gestures::is_gesture(&record.key);
                    if is_gesture { self.row_of_gesture(row, &record.key, cx) } else { row }
                }));
            }
        }
        if self.shown == Shown::Page(Page::Accessibility.id()) {
            let click = self.accessibility_link("mouse.double-click", "Double Click Time", cx);
            groups.push(prefs::group(Some("Pointing".into())).rows([click]));
        }
        if !advanced.is_empty() {
            groups.push(self.advanced(advanced, cx));
        }
        if let Shown::App(app) = &self.shown {
            groups.extend(self.defaults_for(app, cx));
        }
        let mut groups: Vec<_> =
            groups.into_iter().filter(|group| !group.is_empty()).map(|group| group.build(cx)).collect();
        // Some pages have nothing of the user's file.
        if working().any(|record| self.shown.has(record) && self.model.read(cx).software.supports(&record.key)) {
            groups.push(self.reset(cx));
        }
        prefs::page(format!("{:?}", self.shown), is_narrow, groups)
    }

    /// The row that opens what few people need, and that under it.
    fn advanced(&self, rows: Vec<AnyElement>, cx: &mut Context<Self>) -> prefs::Group {
        let is_open = self.open.contains(&self.shown);
        let (icon, name) = if is_open {
            (Icon::ChevronDown, "Hide Advanced Settings")
        } else {
            (Icon::ChevronRight, "Show Advanced Settings")
        };
        let toggle = |this: &mut Self, cx: &mut Context<Self>| {
            if !this.open.remove(&this.shown) {
                this.open.insert(this.shown.clone());
            }
            cx.notify();
        };
        let button = icon_button("advanced", icon)
            .tooltip(name)
            .focusable()
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| toggle(this, cx)));
        let this = cx.weak_entity();
        let press = move |_: &mut Window, cx: &mut App| {
            let _ = this.update(cx, toggle);
        };
        let row = prefs::row("advanced-row".into(), "Advanced").control(button).on_press(press).build(cx);
        prefs::group(None).rows([row]).rows(rows.into_iter().filter(|_| is_open))
    }

    /// A setting on its own page.
    fn row(&self, record: &'static Record, key: &str, is_narrow: bool, cx: &App) -> AnyElement {
        let label = words::short(record, self.model.read(cx)).to_owned();
        let is_marked = self.marked() == Some(key);
        if key == plugins::LAYOUT {
            return self.plugins.read(cx).layout(record, &self.model, is_narrow, is_marked, cx);
        }
        row(Said { label, is_narrow, is_marked, ..Said::default() }, record, key, &self.model, cx)
    }

    /// Shows the gesture that was just given something else to do.
    fn look_at_gestures(&mut self, cx: &App) {
        let model = self.model.read(cx);
        let all: Vec<_> = working().filter(|record| gestures::is_gesture(&record.key)).collect();
        let now: Vec<_> = all.iter().map(|record| model.now(&record.key).cloned()).collect();
        let was = std::mem::replace(&mut self.gestures, now);
        let changed = all.iter().zip(&was).zip(&self.gestures).filter(|((_, was), now)| was != now);
        let changed: Vec<_> = changed.map(|((record, _), _)| record.key.clone()).collect();
        // A reset is of all.
        if let [key] = &changed[..] {
            self.gesture = Some(key.clone());
            self.hovers += 1;
        }
    }

    /// The picture of the gesture that is shown, or else of the first one that does something.
    fn gesture(&self, cx: &App) -> Option<AnyElement> {
        let model = self.model.read(cx);
        let is_open = self.open.contains(&self.shown);
        let is_there =
            |record: &&Record| (record.about.level == Level::Shown || is_open) && words::has_effect(&record.key, model);
        let all = working().filter(|record| gestures::is_gesture(&record.key)).filter(is_there);
        let all: Vec<_> = all.collect();
        let shown = all.iter().find(|record| self.gesture.as_ref() == Some(&record.key));
        let record = shown.or_else(|| all.iter().find(|record| gestures::does_something(record, model)));
        let record = record.or(all.first())?;
        let room = if self.is_narrow { self.width - 36. } else { self.width - f32::from(SIDEBAR) - 48. };
        gestures::picture(record, room, &self.model, cx)
    }

    /// The row of a gesture, which has the picture once the pointer rests on it.
    fn row_of_gesture(&self, row: AnyElement, key: &str, cx: &Context<Self>) -> AnyElement {
        let (this, key) = (cx.weak_entity(), key.to_owned());
        let over = move |is_over: &bool, _: &mut Window, cx: &mut App| {
            let (is_over, late, key) = (*is_over, this.clone(), key.clone());
            let hover = this.update(cx, |this, _| {
                this.hovers += 1;
                this.hovers
            });
            let Some(hover) = hover.filter(|_| is_over) else { return };
            nd::system::after(RESTS, move |cx| {
                let _ = late.update(cx, |this, cx| {
                    if this.hovers == hover {
                        this.gesture = Some(key);
                        cx.notify();
                    }
                });
            });
        };
        div().w_full().on_hover(over).child(row).into_any_element()
    }

    /// Makes something of a setting that is no row.
    fn with<T>(&self, record: &'static Record, cx: &App, make: impl FnOnce(&Now<'_>, &crate::control::Set) -> T) -> T {
        let state = self.model.read(cx);
        let now = Now {
            record,
            name: record.about.label.to_owned(),
            key: &record.key,
            value: state.value(record, &record.key),
            disabled: self.is_locked(cx),
        };
        make(&now, &set(&record.key, &self.model))
    }

    /// The row that opens the list of all shortcuts.
    fn to_shortcuts(&self, cx: &Context<Self>) -> prefs::Group {
        let this = cx.weak_entity();
        let open = Rc::new(move |window: &mut Window, cx: &mut App| {
            let _ = this.update(cx, |this, cx| this.show(Shown::Shortcuts, window, cx));
        });
        let press = open.clone();
        let button = icon_button("shortcuts", Icon::ChevronRight)
            .tooltip("Keyboard Shortcuts")
            .focusable()
            .on_click(move |_: &ClickEvent, window, cx| open(window, cx));
        let row = prefs::row("shortcuts-row".into(), "Keyboard Shortcuts").control(button);
        prefs::group(None).rows([row.on_press(move |window, cx| press(window, cx)).build(cx)])
    }

    fn keys_field(&self, cx: &App) -> AnyElement {
        let length = self.keys.read(cx).text().chars().count();
        search_field("search-shortcuts", &self.keys)
            .label("Search Shortcuts")
            .select_on_focus(0..length)
            .into_any_element()
    }

    /// The shortcuts that are looked for, or all.
    fn shortcuts(&self, is_narrow: bool, cx: &App) -> Vec<prefs::Group> {
        let (wanted, model) = (self.keys.read(cx).text().trim().to_owned(), self.model.read(cx));
        let mut groups = Vec::new();
        for (title, records) in homes(Page::Keyboard) {
            if records.iter().any(|record| record.key == COMMANDS) {
                let is_marked = self.marked() == Some(COMMANDS);
                groups.extend(shortcuts::commands(&wanted, is_marked, self.is_locked(cx), &self.model, cx));
                continue;
            }
            let here = records.into_iter().filter(|record| is_shortcut(record));
            let here = here.filter(|record| shortcuts::is_wanted(record, &wanted, model));
            let rows: Vec<_> = here.map(|record| self.row(record, &record.key, is_narrow, cx)).collect();
            if !rows.is_empty() {
                groups.push(prefs::group(Some(title.into())).rows(rows));
            }
        }
        if groups.is_empty() {
            groups.push(prefs::group(None).above(nothing_found(&wanted)));
        }
        groups
    }

    /// One of the user's own shortcuts.
    fn command(&self, at: usize, is_narrow: bool, cx: &mut Context<Self>) -> AnyElement {
        let this = cx.weak_entity();
        let leave =
            move |window: &mut Window, cx: &mut App| _ = this.update(cx, |this, cx| this.finish_page(window, cx));
        let parts = self.draft.page(at, is_narrow, self.is_locked(cx), leave, &self.model, cx);
        prefs::page(format!("{:?}", self.shown), is_narrow, parts)
    }

    /// One of the rules for windows.
    fn rule(&self, at: usize, is_narrow: bool, cx: &mut Context<Self>) -> AnyElement {
        let this = cx.weak_entity();
        let leave =
            move |window: &mut Window, cx: &mut App| _ = this.update(cx, |this, cx| this.finish_page(window, cx));
        let this = cx.weak_entity();
        let put: windows::PutPart = Rc::new(move |name, value, cx| {
            let _ = this.update(cx, |this, cx| {
                match value {
                    Some(value) => drop(this.rule.does.insert(name.into(), value)),
                    None => drop(this.rule.does.remove(name)),
                }
                cx.notify();
            });
        });
        let parts = self.rule.page(at, is_narrow, &put, leave, &self.model, cx);
        prefs::page(format!("{:?}", self.shown), is_narrow, parts)
    }

    /// The step in which a finger is added.
    fn finger(&self, cx: &mut Context<Self>) -> AnyElement {
        let this = cx.weak_entity();
        let leave =
            move |window: &mut Window, cx: &mut App| _ = this.update(cx, |this, cx| this.finish_page(window, cx));
        fingers::step(&self.model, leave, cx)
    }

    /// The page on which a setting is chosen.
    fn choice(&self, key: &'static str, is_narrow: bool, cx: &mut Context<Self>) -> AnyElement {
        let Some(record) = record(key) else { return div().into_any_element() };
        let installed = self.installed.clone().unwrap_or_default();
        let id = format!("{:?}", self.shown);
        if appearance::is_font(key) {
            return self.font_choice(record, &installed, id, is_narrow, cx);
        }
        if key == LAYOUTS {
            return self.layouts(record, id, is_narrow, cx);
        }
        if workspaces::has_page(record) {
            return prefs::page(id, is_narrow, workspaces::page(record, self.is_locked(cx), &self.model, cx));
        }
        if key == TILES {
            return prefs::page(id, is_narrow, bar::tiles(record, self.is_locked(cx), &self.model, cx));
        }
        if key == PROVIDERS {
            return prefs::page(id, is_narrow, providers::page(record, self.is_locked(cx), &self.model, cx));
        }
        if key == PINNED {
            let is_locked = self.is_locked(cx);
            let programs = self.model.read(cx).programs();
            let mut parts = bar::pins(record, programs, is_locked, &self.model, cx);
            if let Some(programs) = programs {
                let wanted = self.names.read(cx).text().trim().to_owned();
                parts.push(self.names_field("Search Apps", cx));
                let others = bar::others(programs, &wanted, is_locked, &self.model, cx);
                parts.push(others.unwrap_or_else(|| nothing_found(&wanted)));
            }
            return prefs::page(id, is_narrow, parts);
        }
        if key == OPTIONS {
            let wanted = self.names.read(cx).text().trim().to_owned();
            let mut parts: Vec<_> = trouble(key, &self.model, cx).into_iter().collect();
            let field = div().flex_1().min_w_0().child(self.names_field("Search Options", cx));
            let dot = dot(record, self.model.read(cx), cx);
            parts.push(h_flex().w_full().items_center().gap(px(8.)).child(field).children(dot).into_any_element());
            let groups = keyboard::options(&wanted, self.is_locked(cx), &self.model, cx);
            if groups.is_empty() {
                parts.push(nothing_found(&wanted));
            }
            parts.extend(groups.into_iter().map(|group| group.build(cx)));
            return prefs::page(id, is_narrow, parts);
        }
        if is_shortcut(record) {
            let parts = shortcuts::page(record, &self.draft.shortcut, self.is_locked(cx), &self.model, cx);
            return prefs::page(id, is_narrow, parts);
        }
        let groups = self.with(record, cx, |now, set| {
            if appearance::is_wallpaper(key) {
                let said = Said { label: record.about.label.to_owned(), is_chosen: true, is_narrow, ..Said::default() };
                let mut parts = appearance::wallpaper_page(
                    now,
                    row(said, record, key, &self.model, cx),
                    is_narrow,
                    &self.model,
                    cx,
                );
                if let Some(folder) = crate::window::record(crate::gallery::FOLDER) {
                    let row = self.row(folder, &folder.key, is_narrow, cx);
                    parts.push(prefs::group(None).rows([row]).build(cx));
                }
                let room = if is_narrow { self.width - 36. } else { self.width - f32::from(SIDEBAR) - 48. };
                let columns = if room >= 536. {
                    4
                } else if room >= 400. {
                    3
                } else {
                    2
                };
                parts.extend(self.model.read(cx).gallery.sections(now, set, &self.model, columns, cx));
                parts
            } else {
                let themes = match key {
                    "appearance.icons" => &installed.icons,
                    "appearance.gtk3-theme" => &installed.gtk,
                    _ => &installed.cursors,
                };
                let mut groups = appearance::themes_page(now, themes, set, cx);
                if let Some(trouble) = trouble(key, &self.model, cx) {
                    groups.insert(0, trouble);
                }
                groups
            }
        });
        prefs::page(id, is_narrow, groups)
    }

    /// Whether nothing can be written now.
    fn is_locked(&self, cx: &App) -> bool {
        self.model.read(cx).broken().is_some_and(|(_, is_locked)| is_locked)
    }

    /// The font that is looked at, or that is set.
    fn looked_at(&self, key: &str, cx: &App) -> Font {
        let now = || Font::read(self.model.read(cx).now(key).and_then(Value::as_str).unwrap_or_default());
        self.font.clone().unwrap_or_else(now)
    }

    fn font_choice(
        &self,
        record: &'static Record,
        installed: &Installed,
        id: String,
        is_narrow: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let font = self.looked_at(&record.key, cx);
        let is_code = record.key == "fonts.monospace";
        let wanted = self.families.read(cx).text().trim().to_lowercase();
        let is_it =
            |family: &&Family| (family.is_monospaced || !is_code) && family.name.to_lowercase().contains(&wanted);
        // The one that is set stays in the list when it is not installed, or not made for this.
        let set = Font::read(self.model.read(cx).now(&record.key).and_then(Value::as_str).unwrap_or_default());
        let set = Some(set.family()).filter(|set| {
            let is_there = |family: &Family| family.name == *set && (family.is_monospaced || !is_code);
            !set.is_empty() && set.to_lowercase().contains(&wanted) && !installed.fonts.iter().any(is_there)
        });
        let names = set.into_iter().chain(installed.fonts.iter().filter(is_it).map(|family| &*family.name));
        let nodes = names.map(|name| source_node(name.to_owned(), name.to_owned()));
        let selected = cx.listener(|this, to: &SourceSelected, _, cx| {
            let Shown::Choice(key) = this.shown else { return };
            if this.is_locked(cx) {
                return;
            }
            let font = this.looked_at(key, cx);
            if font.family() != &*to.id {
                this.font = Some(Font { families: to.id.to_string(), size: font.size, ..Font::default() });
                cx.notify();
            }
        });
        let list = dwerg_setup_ui::navigation::results(
            "families",
            nodes.collect(),
            Some(font.family().to_owned().into()),
            move |row, _, window, cx| selected(row, window, cx),
        );
        let this = cx.weak_entity();
        let to: appearance::ToFont = Rc::new(move |font, cx| {
            let _ = this.update(cx, |this, cx| {
                this.font = Some(font);
                cx.notify();
            });
        });
        let mut parts = self.with(record, cx, |now, _| appearance::font_page(now, &font, &installed.fonts, &to, cx));
        let length = self.families.read(cx).text().chars().count();
        let field = search_field("search-fonts", &self.families).label("Search Fonts").select_on_focus(0..length);
        parts.push(field.into_any_element());
        parts.push(div().flex_1().min_h_0().w_full().child(list).into_any_element());
        prefs::still_page(id, is_narrow, parts)
    }

    fn names_field(&self, label: &'static str, cx: &App) -> AnyElement {
        let length = self.names.read(cx).text().chars().count();
        search_field("search-names", &self.names).label(label).select_on_focus(0..length).into_any_element()
    }

    /// The layouts in use, and a list to add another from.
    fn layouts(&self, record: &'static Record, id: String, is_narrow: bool, cx: &mut Context<Self>) -> AnyElement {
        let wanted = self.names.read(cx).text().trim().to_owned();
        let (mut parts, others) = keyboard::layouts(record, &wanted, self.is_locked(cx), &self.model, cx);
        parts.extend(keyboard::methods(&self.engines, &wanted, self.is_locked(cx), &self.model, cx));
        let Some(others) = others else { return prefs::page(id, is_narrow, parts) };
        parts.push(self.names_field("Search Layouts", cx));
        if others.is_empty() {
            parts.push(nothing_found(&wanted));
            return prefs::page(id, is_narrow, parts);
        }
        let list = dwerg_setup_ui::layout_picker::list(
            others,
            self.layout.clone(),
            cx.listener(|this, to: &SourceSelected, _, cx| {
                this.layout = Some(to.id.to_string());
                cx.notify();
            }),
        );
        parts.push(list);
        prefs::still_page(id, is_narrow, parts)
    }

    /// Sets the font that is looked at, and goes back.
    fn take_font(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let (Shown::Choice(key), Some(font)) = (&self.shown, self.font.take()) {
            self.model.update(cx, |model, cx| model.set(key, Some(font.to_string().into()), cx));
        }
        self.finish_page(window, cx);
    }

    /// A row for each app that is looked for: those that are installed, and those that something is set for.
    fn of_apps(
        &self,
        title: impl Into<Option<&'static str>>,
        row: impl Fn(String) -> AnyElement,
        cx: &App,
    ) -> prefs::Group {
        let wanted = self.names.read(cx).text().trim().to_lowercase();
        let state = self.model.read(cx);
        let is_wanted = |(name, app): &(String, String)| {
            let text = format!("{name} {app}").to_lowercase();
            wanted.split_whitespace().all(|word| text.contains(word))
        };
        let group = prefs::group(title.into().map(Into::into)).above(self.names_field("Search Apps", cx));
        let mut rows: Vec<_> = state.all_apps().into_iter().filter(is_wanted).map(|(_, app)| row(app)).collect();
        if rows.is_empty() {
            rows.push(prefs::row("no-apps".into(), "No Apps").dimmed(true).build(cx));
        }
        group.rows(rows)
    }

    fn app_choices(&self, cx: &Context<Self>) -> prefs::Group {
        let links = [("default-apps", Shown::Defaults), ("startup-apps", Shown::Startup)];
        prefs::group(None).rows(links.into_iter().map(|(id, page)| {
            let title = page.title(self.model.read(cx));
            let view = cx.weak_entity();
            let open = move |window: &mut Window, cx: &mut App| {
                let _ = view.update(cx, |view, cx| view.show(page.clone(), window, cx));
            };
            let press = open.clone();
            let button = icon_button(id, Icon::ChevronRight)
                .tooltip(title.clone())
                .focusable()
                .on_click(move |_: &ClickEvent, window, cx| open(window, cx));
            prefs::row(format!("{id}-row"), title).control(button).on_press(press).build(cx)
        }))
    }

    /// The apps, each with a page of its own.
    fn apps(&self, cx: &Context<Self>) -> prefs::Group {
        let (this, changed) = (cx.weak_entity(), self.changed(cx));
        let row = |app: String| {
            let is_changed = changed.iter().any(|(record, key)| *key == record.key_of(&app));
            let state = self.model.read(cx);
            let (this, to, name) = (this.clone(), app.clone(), state.name_of(&app));
            let open = Rc::new(move |window: &mut Window, cx: &mut App| {
                let _ = this.update(cx, |this, cx| this.show(Shown::App(to.clone()), window, cx));
            });
            let press = open.clone();
            let button = icon_button(format!("app-{app}"), Icon::ChevronRight)
                .tooltip(name.clone())
                .focusable()
                .on_click(move |_: &ClickEvent, window, cx| open(window, cx));
            let row = prefs::row(format!("app-{app}-row"), name)
                .before(state.program(&app).and_then(picture))
                .note(is_changed.then_some("Changed"))
                .control(button);
            row.on_press(move |window, cx| press(window, cx)).build(cx)
        };
        self.of_apps("Installed Apps", row, cx)
    }

    /// What the user has changed on what is shown, and can change here.
    fn changed(&self, cx: &App) -> Vec<(&'static Record, String)> {
        // The list says of an app that it is changed whatever page the setting is on.
        let lists_apps = self.shown == Shown::Page(place(Page::Apps).id);
        let is_here = |record: &Record| {
            (self.shown.has(record) || lists_apps && record.key.contains('*')) && record.about.more.waits.is_none()
        };
        let mut changed = self.model.read(cx).changed(is_here);
        // It has more than its page shows, and is asked about.
        changed.retain(|(record, _)| record.key != DISPLAYS);
        if let Shown::App(app) = &self.shown {
            changed.retain(|(record, key)| *key == record.key_of(app));
        }
        changed
    }

    fn reset(&self, cx: &mut Context<Self>) -> AnyElement {
        let disabled = self.is_locked(cx) || self.changed(cx).is_empty() && self.changed_displays(cx).is_empty();
        let button = button("reset", "Reset This Page…")
            .tab_stop(!disabled)
            .disabled(disabled)
            .on_click(cx.listener(|this, _: &ClickEvent, window, cx| this.ask_to_reset(window, cx)));
        h_flex().id("reset-row").py(px(10.)).my(px(-10.)).justify_center().child(button).into_any_element()
    }

    /// What a reset changes of the displays.
    fn changed_displays(&self, cx: &App) -> Vec<String> {
        match self.shown {
            Shown::Page(id) if id == Page::Displays.id() => self.displays.read(cx).lines(cx),
            Shown::Page(id) if id == Page::Windows.id() => windows::lines(self.model.read(cx)),
            _ => Vec::new(),
        }
    }

    /// Says what a reset changes, and does it after a yes.
    fn ask_to_reset(&self, window: &mut Window, cx: &mut Context<Self>) {
        let (changed, model) = (self.changed(cx), self.model.clone());
        let line = |(record, key): &(&'static Record, String)| {
            let state = model.read(cx);
            let of = state.app(record, key).filter(|app| self.shown != Shown::App((*app).to_owned()));
            let of = of.map(|app| format!(", {}", state.name_of(app))).unwrap_or_default();
            let says = |value| said_here(record, value, state);
            let [now, then] = [state.value(record, key), state.beneath(record, key).1].map(says);
            format!("{}{of}: {now} → {then}", record.about.label)
        };
        let displays = self.changed_displays(cx);
        let lines: Vec<_> = changed.iter().map(line).chain(displays.iter().cloned()).collect();
        let has_layouts = self.shown == Shown::Page(Page::Windows.id());
        let displays = (!displays.is_empty() && !has_layouts).then(|| self.displays.clone());
        let title = format!("Reset {}?", self.shown.title(self.model.read(cx)));
        window.confirm(cx, title, Some(lines.join("\n").into()), "Reset", move |yes, cx| {
            if yes {
                model.update(cx, |model, cx| {
                    changed.iter().for_each(|(_, key)| model.set(key, None, cx));
                    if has_layouts {
                        windows::reset(model, cx);
                    }
                });
                if let Some(displays) = displays {
                    displays.update(cx, |displays, cx| displays.reset(cx));
                }
            }
        });
    }

    fn found(&self, text: &str, is_narrow: bool, cx: &mut Context<Self>) -> AnyElement {
        let mut found = search(text);
        found.retain(|record| {
            record.about.more.waits.is_none()
                && self.model.read(cx).care.supports(&record.key)
                && self.model.read(cx).software.supports(&record.key)
                && is_there(record.about.page, self.model.read(cx))
                && (record.key != plugins::LAYOUT || self.plugins.read(cx).has_layouts(self.model.read(cx)))
        });
        let live: Vec<_> = [
            Page::Network,
            Page::Bluetooth,
            Page::Headphones,
            Page::Sound,
            Page::Printers,
            Page::Apps,
            Page::Power,
            Page::About,
            Page::Region,
            Page::Users,
        ]
        .into_iter()
        .filter(|page| is_there(*page, self.model.read(cx)))
        .filter_map(|page| destination(page, text).map(|target| (page, target)))
        .collect();
        let mut pages: Vec<Page> = live.iter().map(|(page, _)| *page).collect();
        let show_plugins = plugins::matches(text) || self.plugins.read(cx).contains(text);
        if show_plugins {
            pages.push(Page::Plugins);
        }
        for record in &found {
            if !pages.contains(&record.about.page) {
                pages.push(record.about.page);
            }
        }
        if pages.is_empty() {
            let clear = button("clear-search", "Clear Search")
                .focusable()
                .on_click(cx.listener(|this, _: &ClickEvent, window, cx| this.clear(window, cx)));
            let title = format!("No Results for “{text}”");
            return status_page(title).icon(Icon::Search).child(clear).into_any_element();
        }
        let groups = pages.into_iter().map(|page| {
            let place = place(page);
            let rows = found.iter().filter(|record| record.about.page == page);
            let rows: Vec<_> = rows.flat_map(|record| self.found_rows(record, is_narrow, cx)).collect();
            let name = title(page, self.model.read(cx));
            let to_page = live.iter().find(|(p, _)| *p == page).map(|(_, target)| {
                let target = target.clone();
                let label =
                    if page == Page::Sound { "Devices and Volume".into() } else { target.title(self.model.read(cx)) };
                let query = text.to_lowercase();
                let open = button(format!("open-{}", place.id), "Open")
                    .tooltip(format!("Open {label}"))
                    .focusable()
                    .on_click(cx.listener(move |view, _: &ClickEvent, window, cx| {
                        view.show(target.clone(), window, cx);
                        if page == Page::About
                            && query
                                .split_whitespace()
                                .any(|word| matches!(word, "firmware" | "software" | "updates" | "update" | "packages"))
                        {
                            view.update_details = true;
                        }
                        if page == Page::Power
                            && !matches!(query.as_str(), "battery" | "power")
                            && let Some(profiles) = &view.model.read(cx).machine().known().profiles
                        {
                            let profile = profiles
                                .available
                                .iter()
                                .find(|mode| query.contains(mode.to_wire()))
                                .unwrap_or(&profiles.active);
                            view.mark(&format!("mode-{}", profile.to_wire()), window, cx);
                        }
                    }));
                prefs::row(format!("open-{}-row", place.id), label).control(open).build(cx)
            });
            let plugins = (page == Page::Plugins && show_plugins).then(|| {
                prefs::row("plugins-row".into(), "Plugins").control(self.plugins_button("Open Plugins", cx)).build(cx)
            });
            prefs::group(Some(name.into())).icon(place.icon).rows(to_page).rows(plugins).rows(rows).build(cx)
        });
        let groups = groups.collect();
        prefs::page(format!("found-{text}"), is_narrow, groups)
    }

    /// A setting among what was found: once for each app that something is set for where it is of apps.
    fn found_rows(&self, record: &'static Record, is_narrow: bool, cx: &Context<Self>) -> Vec<AnyElement> {
        if record.key == plugins::LAYOUT {
            return vec![self.row(record, &record.key, is_narrow, cx)];
        }
        let label = words::found(record, self.model.read(cx)).to_owned();
        if record.key == region::WORLD {
            let open = self.opens(record.key.clone(), "Open World Clocks", Page::Region, cx);
            return vec![prefs::row(format!("{}-row", record.key), label).control(open).build(cx)];
        }
        if record.key == DISPLAYS && !self.model.read(cx).outputs().is_empty() {
            let open = self.opens(record.key.clone(), "Open Displays", Page::Displays, cx);
            return vec![prefs::row(format!("{}-row", record.key), label).control(open).build(cx)];
        }
        if record.key == COMMANDS {
            let this = cx.weak_entity();
            let open =
                button(record.key.clone(), "Open Shortcuts").focusable().on_click(move |_: &ClickEvent, window, cx| {
                    let _ = this.update(cx, |this, cx| this.show(Shown::Shortcuts, window, cx));
                });
            return vec![prefs::row(format!("{COMMANDS}-row"), label).control(open).build(cx)];
        }
        if record.key == RULES {
            let this = cx.weak_entity();
            let open =
                button(record.key.clone(), "Open Window Rules").focusable().on_click(move |_: &ClickEvent, _, cx| {
                    let _ = this.update(cx, |this, cx| this.open(RULES, cx));
                });
            return vec![prefs::row(format!("{RULES}-row"), label).control(open).build(cx)];
        }
        if strip::is_list(&record.key) {
            let open = self.opens(record.key.clone(), "Open Bar and Dock", Page::Bar, cx);
            return vec![prefs::row(format!("{}-row", record.key), label).control(open).build(cx)];
        }
        if !record.key.contains('*') {
            let said = Said { label, is_found: true, is_narrow, ..Said::default() };
            let mut rows = vec![row(said, record, &record.key, &self.model, cx)];
            if record.key == RESTORE {
                rows.push(session::forget(&self.model, cx));
            }
            return rows;
        }
        let apps: Vec<_> = self.model.read(cx).apps().into_iter().map(ToOwned::to_owned).collect();
        if apps.is_empty() {
            let open = self.opens(record.key.clone(), "Open Apps", Page::Apps, cx);
            return vec![prefs::row(format!("{}-row", record.key), label).control(open).build(cx)];
        }
        let rows = apps.into_iter().map(|app| {
            let key = record.key_of(&app);
            row(
                Said {
                    label: label.clone(),
                    of: Some(self.model.read(cx).name_of(&app)),
                    is_found: true,
                    ..Said::default()
                },
                record,
                &key,
                &self.model,
                cx,
            )
        });
        rows.collect()
    }

    /// A button in place of a control, that opens the page with it.
    fn opens(&self, id: String, name: &'static str, to: Page, cx: &Context<Self>) -> Button {
        let this = cx.weak_entity();
        button(id, name).focusable().on_click(move |_: &ClickEvent, window, cx| {
            let _ = this.update(cx, |this, cx| this.show(Shown::Page(place(to).id), window, cx));
        })
    }

    fn plugins_button(&self, label: &'static str, cx: &Context<Self>) -> Button {
        button("plugins", label).tooltip("Manage Plugins").focusable().on_click(cx.listener(
            |this, _: &ClickEvent, window, cx| {
                let install = this.searched.read(cx).text().to_lowercase().contains("install");
                this.show(Shown::Plugins, window, cx);
                if install {
                    this.mark("install-plugin", window, cx);
                }
            },
        ))
    }

    /// What is done with all of what is shown, at the end of the header.
    fn ends(&self, cx: &mut Context<Self>) -> Vec<Button> {
        if self.is_searching(cx) {
            return Vec::new();
        }
        if self.shown.page() == Some(Page::Users.id()) {
            return self.user_buttons(cx);
        }
        if let Shown::Region(title) = self.shown {
            return vec![self.region_apply(title, cx)];
        }
        if self.shown == Shown::Page(Page::Apps.id()) {
            return vec![self.plugins_button("Plugins", cx)];
        }
        if matches!(self.shown, Shown::Choice(key) if appearance::is_font(key)) {
            let disabled = self.font.is_none() || self.is_locked(cx);
            let select = button("select-font", "Select")
                .variant(ButtonVariant::Accent)
                .tab_stop(!disabled)
                .disabled(disabled)
                .on_click(cx.listener(|this, _: &ClickEvent, window, cx| this.take_font(window, cx)));
            return vec![select];
        }
        if self.shown == Shown::Choice(LAYOUTS) {
            let disabled = self.layout.is_none() || self.is_locked(cx);
            let add = button("add-layout", "Add")
                .variant(ButtonVariant::Accent)
                .tab_stop(!disabled)
                .disabled(disabled)
                .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                    if let Some(name) = this.layout.take() {
                        this.model.update(cx, |model, cx| keyboard::add(name, model, cx));
                        this.names.update(cx, |names, cx| names.set_text("", window, cx));
                    }
                }));
            return vec![add];
        }
        if let Shown::Command(at) = self.shown {
            let disabled = self.is_locked(cx) || !self.draft.is_right(cx);
            let keep = button("keep-command", if self.draft.was.is_none() { "Add" } else { "Save" })
                .variant(ButtonVariant::Accent)
                .tab_stop(!disabled)
                .disabled(disabled)
                .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                    this.draft.keep(at, &this.model, cx);
                    this.finish_page(window, cx);
                }));
            return vec![keep];
        }
        if let Shown::Rule(at) = self.shown {
            let disabled = self.is_locked(cx) || !self.rule.is_right(cx);
            let keep = button("keep-rule", if self.rule.was.is_none() { "Add" } else { "Save" })
                .variant(ButtonVariant::Accent)
                .tab_stop(!disabled)
                .disabled(disabled)
                .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                    this.rule.keep(at, &this.model, cx);
                    this.finish_page(window, cx);
                }));
            return vec![keep];
        }
        if self.shown == Shown::Page(place(Page::Displays).id) && self.displays.read(cx).is_noted() {
            let [cancel, apply] = [self.displays.clone(), self.displays.clone()];
            return vec![
                button("cancel-displays", "Cancel")
                    .focusable()
                    .on_click(move |_: &ClickEvent, _, cx| cancel.update(cx, Displays::cancel)),
                button("apply-displays", "Apply")
                    .variant(ButtonVariant::Accent)
                    .focusable()
                    .on_click(move |_: &ClickEvent, _, cx| apply.update(cx, Displays::apply)),
            ];
        }
        Vec::new()
    }

    fn toolbar(&self, part: Option<Part>, title: SharedString, cx: &mut Context<Self>) -> Toolbar {
        let ends = self.ends(cx);
        let back = |cx: &mut Context<Self>| {
            icon_button("back", Icon::symbolic("go-previous-symbolic", Icon::ArrowLeft))
                .tooltip("Back")
                .focusable()
                .on_click(cx.listener(|this, _: &ClickEvent, window, cx| this.back(window, cx)))
        };
        let toolbar = toolbar().title(title);
        match part {
            // Keep the search field aligned with the selection, even when the sidebar slides closed.
            None => {
                let toolbar = if self.part == Part::Finding || self.is_searching(cx) {
                    toolbar.sidebar_end(div().w(SIDEBAR - px(24.)).child(self.field(cx)))
                } else {
                    let find = icon_button("find", Icon::symbolic("system-search-symbolic", Icon::Search))
                        .tooltip("Search Settings")
                        .focusable()
                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.find(cx)));
                    let label = text("Settings").text_size(px(15.)).font_weight(FontWeight::BOLD);
                    toolbar.leading(find).leading(label.w(SIDEBAR - px(96.)).text_center())
                };
                let toggle = icon_button("toggle-sidebar", Icon::PanelLeft)
                    .tooltip("Toggle Sidebar")
                    .focusable()
                    .on_click(|_, window, cx| {
                        cx.dispatch_action(window.id(), &nd::actions::ToggleSidebar);
                    });
                let toolbar = toolbar.navigation(toggle);
                let is_below = self.shown.above().is_some() && !self.is_searching(cx);
                let toolbar = if is_below { toolbar.navigation(back(cx)) } else { toolbar };
                if ends.is_empty() {
                    return toolbar;
                }
                ends.into_iter().fold(toolbar.flexible_space(), Toolbar::item)
            }
            Some(Part::List) => toolbar,
            Some(Part::Finding) => toolbar.navigation(back(cx)),
            Some(Part::Page) => {
                let find = icon_button("find", Icon::symbolic("system-search-symbolic", Icon::Search))
                    .tooltip("Search Settings")
                    .focusable()
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.find(cx)));
                let toolbar = toolbar.navigation(back(cx)).flexible_space();
                if ends.is_empty() {
                    return toolbar.item(find);
                }
                ends.into_iter().fold(toolbar, Toolbar::item)
            }
        }
    }
}

impl Render for View {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some(wanted) = self.wanted.take() {
            self.go_to(&wanted, window, cx);
        }
        let text = self.searched.read(cx).text().trim().to_owned();
        let is_searching = !text.is_empty();
        let size = window.viewport_size();
        let is_narrow = size.width < TWO_PANES;
        // A new window gets its size from the compositor after its first frame.
        if let Some(key) = &self.marked.0
            && self.seen_in.replace((size.width, size.height)) != Some((size.width, size.height))
        {
            window.scroll_into_view(cx, &format!("{key}-row"));
        }
        (self.is_narrow, self.width) = (is_narrow, size.width);
        let part = is_narrow.then_some(self.part);
        let is_list = part == Some(Part::List) && !is_searching;
        self.watch_saver(!is_list && !is_searching && self.shown == Shown::Page(Page::Screensaver.id()), cx);
        self.follow_bluetooth(window, cx);
        self.visit_users(!is_list && !is_searching && self.shown.page() == Some(Page::Users.id()), cx);
        self.visit_network(is_list || is_searching, window, cx);
        self.visit_printing(!is_list && !is_searching, cx);
        self.visit_apps(!is_list && !is_searching, cx);
        if self.shown != Shown::AddPrinter && !self.address.read(cx).text().is_empty() {
            self.address.update(cx, |address, cx| address.set_text("", window, cx));
        }
        self.keep_private(cx);
        // A password that is typed goes when its page can not be seen.
        let is_typed = self.joining.to.is_some() || !self.joining.password.read(cx).text().is_empty();
        if is_typed && (is_list || is_searching) {
            self.stop_joining(window, cx);
        }
        if (is_list || is_searching) && !self.token.read(cx).text().is_empty() {
            self.token.update(cx, |token, cx| token.set_text("", window, cx));
        }
        let title = match &self.shown {
            _ if is_searching => "Search Results".into(),
            _ if is_list => "Settings".into(),
            shown => shown.title(self.model.read(cx)),
        };
        if let Some(opener) = self.openers.pop_if(|opener| opener.page == self.shown)
            && let Some(control) = &opener.control
            && self.marked().is_none()
            && opener.query.trim() == text
        {
            window.scroll_into_view(cx, &format!("{control}-row"));
            self.opening = Some(opener);
        }
        let find = std::mem::take(&mut self.is_to_find);
        if is_list || find || self.opening.as_ref().is_some_and(|opening| opening.query.trim() != text) {
            self.opening = None;
        }
        if find {
            focus("search", window);
        } else if self.opening.is_some() {
            let view = cx.weak_entity();
            let id = window.id();
            // A field may still be loading, or its opener disabled until a save completes.
            cx.defer(move |cx| {
                let _ = view.update(cx, |view, cx| {
                    let Some(opening) = view.opening.take() else { return };
                    if opening.page == view.shown && opening.waiting(id, cx) {
                        view.opening = Some(opening);
                    }
                });
            });
        }
        let ground = if is_list { cx.theme().surface.sidebar } else { cx.theme().surface.base };
        let mut column = v_flex().size_full().bg(ground);
        if let Some((trouble, _)) = self.model.read(cx).broken() {
            let file = self.model.read(cx).file().to_owned();
            column = column.child(banner("broken", trouble).action("Open File").on_action(move |_, _, _| open(&file)));
        }
        if matches!(part, Some(Part::List | Part::Finding)) || is_narrow && is_searching {
            let inset = if is_list { 6. } else { 18. };
            column = column.child(div().w_full().flex_none().px(px(inset)).py(px(6.)).child(self.field(cx)));
        }
        let content = if is_searching {
            self.found(&text, is_narrow, cx)
        } else if is_list {
            div().flex_1().w_full().min_h_0().child(self.list(None, window, cx)).into_any_element()
        } else if matches!(self.shown, Shown::Device | Shown::Network(_)) {
            let pane = v_flex().relative().flex_1().min_h_0().w_full().child(self.page(is_narrow, cx));
            Self::fade_edges(pane, ground)
        } else {
            self.page(is_narrow, cx)
        };
        let window_ref = &*window;
        let window = dwerg_setup_ui::navigation::follow_tab(scaffold())
            .key_context("Settings")
            .on_action(prefs::measure)
            .on_action(cx.listener(|this, change: &region::ChangeClock, _, cx| this.change_clock(change, cx)))
            .on_action(cx.listener(|this, UseDefault(key): &UseDefault, _, cx| {
                this.model.update(cx, |model, cx| model.set(key, None, cx));
            }))
            .on_action(cx.listener(|this, Put(key, value): &Put, _, cx| {
                this.model.update(cx, |model, cx| model.set(key, Some(value.to_string().into()), cx));
            }))
            .on_action(cx.listener(|this, UseDisplayDefault(name): &UseDisplayDefault, _, cx| {
                this.displays.update(cx, |displays, cx| displays.use_default(name, cx));
            }))
            .on_action(cx.listener(|this, Choose(key): &Choose, window, cx| this.choose(key, window, cx)))
            .on_action(cx.listener(|this, to: &MoveLayout, _, cx| {
                this.model.update(cx, |model, cx| keyboard::move_layout(to, model, cx));
            }))
            .on_action(cx.listener(|this, one: &RemoveLayout, _, cx| {
                this.model.update(cx, |model, cx| keyboard::remove_layout(one, model, cx));
            }))
            .on_action(cx.listener(|this, to: &MoveItem, _, cx| {
                this.model.update(cx, |model, cx| strip::move_item(to, model, cx));
            }))
            .on_action(cx.listener(|this, change: &Pin, _, cx| {
                this.model.update(cx, |model, cx| bar::change_pins(change, model, cx));
            }))
            .on_action(cx.listener(|this, EditCommand(at): &EditCommand, window, cx| {
                this.show(Shown::Command(*at), window, cx);
                let model = this.model.clone();
                this.draft.fill(*at, &model, window, cx);
            }))
            .on_action(cx.listener(|this, EditRule(at): &EditRule, window, cx| {
                this.show(Shown::Rule(*at), window, cx);
                let model = this.model.clone();
                this.rule.fill(*at, &model, window, cx);
            }))
            .on_action(cx.listener(|this, to: &MoveRule, _, cx| {
                this.model.update(cx, |model, cx| windows::move_rule(to, model, cx));
            }))
            .on_action(cx.listener(|this, RemoveRule(at): &RemoveRule, _, cx| {
                this.model.update(cx, |model, cx| windows::remove_rule(*at, model, cx));
            }))
            .on_action(cx.listener(|this, UseDefaultLayout(at): &UseDefaultLayout, _, cx| {
                this.model.update(cx, |model, cx| model.arrange(vec![(*at, vec![("layout", None)])], false, cx));
            }))
            .on_action(cx.listener(|this, TakeAway(shortcut): &TakeAway, _, cx| {
                if let Shown::Choice(key) = this.shown {
                    this.model.update(cx, |model, cx| shortcuts::take_away(key, shortcut, model, cx));
                }
            }))
            .on_action(cx.listener(|this, AddFinger(finger): &AddFinger, window, cx| {
                this.show(Shown::Finger, window, cx);
                this.model.update(cx, |model, cx| model.add_finger(finger, cx));
            }))
            .on_action(cx.listener(|this, _: &Find, _, cx| this.find(cx)))
            .on_action(cx.listener(|this, _: &Leave, window, cx| {
                if this.leave(window, cx) {
                    return;
                }
                if this.shown.above().is_some() {
                    this.back(window, cx);
                } else if this.shown.page() == Some(Page::Network.id())
                    && (this.joining.to.is_some() || this.model.read(cx).machine().wants_password().is_some())
                {
                    this.join(Wish::Stop, window, cx);
                } else {
                    cx.propagate();
                }
            }))
            .on_action(cx.listener(move |this, _: &Back, window, cx| {
                if is_narrow || is_searching || this.shown.above().is_some() {
                    this.back(window, cx);
                }
            }))
            .toolbar(self.toolbar(part, title, cx));
        let window = if is_narrow {
            window
        } else {
            let selected = match &self.shown {
                _ if is_searching => None,
                shown => shown.page(),
            };
            window.sidebar(
                sidebar()
                    .min_w(SIDEBAR)
                    .child(div().size_full().px(px(4.)).pt(px(4.)).child(self.list(selected, window_ref, cx))),
            )
        };
        let window = match displays::question(&self.model, cx) {
            Some(question) => window.overlay(question),
            None => window,
        };
        window.content(column.child(content))
    }
}
