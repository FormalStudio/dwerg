//! Windows: their buttons and corners, and what a title bar that the compositor draws is made of.

use toml::Value;

use crate::{
    Scheme, Settings,
    record::{Applies, Either, choices, table},
};

table! {
    /// Windows.
    pub struct Windows {
        /// The buttons of a title bar, by the name of a set, or a list in the order they are drawn in.
        pub buttons: Either<ButtonSet, Vec<Button>> = Either::This(ButtonSet::Close) => Windows / Shown: "Title Bar Buttons" {
            note: "Some apps use their own buttons.", words: "minimize maximize close titlebar", gnome: &["org.gnome.desktop.wm.preferences button-layout"],
            import: Some(|said| Some(layout(said[0]?.as_str()?)?.0)),
        },
        /// The side of the title bar they are on.
        pub buttons_side: Side = Side::Right => Windows / Shown: "Button Position" {
            words: "titlebar left right minimize maximize close placement",
            gnome: &["org.gnome.desktop.wm.preferences button-layout"],
            import: Some(|said| Some(layout(said[0]?.as_str()?)?.1)),
        },
        /// Whether windows that draw square corners get round ones, and a shadow.
        pub round_corners: bool = true => Windows / Shown: "Round Window Corners" { note: "Applies to windows with square corners.", words: "shadow frame border" },
        /// How round those are in logical pixels, or as GNOME's own windows.
        pub corner_radius: Either<Gnome, f64> = Either::This(Gnome::Gnome) => Windows / Advanced: "Corner Radius" {
            range: Some((0., 24.)), unit: "px", words: "round shadow frame",
        },
        /// Whether changing focus with directional shortcuts brings the pointer along.
        pub pointer_follows_focus: bool = false => Windows / Shown: "Move Pointer with Keyboard Focus" {
            note: "Move the pointer to the center of the focused tile.", words: "cursor warp keyboard navigation",
        },
        /// Whether a window gets the focus by a click, or as soon as the pointer is on it. With `mouse` it also loses it
        /// on the bare desktop.
        pub focus: Focus = Focus::Click => Windows / Shown: "Window Focus" {
            note: "Moving the pointer onto the desktop clears focus.", words: "follows mouse hover pointer sloppy", gnome: &["org.gnome.desktop.wm.preferences focus-mode"],
        },
        /// Whether a click brings a window to the front, or also the focus that came with the pointer, so many
        /// milliseconds later.
        pub raise: Either<Raise, u32> = Either::This(Raise::Click) => Windows / Advanced: "Bring Windows to Front" {
            range: Some((0., 10_000.)), unit: "ms", words: "front hover auto-raise delay raise",
            gnome: &[
                "org.gnome.desktop.wm.preferences raise-on-click",
                "org.gnome.desktop.wm.preferences auto-raise",
                "org.gnome.desktop.wm.preferences auto-raise-delay",
            ],
            import: Some(|said| Some(match [said[0], said[1]].map(|said| said.and_then(Value::as_bool)) {
                [_, Some(true)] => said[2].cloned().unwrap_or_else(|| 500.into()),
                [Some(false), _] => "never".into(),
                _ => "click".into(),
            })),
        },
        /// Whether a new window gets the focus: when the user asked for it, always, or never.
        pub focus_new: FocusNew = FocusNew::Asked => Windows / Advanced: "Focus New Windows" {
            words: "steal prevention activation",
        },
        /// Whether new windows open in the middle, or where there is room.
        pub centre_new: bool = true => Windows / Advanced: "Center New Windows" {
            words: "placement middle position", gnome: &["org.gnome.mutter center-new-windows"], applies: Applies::NewWindows,
        },
        /// Whether a dialog that has to be answered first stays in the middle of its window, which gets darker.
        pub attach_dialogs: bool = true => Windows / Advanced: "Keep Dialogs with Their Windows" {
            words: "parent move attach modal", gnome: &["org.gnome.mutter attach-modal-dialogs"],
        },
        /// The key that is held to move a window from anywhere in it, to resize it or to open its menu.
        pub modifier: Modifier = Modifier::Super => Windows / Shown: "Window Action Key" {
            note: "Hold this key to drag a window from anywhere inside it.", words: "drag move resize super alt", gnome: &["org.gnome.desktop.wm.preferences mouse-button-modifier"],
            import: Some(|said| match said[0]?.as_str()? {
                "<Super>" | "<Mod4>" => Some("super".into()),
                "<Alt>" | "<Mod1>" => Some("alt".into()),
                "" | "disabled" => Some("none".into()),
                _ => None,
            }),
        },
        /// Whether the right button resizes a window with that key, and the middle one opens the menu. Else it is the
        /// other way round.
        pub modifier_resizes: bool = false => Windows / Shown: "Resize with Right Button" {
            note: "Hold the window action key while you drag.", words: "right button middle drag secondary click", gnome: &["org.gnome.desktop.wm.preferences resize-with-right-button"],
        },
        /// How the windows of some apps open. Each rule that fits counts, a later one over an earlier one.
        pub rule: Vec<Rule> = Vec::new() => Windows / Shown: "Window Rules" {
            note: "Rules apply when a window opens.", words: "app title workspace display size maximized fullscreen floating always on top open", applies: Applies::NewWindows,
        },
    }

    /// How the windows of an app open: `[[windows.rule]]`.
    pub struct Rule {
        /// The id of the app. A `*` in it is any text.
        pub app: Option<String> = None => Windows / Shown: "App",
        /// The title that the window has when it opens, with `*` as in the id.
        pub title: Option<String> = None => Windows / Shown: "Window Title",
        /// The number of its workspace as for the keys, or the last one where there are fewer. Where the same number can
        /// be on several displays it counts on the one that is named. A dialog goes with its window.
        pub workspace: Option<u32> = None => Windows / Shown: "Workspace" { range: Some((1., 36.)) },
        /// Its display, by the connector or by maker and model.
        pub output: Option<String> = None => Windows / Shown: "Display",
        /// How wide it is asked to be.
        pub width: Option<u32> = None => Windows / Shown: "Width" { range: SIDE, unit: "px" },
        /// How high it is asked to be.
        pub height: Option<u32> = None => Windows / Shown: "Height" { range: SIDE, unit: "px" },
        /// The state it opens in.
        pub state: Option<RuleState> = None => Windows / Shown: "Window State" { words: "opens" },
        /// Whether it floats where windows are laid out, or gets a tile.
        pub floating: Option<bool> = None => Windows / Shown: "Window Placement" { words: "floating" },
        /// Whether it is over other windows.
        pub on_top: Option<bool> = None => Windows / Shown: "Always on Top",
        /// Whether it is on every workspace.
        pub every_workspace: Option<bool> = None => Windows / Shown: "Show on All Workspaces" { words: "always visible workspace" },
    }

    /// The switcher of apps and windows.
    pub struct Switcher {
        /// What Alt+Tab goes through.
        pub alt_tab: Through = Through::Apps => Windows / Shown: "Switch with Alt+Tab" { words: "switcher applications windows group" },
        /// What Super+Tab goes through.
        pub super_tab: Through = Through::Apps => Windows / Shown: "Switch with Super+Tab" {
            words: "switcher applications windows group",
        },
        /// The workspaces whose windows are in it, or all of them for apps and the ones in view for windows.
        pub workspace: Option<Reach> = None => Windows / Shown: "Workspaces in the Switcher" {
            note: "Apps appear across all workspaces. Windows appear on the current workspace.", words: "alt tab super current all", gnome: &["org.gnome.shell.app-switcher current-workspace-only"],
            import: Some(|said| Some(if said[0]?.as_bool()? { "current" } else { "all" }.into())),
        },
        /// The display it opens on.
        pub display: Appears = Appears::Primary => Windows / Advanced: "Show Switcher On" {
            words: "alt tab super monitor screen display",
        },
    }
}

