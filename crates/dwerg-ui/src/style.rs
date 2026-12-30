//! What every part of the shell draws with: colours, sizes and motion, from the user's settings and a theme's file.

use std::{
    collections::BTreeMap,
    sync::OnceLock,
    time::{Duration, Instant},
};

use nd_adwaita::{Grid, shell::Shell};
use nd_gpui::gpui::{Div, Font, FontWeight, Hsla, Pixels, SharedString, Styled, TextRun, Window, div, font, px, rgb};
use nd_theme::{
    Metrics, OsTheme, Preset, Scheme, SystemFonts, TextStyle, TextStyles, ThemeRefinement, ThemeRegistry,
    color::{contrast, legible, parse_hex, with_alpha},
    matugen::DWERG_MAP,
};
use unicode_bidi::{BidiClass, Direction, bidi_class, get_base_direction};

/// When the clock of all that moves began. There is one for as long as the program runs, whatever its styles become: a clock
/// that begins again is behind what already moves, which then draws until it has caught up.
static BEGAN: OnceLock<Instant> = OnceLock::new();

/// Has the program be up for this long already, for a test of one that is. It has to come before the first style.
pub fn up_for(time: Duration) {
    BEGAN.get_or_init(|| Instant::now().checked_sub(time).unwrap_or_else(Instant::now));
}

/// A clock of a test's own in its place.
static CLOCK: OnceLock<Box<dyn Fn() -> f64 + Send + Sync>> = OnceLock::new();

/// Has everything that moves go by this clock, in seconds, for a film of it. It has to come before the first style.
pub fn go_by(clock: impl Fn() -> f64 + Send + Sync + 'static) {
    CLOCK.get_or_init(|| Box::new(clock));
}

/// The text with all that it says. Of a line that runs from right to left cosmic-text 0.19 leaves out the first word when
/// that is a number or in Latin letters, unless something stands before it. The mark there is not seen.
pub fn all_of(text: &str) -> SharedString {
    let is_cut = |line: &str| {
        let first = line.chars().next().map(bidi_class);
        get_base_direction(line) == Direction::Rtl && !matches!(first, Some(BidiClass::R | BidiClass::AL))
    };
    if !text.split('\n').any(is_cut) {
        return text.to_owned().into();
    }
    let lines = text.split('\n').map(|line| if is_cut(line) { format!("\u{200f}{line}") } else { line.to_owned() });
    lines.collect::<Vec<_>>().join("\n").into()
}

/// GNOME's 11 pt.
const BODY: f32 = 44. / 3.;

/// The colours of a theme by the names of `docs/design/shared/spec.md`, for one scheme. What it does not name is
/// GNOME's, or follows from what it does name.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Colours(BTreeMap<String, Hsla>);

impl Colours {
    /// Reads names with colours like `#36363a`. Returns the names that nothing has or whose colour is none beside it.
    pub fn read<'a>(named: impl IntoIterator<Item = (&'a str, &'a str)>) -> (Self, Vec<&'a str>) {
        let mut read = Self::default();
        let mut wrong = Vec::new();
        for (name, colour) in named {
            match parse_hex(colour).filter(|_| is_token(name)) {
                Some(colour) => drop(read.0.insert(name.to_owned(), colour)),
                None => wrong.push(name),
            }
        }
        (read, wrong)
    }

    /// Keep explicit theme overrides ahead of generated colors.
    pub fn with_defaults(&self, mut defaults: Self) -> Self {
        defaults.0.extend(self.0.clone());
        defaults
    }

    fn get(&self, name: &str) -> Option<Hsla> {
        self.0.get(name).copied()
    }
}

/// The tokens that only the shell has. `nd-theme` knows the others.
const OWN: [&str; 9] = ["bar", "on-bar", "card", "control", "control-hover", "control-press", "track", "knob", "focus"];

fn is_token(name: &str) -> bool {
    OWN.contains(&name) || DWERG_MAP.iter().any(|(token, _)| *token == name)
}

