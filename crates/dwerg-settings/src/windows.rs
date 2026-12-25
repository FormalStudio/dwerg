//! Windows: their buttons and corners, and what a title bar that the compositor draws is made of.

use toml::Value;

use crate::{
    Scheme, Settings,
    record::{Either, Waits, choices, table},
};

table! {
    /// Windows.
    pub struct Windows {
        /// The buttons of a title bar, by the name of a set, or a list in the order they are drawn in.
        pub buttons: Either<ButtonSet, Vec<Button>> = Either::This(ButtonSet::Close) => Windows / Shown: "Title Bar Buttons" { waits: Some(Waits::Partly("2N", "the title bars that Dwerg draws")),
            words: "minimize maximize close titlebar", gnome: &["org.gnome.desktop.wm.preferences button-layout"],
            import: Some(|said| Some(layout(said[0]?.as_str()?)?.0)),
        },
        /// The side of the title bar they are on.
        pub buttons_side: Side = Side::Right => Windows / Shown: "Button Placement" { waits: Some(Waits::Partly("2N", "the title bars that Dwerg draws")),
            words: "titlebar left right minimize maximize close",
            gnome: &["org.gnome.desktop.wm.preferences button-layout"],
            import: Some(|said| Some(layout(said[0]?.as_str()?)?.1)),
        },
        /// Whether windows that draw square corners get round ones, and a shadow.
        pub round_corners: bool = true => Windows / Shown: "Round Corners" { waits: Some(Waits::For("2N")), words: "shadow frame border" },
        /// How round those are in logical pixels, or as GNOME's own windows.
        pub corner_radius: Either<Gnome, f64> = Either::This(Gnome::Gnome) => Windows / Advanced: "Corner Radius" { waits: Some(Waits::For("2N")),
            range: Some((0., 24.)), unit: "px", words: "round shadow frame",
        },
    }

    /// The switcher of apps and windows.
    pub struct Switcher {
        /// What Alt+Tab goes through.
        pub alt_tab: Through = Through::Apps => Windows / Shown: "Alt+Tab" { words: "switcher applications windows group" },
        /// What Super+Tab goes through.
        pub super_tab: Through = Through::Apps => Windows / Shown: "Super+Tab" {
            words: "switcher applications windows group",
        },
        /// The workspaces whose windows are in it, or all of them for apps and the ones in view for windows.
        pub workspace: Option<Reach> = None => Windows / Shown: "Workspaces in the Switcher" {
            words: "alt tab super current all", gnome: &["org.gnome.shell.app-switcher current-workspace-only"],
            import: Some(|said| Some(if said[0]?.as_bool()? { "current" } else { "all" }.into())),
        },
        /// The display it opens on.
        pub display: Appears = Appears::Primary => Windows / Advanced: "Display of the Switcher" {
            words: "alt tab super monitor screen",
        },
    }
}

choices! {
    /// GNOME's own value.
    pub enum Gnome {
        /// As GNOME has it.
        Gnome = "gnome": "Like GNOME",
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

impl Windows {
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
    /// How much of the ink is in the circle behind a button: at rest, under the pointer.
    pub button_opacity: [f32; 2],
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
    /// What title bars are drawn with. Two that are equal look the same.
    pub fn title_bar(&self) -> TitleBar {
        let dark = self.appearance.style == Scheme::Dark;
        let colour = |name: &str| self.appearance.colours.get(name).map(|colour| colour.as_str().to_owned());
        let themed = colour("text");
        TitleBar {
            dark,
            fill: colour("window").unwrap_or_else(|| if dark { "#222226" } else { "#fafafb" }.into()),
            // Libadwaita's text in light is a black that is seen through; a theme's is a colour as it is.
            ink_opacity: if dark || themed.is_some() { 1. } else { 0.8 },
            ink: themed.unwrap_or_else(|| if dark { "#ffffff" } else { "#000006" }.into()),
            button_opacity: if dark { [0.1, 0.15] } else { [0.08, 0.12] },
            unfocused_opacity: 0.5,
            // Room for the title, and 6 over and under it.
            height: (18. * self.fonts.scale + 12.).max(46.).round(),
            text_size: 44. / 3. * self.fonts.scale,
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
        assert_eq!([dark.button_opacity, light.button_opacity], [[0.1, 0.15], [0.08, 0.12]]);
        let theme = read("[appearance]\nstyle = \"dark\"\ncolours = { window = \"#100f0f\", text = \"#cecdc3\" }");
        assert_eq!((&*theme.title_bar().fill, &*theme.title_bar().ink), ("#100f0f", "#cecdc3"));
    }
}