choices! {
    /// How a window gets the focus.
    pub enum Focus {
        /// By a click.
        Click = "click": "Click to Focus",
        /// When the pointer is on it.
        Sloppy = "sloppy": "Focus on Hover",
        /// The same, and on the bare desktop none has it.
        Mouse = "mouse": "Follow Pointer",
    }

    /// When a window comes to the front.
    pub enum Raise {
        /// When it is clicked.
        Click = "click": "On Click",
        /// Only from a list of windows, by a key or its title bar's menu.
        Never = "never": "Never",
    }

    /// Which new windows get the focus.
    pub enum FocusNew {
        /// Those the user asked for.
        Asked = "asked": "When I Open Them",
        /// All.
        Always = "always": "Always",
        /// None, but for a dialog of the window in use, or where no window has the focus.
        Never = "never": "Never",
    }

    /// The key for windows and the pointer.
    pub enum Modifier {
        /// Super.
        Super = "super": "Super",
        /// Alt, which some apps use with the pointer themselves.
        Alt = "alt": "Alt",
        /// None.
        None = "none": "Disabled",
    }

    /// The state a window opens in.
    pub enum RuleState {
        /// As large as the desktop.
        Maximised = "maximised": "Maximized",
        /// As large as the display.
        Fullscreen = "fullscreen": "Fullscreen",
        /// Not shown.
        Minimised = "minimised": "Minimized",
    }

    /// GNOME's own value.
    pub enum Gnome {
        /// As GNOME has it.
        Gnome = "gnome": "System Default",
    }

    /// What the switcher goes through.
    pub enum Through {
        /// Apps, each with its windows.
        Apps = "apps": "Apps",
        /// Every window by itself.
        Windows = "windows": "Windows",
    }

    /// Of which workspaces the switcher has the windows.
    pub enum Reach {
        /// Every one.
        All = "all": "All Workspaces",
        /// The one that each display shows.
        Current = "current": "Current Workspace",
    }

    /// Where the switcher opens.
    pub enum Appears {
        /// On the primary display.
        Primary = "primary": "Primary Display",
        /// Where the pointer is.
        Pointer = "pointer": "Display with the Pointer",
    }

    /// Which buttons a title bar has.
    pub enum ButtonSet {
        /// One.
        Close = "close": "Close",
        /// Two.
        MinimiseClose = "minimise-close": "Minimize and Close",
        /// All three.
        All = "all": "Minimize, Maximize and Close",
    }

    /// A button of a title bar.
    pub enum Button {
        /// Takes the window out of sight.
        Minimise = "minimise": "Minimize",
        /// Has it fill the desktop, or not any more.
        Maximise = "maximise": "Maximize",
        /// Closes it.
        Close = "close": "Close",
    }

    /// A side of a title bar.
    pub enum Side {
        /// Where a line of text begins.
        Left = "left": "Left",
        /// Where it ends.
        Right = "right": "Right",
    }
}