/// What a [`Style`] is made from.
#[derive(Clone, Debug, PartialEq)]
pub struct StyleOptions {
    /// Dark instead of light.
    pub dark: bool,
    /// Everything that would move is at its end at once.
    pub reduced_motion: bool,
    /// Second lines are as strong as first ones, and every edge is drawn in the colour of the text.
    pub high_contrast: bool,
    /// How much larger text is than GNOME's 11 pt, and with it what is as high as its text.
    pub text_scale: f32,
    /// The interface font.
    pub font: SharedString,
    /// Whether lines run from right to left.
    pub rtl: bool,
    /// Red, green and blue of what is chosen or turned on, unless the theme names it.
    pub accent: [u8; 3],
    /// The theme's, for the scheme that `dark` says.
    pub colours: Colours,
}

impl Default for StyleOptions {
    fn default() -> Self {
        Self {
            dark: false,
            reduced_motion: false,
            high_contrast: false,
            text_scale: 1.,
            font: "Adwaita Sans".into(),
            rtl: false,
            accent: [0x35, 0x84, 0xe4],
            colours: Colours::default(),
        }
    }
}

/// The top bar's colours.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Bar {
    /// The bar itself.
    pub fill: Hsla,
    /// Text and icons on it.
    pub ink: Hsla,
    /// The line under a light one.
    pub line: Option<Hsla>,
}

/// One step of the shell's type.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Type {
    /// Rows, buttons and the bar.
    Title,
    /// Everything else in that size.
    Body,
    /// Second lines.
    Caption,
    /// The same, as strong as a title: the days of a calendar.
    Number,
    /// What stands over a part of a surface.
    Heading,
}

/// Colours, sizes and motion of one scheme.
#[derive(Clone, Debug)]
pub struct Style {
    /// GNOME Shell's controls in these colours. `shell.look.grid` is the window's after [`Style::on`].
    pub shell: Shell,
    /// The top bar.
    pub bar: Bar,
    /// Controls need a visible outline in addition to their fill.
    pub high_contrast: bool,
    dark: bool,
    scale: f32,
    font: SharedString,
    rtl: bool,
    still: bool,
    /// The bar's height where it is not GNOME's.
    pub(crate) bar_height: Option<Pixels>,
}

impl Style {
    /// The style these options give.
    pub fn new(options: &StyleOptions) -> Self {
        let scale = options.text_scale.clamp(0.5, 3.);
        let scheme = if options.dark { Scheme::Dark } else { Scheme::Light };
        let mut registry = ThemeRegistry::new(Preset::Adwaita);
        registry.set_os(OsTheme {
            scheme: Some(scheme),
            fonts: SystemFonts {
                body: Some(options.font.clone()),
                text_styles: Some(text_styles(scale)),
                ..SystemFonts::default()
            },
            ..OsTheme::default()
        });
        let accent = {
            let [red, green, blue] = options.accent;
            Hsla::from(rgb(u32::from_be_bytes([0, red, green, blue])))
        };
        let theme = DWERG_MAP.iter().fold(ThemeRefinement::new(), |theme, (token, key)| {
            // An app's popover is white in light and its text not quite black. The shell has them the other way round. What
            // lies over a picture is lighter in an app.
            let shell = || match *token {
                "accent" => Some(accent),
                // White as in libadwaita, also where black would have more contrast, down to a light colour of the user's.
                "on-accent" if options.colours.get("accent").is_none() => {
                    let white = nd_gpui::gpui::white();
                    Some(if contrast(white, accent) >= 2.5 { white } else { nd_gpui::gpui::black() })
                }
                "osd" => Some(rgb(0x2e2e33).into()),
                "surface" if !options.dark => Some(rgb(0xfafafb).into()),
                "text" if !options.dark => Some(rgb(0x222226).into()),
                _ => None,
            };
            match options.colours.get(token).or_else(shell) {
                Some(colour) => theme.token_for(scheme, key, colour),
                None => theme,
            }
        });
        let mut shell = Shell::of(&registry.resolve(&theme));
        let own = |slot: &mut Hsla, token| *slot = options.colours.get(token).unwrap_or(*slot);
        own(&mut shell.border, "border");
        own(&mut shell.card, "card");
        own(&mut shell.track, "track");
        own(&mut shell.knob, "knob");
        own(&mut shell.focus, "focus");
        for (slot, token) in shell.control.iter_mut().zip(["control", "control-hover", "control-press"]) {
            own(slot, token);
        }
        if options.high_contrast {
            let text = shell.text;
            shell.text_second = text;
            shell.border = with_alpha(text, 0.8);
            shell.track = with_alpha(text, 0.5);
            shell.focus = legible(with_alpha(shell.focus, 1.), &[shell.surface], 5.);
            shell.look.check_stroke = shell.border;
            shell.look.accent = legible(shell.look.accent, &[shell.surface], 5.);
            shell.look.on_accent = legible(shell.look.on_accent, &[shell.look.accent], 5.);
        }
        let bar = {
            let (black, white) = (nd_gpui::gpui::black(), nd_gpui::gpui::white());
            let (mut fill, mut ink) = if options.dark { (black, white) } else { (shell.surface, shell.text) };
            own(&mut fill, "bar");
            own(&mut ink, "on-bar");
            let line = match (options.high_contrast, options.dark) {
                (true, _) => Some(with_alpha(ink, 0.8)),
                (false, true) => None,
                (false, false) => Some(with_alpha(ink, 0.1)),
            };
            Bar { fill, ink, line }
        };
        Self {
            shell,
            bar,
            dark: options.dark,
            high_contrast: options.high_contrast,
            scale,
            font: options.font.clone(),
            rtl: options.rtl,
            still: options.reduced_motion,
            bar_height: None,
        }
    }

    /// The same with every part on whole pixels of this window's display.
    pub fn on(&self, window: &Window) -> Self {
        Self { shell: self.shell.on_grid(Grid::of(window)), ..self.clone() }
    }

    /// The same with smaller text and lengths, for something that would be this wide and has less room.
    pub fn fitted(self, wide: Pixels, room: Pixels) -> Self {
        Self { scale: self.scale * (room.max(px(1.)) / wide).min(1.), ..self }
    }

    /// Whether it is the dark one.
    pub fn is_dark(&self) -> bool {
        self.dark
    }

    /// Whether lines run from right to left.
    pub fn is_rtl(&self) -> bool {
        self.rtl
    }

    /// A row of things in the direction of a line.
    pub fn row(&self) -> Div {
        let row = div().flex().items_center();
        if self.rtl { row.flex_row_reverse() } else { row }
    }

    /// Has a [`Style::row`] begin where a line begins.
    pub fn at_start(&self, row: Div) -> Div {
        if self.rtl { row.justify_end() } else { row.justify_start() }
    }

    /// Has a [`Style::row`] end where a line ends.
    pub fn at_end(&self, row: Div) -> Div {
        if self.rtl { row.justify_start() } else { row.justify_end() }
    }

    /// A length that grows with the text, in whole pixels of the display.
    pub fn em(&self, length: f32) -> Pixels {
        self.shell.look.grid.snap(px(length * self.scale))
    }

    /// Seconds for what moves inside of a surface, or nothing when it has to be at its end at once.
    pub fn time(&self) -> Option<f64> {
        let began = || BEGAN.get_or_init(Instant::now).elapsed().as_secs_f64();
        (!self.still).then(|| CLOCK.get().map_or_else(began, |clock| clock()))
    }

    /// The interface font.
    pub fn font(&self) -> SharedString {
        self.font.clone()
    }

    /// How wide a line of this step is.
    pub fn text_width(&self, text: &SharedString, step: Type, window: &Window) -> Pixels {
        let (size, run) = self.run(text, step);
        window.text_system().layout_line(text, size, &[run], None).width
    }