/// The least and the most of a side of a window.
const SIDE: Option<(f64, f64)> = Some((1., 16_384.));

/// Whether a text is like a pattern, in which a `*` is any text.
pub(crate) fn is_like(text: &str, pattern: &str) -> bool {
    let mut parts = pattern.split('*');
    let Some(mut rest) = parts.next().and_then(|first| text.strip_prefix(first)) else { return false };
    let Some(last) = parts.next_back() else { return rest.is_empty() };
    for part in parts {
        let Some(at) = rest.find(part) else { return false };
        rest = &rest[at + part.len()..];
    }
    rest.ends_with(last)
}

impl Windows {
    /// The rules for a window of this app with this title, in their order. One that names no app is half written.
    pub fn rules_for<'a>(&'a self, app: &'a str, title: &'a str) -> impl Iterator<Item = &'a Rule> {
        self.rule.iter().filter(move |rule| {
            rule.app.as_ref().is_some_and(|pattern| is_like(app, pattern))
                && rule.title.as_ref().is_none_or(|pattern| is_like(title, pattern))
        })
    }

    /// The buttons of a title bar, as they are drawn from left to right.
    pub fn title_buttons(&self) -> Vec<Button> {
        use Button::{Close, Maximise, Minimise};
        // Close is at the outer end.
        let set = |mut buttons: Vec<Button>| {
            if self.buttons_side == Side::Left {
                buttons.rotate_right(1);
            }
            buttons
        };
        match &self.buttons {
            Either::This(ButtonSet::Close) => vec![Close],
            Either::This(ButtonSet::MinimiseClose) => set(vec![Minimise, Close]),
            Either::This(ButtonSet::All) => set(vec![Minimise, Maximise, Close]),
            Either::That(list) => list.clone(),
        }
    }

    /// The same in GNOME's words: `appmenu:minimize,close`.
    pub(crate) fn layout(&self) -> String {
        let name = |button: Button| match button {
            Button::Minimise => "minimize",
            Button::Maximise => "maximize",
            Button::Close => "close",
        };
        let buttons = self.title_buttons().into_iter().map(name).collect::<Vec<_>>().join(",");
        match self.buttons_side {
            Side::Left => format!("{buttons}:appmenu"),
            Side::Right => format!("appmenu:{buttons}"),
        }
    }
}

/// The buttons and their side in GNOME's words. Where both sides have some, all go where close is, since a title bar here
/// has them on one.
fn layout(text: &str) -> Option<(Value, Value)> {
    let (left, right) = text.split_once(':').unwrap_or((text, ""));
    let of = |side: &str| {
        let name = |name: &str| match name.trim() {
            "minimize" => Some("minimise"),
            "maximize" => Some("maximise"),
            "close" => Some("close"),
            _ => None,
        };
        side.split(',').filter_map(name).collect::<Vec<_>>()
    };
    let (left, right) = (of(left), of(right));
    let is_left = left.contains(&"close") || right.is_empty() && !left.is_empty();
    let all = [left, right].concat();
    let value = match (&*all, is_left) {
        (["close"], _) => "close".into(),
        (["minimise", "close"], false) | (["close", "minimise"], true) => "minimise-close".into(),
        (["minimise", "maximise", "close"], false) | (["close", "minimise", "maximise"], true) => "all".into(),
        _ => Value::from(all),
    };
    Some((value, if is_left { "left" } else { "right" }.into()))
}

/// What the compositor draws a title bar and the frame of a window with. The sizes are libadwaita's, in logical pixels,
/// as `docs/research/gnome/windows.md` has them.
#[derive(Clone, Debug, PartialEq)]
pub struct TitleBar {
    /// Dark instead of light.
    pub dark: bool,
    /// Behind it, like `#222226`.
    pub fill: String,
    /// Its title and the icons on its buttons, which are drawn at [`TitleBar::ink_opacity`].
    pub ink: String,
    /// How much of the ink shows.
    pub ink_opacity: f32,
    /// How much of the ink is in the circle behind a button: at rest, under the pointer, held.
    pub button_opacity: [f32; 3],
    /// How much of title and buttons shows while the window has no focus.
    pub unfocused_opacity: f32,
    /// How high it is, with the title of this size in bold.
    pub height: f64,
    /// See [`TitleBar::height`].
    pub text_size: f64,
    /// The buttons from left to right, and their side.
    pub buttons: (Vec<Button>, Side),
}

impl TitleBar {
    /// The circle of a button, what of the bar around it is pressed with it, the middle of one to that of the next, and
    /// from the outer edge to the first circle.
    pub const BUTTON: [f64; 4] = [24., 34., 37., 11.];
}

/// The radius of a libadwaita window.
const RADIUS: f64 = 15.;

impl Settings {
    /// The desktop id of an app, as named by its window or by its launcher.
    pub fn private_app(&self, id: &str, requested: bool) -> bool {
        const PASSWORDS: &[&str] = &[
            "com.onepassword.OnePassword",
            "org.keepassxc.KeePassXC",
            "com.bitwarden.desktop",
            "me.proton.Pass",
            "org.gnome.World.Secrets",
            "org.gnome.seahorse.Application",
            "org.kde.kwalletmanager",
            "org.kde.kwalletmanager5",
        ];
        self.apps
            .get(id)
            .and_then(|app| app.private)
            .unwrap_or_else(|| requested || PASSWORDS.iter().any(|name| id.eq_ignore_ascii_case(name)))
    }

    /// What title bars are drawn with. Two that are equal look the same.
    pub fn title_bar(&self) -> TitleBar {
        let dark = self.appearance.style == Scheme::Dark;
        let colour = |name: &str| self.appearance.colours.get(name).map(|colour| colour.as_str().to_owned());
        let themed = colour("text");
        let text = self.fonts.scale * self.accessibility.text();
        TitleBar {
            dark,
            fill: colour("window").unwrap_or_else(|| if dark { "#222226" } else { "#fafafb" }.into()),
            // Libadwaita's text in light is a black that is seen through; a theme's is a colour as it is.
            ink_opacity: if dark || themed.is_some() { 1. } else { 0.8 },
            ink: themed.unwrap_or_else(|| if dark { "#ffffff" } else { "#000006" }.into()),
            button_opacity: if dark { [0.1, 0.15, 0.3] } else { [0.08, 0.12, 0.24] },
            unfocused_opacity: 0.5,
            // Room for the title, and 6 over and under it.
            height: (18. * text + 12.).max(46.).round(),
            text_size: 44. / 3. * text,
            buttons: (self.windows.title_buttons(), self.windows.buttons_side),
        }
    }