    /// How high a text is when its lines are broken at this width.
    pub fn text_height(&self, text: &SharedString, step: Type, wide: Pixels, window: &Window) -> Pixels {
        let (size, run) = self.run(text, step);
        let line = self.em(step.measures().1);
        let lines = window.text_system().shape_text(text.clone(), size, &[run], Some(wide), None);
        lines.map_or(line, |lines| lines.iter().map(|text| text.size(line).height).sum())
    }

    fn run(&self, text: &SharedString, step: Type) -> (Pixels, TextRun) {
        let (size, _, weight) = step.measures();
        let run = TextRun {
            len: text.len(),
            font: Font { weight, ..font(self.font()) },
            color: self.shell.text,
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        (px(size * self.scale), run)
    }

    /// An element with the font, size and weight of this step.
    pub fn text<E: Styled>(&self, element: E, step: Type) -> E {
        let (size, line, weight) = step.measures();
        element
            .font_family(self.font.clone())
            .text_size(px(size * self.scale))
            .line_height(self.em(line))
            .font_weight(weight)
    }
}

impl Type {
    /// Its size, the height of its line and its weight.
    fn measures(self) -> (f32, f32, FontWeight) {
        match self {
            Self::Title => (BODY, 19., FontWeight::BOLD),
            Self::Body => (BODY, 19., FontWeight::NORMAL),
            Self::Caption => (12., 15., FontWeight::NORMAL),
            Self::Number => (12., 15., FontWeight::BOLD),
            Self::Heading => (20., 25., FontWeight::BOLD),
        }
    }
}

/// Adwaita's styles at 11 pt and this scale. `nd-theme` makes its controls as high as the text needs.
fn text_styles(scale: f32) -> TextStyles {
    let mut styles = Metrics::preset(Preset::Adwaita).text_styles;
    let base = BODY / styles[TextStyle::Body].size.as_f32() * scale;
    for style in TextStyle::ALL {
        styles[style].size *= base;
        styles[style].line_height = px((styles[style].line_height.as_f32() * base).round());
    }
    styles[TextStyle::Body].line_height = px((19. * scale).round());
    styles
}

#[cfg(test)]
mod tests {
    use super::*;
    use nd_theme::color::{close, to_hex};

    fn style(dark: bool, colours: Colours) -> Style {
        Style::new(&StyleOptions { dark, colours, ..StyleOptions::default() })
    }

    #[test]
    fn a_theme_replaces_what_it_names_and_the_rest_follows() {
        let flexoki = [
            ("surface", "#1c1b1a"),
            ("card", "#282726"),
            ("control", "#343331"),
            ("text", "#cecdc3"),
            ("accent", "#4385be"),
            ("bar", "#100f0f"),
            ("on-bar", "#fffcf0"),
        ];
        let (colours, wrong) = Colours::read(flexoki);
        assert!(wrong.is_empty());
        let style = style(true, colours);
        let shown = [style.shell.surface, style.shell.card, style.shell.control[0], style.bar.fill, style.bar.ink];
        assert_eq!(shown.map(to_hex), ["#1c1b1a", "#282726", "#343331", "#100f0f", "#fffcf0"]);
        // Not named, so it is made from the theme's text and surface instead of GNOME's.
        let gnome = self::style(true, Colours::default());
        assert!(!close(style.shell.track, gnome.shell.track));
        assert!(contrast(style.shell.text_second, style.shell.card) >= 4.5);
    }

    #[test]
    fn the_accent_is_the_users_unless_the_theme_names_one() {
        let style = |accent, colours| Style::new(&StyleOptions { accent, colours, ..StyleOptions::default() }).shell;
        let seen = |shell: Shell| [shell.accent[0], shell.look.accent, shell.on_accent].map(to_hex);
        assert_eq!(seen(style([0x91, 0x41, 0xac], Colours::default())), ["#9141ac", "#9141ac", "#ffffff"]);
        assert_eq!(seen(style([0xc8, 0x88, 0x00], Colours::default()))[2], "#ffffff");
        assert_eq!(seen(style([0xff, 0xee, 0x88], Colours::default()))[2], "#000000");
        let (theme, _) = Colours::read([("accent", "#4385be")]);
        assert_eq!(seen(style([0x91, 0x41, 0xac], theme))[0], "#4385be");
    }

    #[test]
    fn a_name_or_a_colour_that_is_none_is_told_and_changes_nothing() {
        let (colours, wrong) = Colours::read([("surfaces", "#ffffff"), ("text", "white-ish"), ("card", "#101010")]);
        assert_eq!(wrong, ["surfaces", "text"]);
        assert_eq!(colours.0.len(), 1);
    }

    #[test]
    fn gnomes_colours_are_those_of_the_spec() {
        let [dark, light] = [true, false].map(|dark| style(dark, Colours::default()).shell);
        for (shell, spec) in [(dark, ["#36363a", "#47474c", "#ffffff"]), (light, ["#fafafb", "#ffffff", "#222226"])] {
            assert_eq!([shell.osd, shell.on_osd].map(to_hex), ["#2e2e33", "#ffffff"]);
            let shown = [shell.surface, shell.card, shell.text];
            for (shown, spec) in shown.into_iter().zip(spec.map(|hex| parse_hex(hex).unwrap())) {
                assert!(contrast(shown, spec) < 1.03, "{} for {}", to_hex(shown), to_hex(spec));
            }
        }
    }

    #[test]
    fn a_line_from_the_right_keeps_its_first_word() {
        let day = "24 \u{62f}\u{64a}\u{633}\u{645}\u{628}\u{631} 2026";
        assert_eq!(all_of(day), format!("\u{200f}{day}"));
        assert_eq!(all_of(&format!("Mail\n{day}")), format!("Mail\n\u{200f}{day}"));
        for same in ["", "24 files", "Mail \u{62f}", "\u{62f}\u{64a} 24"] {
            assert_eq!(all_of(same), same);
        }
    }

    #[test]
    fn text_and_what_holds_it_grow_together() {
        let sizes = |text_scale| {
            let style = Style::new(&StyleOptions { text_scale, ..StyleOptions::default() });
            // GNOME's 11 pt are 14 pixels and two thirds.
            let look = style.shell.look;
            ((look.text_size.as_f32() * 3.).round(), look.line_height, style.em(32.))
        };
        assert_eq!(sizes(1.), (44., px(19.), px(32.)));
        assert_eq!(sizes(2.), (88., px(38.), px(64.)));
    }

    #[test]
    fn high_contrast_has_one_ink_and_edges_that_are_seen() {
        for dark in [true, false] {
            let of = |high_contrast| {
                let style = Style::new(&StyleOptions { dark, high_contrast, ..StyleOptions::default() });
                (style.shell, style.bar)
            };
            let ((usual, _), (strong, bar)) = (of(false), of(true));
            assert_eq!(strong.text_second, strong.text);
            assert_ne!(usual.text_second, usual.text);
            let edge = |shell: &Shell| contrast(shell.surface.blend(shell.border), shell.surface);
            assert!(edge(&strong) > 4.5 && edge(&strong) > edge(&usual), "{} {}", edge(&strong), edge(&usual));
            for colour in [strong.focus, strong.look.check_stroke, strong.look.accent] {
                assert!(contrast(strong.surface.blend(colour), strong.surface) > 4.5);
            }
            assert!(contrast(strong.look.on_accent, strong.look.accent) > 4.5);
            assert!(bar.line.is_some());
        }
    }

    #[test]
    fn reduced_motion_has_no_time() {
        let still = Style::new(&StyleOptions { reduced_motion: true, ..StyleOptions::default() });
        assert_eq!(still.time(), None);
        assert!(style(true, Colours::default()).time().is_some());
    }
}