    /// How round the corners are that a window of this app gets when it has square ones, or nothing for none.
    pub fn corner_radius(&self, app_id: &str) -> Option<f64> {
        let own = self.apps.get(app_id).and_then(|app| app.round_corners);
        own.unwrap_or(self.windows.round_corners).then_some(match self.windows.corner_radius {
            Either::This(Gnome::Gnome) => RADIUS,
            Either::That(radius) => radius,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::read;

    #[test]
    fn the_buttons_are_the_same_in_gnomes_words() {
        for (gnome, buttons, side, back) in [
            ("appmenu:close", "\"close\"", "right", "appmenu:close"),
            (":minimize,maximize,close", "\"all\"", "right", "appmenu:minimize,maximize,close"),
            ("close,minimize,maximize:", "\"all\"", "left", "close,minimize,maximize:appmenu"),
            ("close,minimize:appmenu", "\"minimise-close\"", "left", "close,minimize:appmenu"),
            (":maximize,close", "[\"maximise\", \"close\"]", "right", "appmenu:maximize,close"),
            ("menu:minimize,spacer,close", "\"minimise-close\"", "right", "appmenu:minimize,close"),
            ("close:minimize", "\"minimise-close\"", "left", "close,minimize:appmenu"),
            ("", "[]", "right", "appmenu:"),
        ] {
            let (value, where_) = layout(gnome).unwrap();
            assert_eq!((&*value.to_string(), where_.as_str().unwrap()), (buttons, side), "{gnome}");
            let settings = read(&format!("windows = {{ buttons = {value}, buttons-side = {where_} }}"));
            assert_eq!(settings.windows.layout(), back);
        }
    }

    #[test]
    fn a_rule_is_for_the_windows_that_its_patterns_fit() {
        for (pattern, fits, fits_not) in [
            ("org.a.B", &["org.a.B"][..], &["org.a.Bc", "xorg.a.B", ""][..]),
            ("*", &["", "org.a.B"], &[]),
            ("org.a.*", &["org.a.", "org.a.B"], &["org.a", "x.org.a.B"]),
            ("*.B", &["org.a.B", ".B"], &["B", "org.a.B.c"]),
            ("a*b*a", &["aba", "a1b2ba"], &["ab", "aa", "abab"]),
            ("ab*ba", &["abba"], &["aba"]),
            ("", &[""], &["a"]),
        ] {
            assert!(fits.iter().all(|text| is_like(text, pattern)), "{pattern}");
            assert!(!fits_not.iter().any(|text| is_like(text, pattern)), "{pattern}");
        }
        let text = "[[windows.rule]]\napp = \"chat.*\"\nworkspace = 4\n[[windows.rule]]\napp = \"*\"\ntitle = \"*call*\"\n\
                    on-top = true";
        let windows = read(text).windows.clone();
        let of =
            |app, title| windows.rules_for(app, title).map(|rule| (rule.workspace, rule.on_top)).collect::<Vec<_>>();
        assert_eq!(of("chat.Signal", "Ann"), [(Some(4), None)]);
        assert_eq!(of("chat.Signal", "A call with Ann"), [(Some(4), None), (None, Some(true))]);
        assert_eq!(of("org.a.B", "Ann"), []);
        let half = Windows { rule: vec![Rule { title: Some("Ann".into()), ..Rule::default() }], ..Windows::default() };
        assert_eq!(half.rules_for("org.a.B", "Ann").count(), 0, "it names no app");
    }

    #[test]
    fn an_app_can_be_an_exception_to_the_corners() {
        let settings = read("[apps.\"org.a.B\"]\nround-corners = false");
        assert_eq!((settings.corner_radius("org.a.B"), settings.corner_radius("org.c.D")), (None, Some(15.)));
        let settings = read("windows.round-corners = false\nwindows.corner-radius = 8\napps.a.round-corners = true");
        assert_eq!((settings.corner_radius("a"), settings.corner_radius("b")), (Some(8.), None));
    }

    #[test]
    fn a_title_bar_has_the_colours_of_the_style_or_the_themes_own() {
        let [dark, light] = ["dark", "light"].map(|style| read(&format!("appearance.style = {style:?}")).title_bar());
        assert_eq!((&*dark.fill, &*dark.ink, dark.ink_opacity, dark.height), ("#222226", "#ffffff", 1., 46.));
        assert_eq!((&*light.fill, &*light.ink, light.ink_opacity), ("#fafafb", "#000006", 0.8));
        assert_eq!([dark.button_opacity, light.button_opacity], [[0.1, 0.15, 0.3], [0.08, 0.12, 0.24]]);
        let theme = read("[appearance]\nstyle = \"dark\"\ncolours = { window = \"#100f0f\", text = \"#cecdc3\" }");
        assert_eq!((&*theme.title_bar().fill, &*theme.title_bar().ink), ("#100f0f", "#cecdc3"));
    }
}
