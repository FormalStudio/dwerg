//! The style of the moment, which every view of the shell reads and is drawn again for when it is another one.

use std::{
    fs::OpenOptions,
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
    sync::Mutex,
};

use dwerg_services::clock;
use dwerg_settings::{Accent, Appearance, BACKGROUNDS, Either, Font, MatugenStyle, Scheme, Settings, theme_folders};
use dwerg_theme::{Variant, qt};
use dwerg_ui::{
    gpui::{App, AppContext, Global},
    style::{Colours, Style, StyleOptions},
};

/// The shell's styles.
pub struct Look {
    /// The bar's, and that of what opens from it.
    pub desktop: Style,
    /// The overview's, which is dark in every scheme.
    pub overview: Style,
    made_from: Source,
    seed: Option<[u8; 3]>,
}

/// All that a look is made from.
#[derive(Clone, PartialEq)]
struct Source {
    options: StyleOptions,
    icons: String,
    variant: Option<Variant>,
    wallpaper: Option<PathBuf>,
    /// Colours that are none.
    wrong: Vec<String>,
}

impl Global for Look {}

fn variant(style: MatugenStyle) -> Option<Variant> {
    Some(match style {
        MatugenStyle::Off => return None,
        MatugenStyle::TonalSpot => Variant::TonalSpot,
        MatugenStyle::Vibrant => Variant::Vibrant,
        MatugenStyle::Expressive => Variant::Expressive,
        MatugenStyle::Fidelity => Variant::Fidelity,
        MatugenStyle::Content => Variant::Content,
        MatugenStyle::Neutral => Variant::Neutral,
        MatugenStyle::Monochrome => Variant::Monochrome,
        MatugenStyle::Rainbow => Variant::Rainbow,
        MatugenStyle::FruitSalad => Variant::FruitSalad,
    })
}

fn accent(appearance: &Appearance) -> ([u8; 3], Option<PathBuf>) {
    if !matches!(appearance.accent, Either::This(Accent::Wallpaper)) {
        return (appearance.accent_rgb(), None);
    }
    let [r, g, b, _] = appearance.background_colour.rgba();
    match appearance.picture() {
        Some(Either::This(color)) => {
            let [r, g, b, _] = color.rgba();
            ([r, g, b], None)
        }
        Some(Either::That(path)) => ([r, g, b], Some(path.clone())),
        None => ([r, g, b], appearance.style.wallpaper_in(Path::new(BACKGROUNDS))),
    }
}

fn read_seed(path: &Path) -> Option<[u8; 3]> {
    let file = OpenOptions::new().read(true).custom_flags(libc::O_NONBLOCK).open(path).ok()?;
    let info = file.metadata().ok()?;
    if !info.is_file() || info.len() > dwerg_theme::wallpaper::LARGEST_FILE {
        return None;
    }
    // The GTK bridge and the shell resolve the same wallpaper on separate workers.
    type Stamp = (u64, u64, i64, i64);
    static LAST: Mutex<Option<(Stamp, [u8; 3])>> = Mutex::new(None);
    let stamp = (info.dev(), info.ino(), info.mtime(), info.mtime_nsec());
    let mut last = LAST.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some((_, seed)) = last.filter(|(before, _)| *before == stamp) {
        return Some(seed);
    }
    let thumbnail = dwerg_theme::wallpaper::decode(file, 1 << 29).ok()?.thumbnail(128, 128).to_rgb8();
    let seed = dwerg_theme::seed(thumbnail.pixels().map(|pixel| pixel.0))?;
    *last = Some((stamp, seed));
    Some(seed)
}

/// The GTK rules and the light and dark NativeDesktop palettes, built on the bridge's worker.
pub(crate) fn application_colors(appearance: &Appearance) -> Option<(String, String)> {
    let variant = variant(appearance.matugen_style)?;
    let (fallback, picture) = accent(appearance);
    let seed = picture.as_deref().and_then(read_seed).unwrap_or(fallback);
    let colors = |dark| {
        let mut tokens = dwerg_theme::palette(seed, variant, dark).collect::<std::collections::BTreeMap<_, _>>();
        for (name, value) in &appearance.colours {
            if let Some(slot) = tokens.get_mut(name.as_str()) {
                *slot = value.as_str().to_owned();
            }
        }
        tokens
    };
    let (light, dark) = (colors(false), colors(true));
    let now = if appearance.style == Scheme::Dark { &dark } else { &light };
    let css_color = |name: &str| {
        if let Some(value) = appearance.colours.get(name).filter(|v| v.as_str().len() == 9) {
            let [r, g, b, a] = value.rgba();
            format!("rgba({r}, {g}, {b}, {:.6})", f32::from(a) / 255.)
        } else {
            now[name].clone()
        }
    };
    let css = format!(
        r#"@define-color theme_bg_color {window};
@define-color theme_fg_color {text};
@define-color theme_base_color {view};
@define-color theme_text_color {text};
@define-color theme_selected_bg_color {accent};
@define-color theme_selected_fg_color {on_accent};
@define-color accent_bg_color {accent};
@define-color accent_fg_color {on_accent};
@define-color window_bg_color {window};
@define-color window_fg_color {text};
@define-color borders {border};
.background, dialog, messagedialog {{ background-color: {window}; color: {text}; }}
headerbar, .titlebar, toolbar, menubar, popover, menu {{ background-image: none; background-color: {surface}; color: {text}; border-color: {border}; }}
.sidebar {{ background-color: {sidebar}; color: {text}; }}
.view, textview text, entry {{ background-color: {view}; color: {text}; }}
button:not(:disabled):not(.flat) {{ background-image: none; background-color: {card}; color: {text}; border-color: {border}; }}
button:not(:disabled):hover {{ background-color: shade({card}, 0.9); }}
button.suggested-action:not(:disabled), selection, *:selected, switch:checked, scale highlight, progressbar progress {{
  background-image: none; background-color: {accent}; color: {on_accent};
}}
"#,
        window = css_color("window"),
        text = css_color("text"),
        view = css_color("view"),
        accent = css_color("accent"),
        on_accent = css_color("on-accent"),
        border = css_color("border"),
        surface = css_color("surface"),
        sidebar = css_color("sidebar"),
        card = css_color("card")
    );
    Some((css, serde_json::json!({"light": light, "dark": dark}).to_string()))
}

/// What Qt's apps are told, with GNOME's colours where no palette is made from the accent.
pub(crate) fn for_qt(settings: &Settings) -> qt::Look {
    let appearance = &settings.appearance;
    let (fallback, picture) = accent(appearance);
    let seed = picture.as_deref().and_then(read_seed).unwrap_or(fallback);
    let colours = |dark| {
        let mut tokens: Vec<_> = match variant(appearance.matugen_style) {
            Some(variant) => dwerg_theme::palette(seed, variant, dark).collect(),
            None => qt::gnome(seed, dark).collect(),
        };
        tokens.extend(appearance.colours.iter().map(|(name, value)| (name.as_str(), value.as_str().to_owned())));
        qt::Colours::new(tokens, dark)
    };
    let font = |font: &str| {
        let font = Font::read(font);
        let points = font.size.unwrap_or(11.) * settings.fonts.scale * settings.accessibility.text();
        qt::Font { family: font.family().to_owned(), style: font.style, points }
    };
    let icons = &appearance.icons;
    let has_icons = !icons.is_empty() && theme_folders("icons").iter().any(|folder| folder.join(icons).is_dir());
    qt::Look {
        dark: appearance.style == Scheme::Dark,
        light_colours: colours(false),
        dark_colours: colours(true),
        interface: font(&settings.fonts.interface),
        monospace: font(&settings.fonts.monospace),
        icons: has_icons.then(|| icons.clone()),
    }
}

impl Source {
    fn style(&self, dark: bool, seed: Option<[u8; 3]>) -> Style {
        let accent = seed.unwrap_or(self.options.accent);
        let mut options = StyleOptions { dark, accent, ..self.options.clone() };
        if let Some(variant) = self.variant {
            let palette = dwerg_theme::palette(accent, variant, dark).collect::<Vec<_>>();
            let (generated, wrong) = Colours::read(palette.iter().map(|(key, value)| (*key, value.as_str())));
            debug_assert!(wrong.is_empty(), "unknown palette tokens: {wrong:?}");
            options.colours = options.colours.with_defaults(generated);
        }
        Style::new(&options)
    }

    fn resolve(self, seed: Option<[u8; 3]>) -> Look {
        let desktop = self.style(self.options.dark, seed);
        let overview = if self.options.dark { desktop.clone() } else { self.style(true, seed) };
        Look { desktop, overview, made_from: self, seed }
    }
}

impl Look {
    /// Makes both styles from the settings, draws every window again and says so, unless they would be the same ones.
    pub fn set(settings: &Settings, cx: &mut App) -> bool {
        let named = settings.appearance.colours.iter().map(|(name, colour)| (name.as_str(), colour.as_str()));
        let (colours, wrong) = Colours::read(named);
        let usual = StyleOptions::default();
        let (accent, wallpaper) = accent(&settings.appearance);
        let options = StyleOptions {
            dark: settings.appearance.style == Scheme::Dark,
            reduced_motion: settings.motion.reduced,
            high_contrast: settings.accessibility.high_contrast,
            text_scale: (settings.fonts.text_scale() * settings.accessibility.text()) as f32,
            font: settings.fonts.family().map_or(usual.font, Into::into),
            rtl: is_rtl(&clock::locale(|name| std::env::var(name).ok()).to_string()),
            accent,
            colours,
        };
        let wrong = wrong.into_iter().map(Into::into).collect();
        let source = Source {
            options,
            icons: settings.appearance.icons.clone(),
            variant: variant(settings.appearance.matugen_style),
            wallpaper,
            wrong,
        };
        if cx.try_global::<Self>().is_some_and(|look| look.made_from == source) {
            return false;
        }
        for name in &source.wrong {
            tracing::warn!("appearance.colours.{name} is no token, or its value no colour");
        }
        nd_icons::set_desktop_theme(&source.icons);
        // Decode a new picture off the UI thread. A change of palette during the read uses the same result.
        let previous = cx.try_global::<Self>().filter(|look| look.made_from.wallpaper == source.wallpaper);
        let seed = previous.and_then(|look| look.seed);
        if previous.is_none()
            && let Some(path) = source.wallpaper.clone()
        {
            let read = cx.background_spawn(async move { (read_seed(&path), path) });
            cx.spawn(async move |cx| {
                let (Some(seed), path) = read.await else { return };
                cx.update(|cx| {
                    let source = &Self::of(cx).made_from;
                    if source.wallpaper.as_ref() == Some(&path) {
                        cx.set_global(source.clone().resolve(Some(seed)));
                        cx.refresh_windows();
                    }
                });
            })
            .detach();
        }
        cx.set_global(source.resolve(seed));
        cx.refresh_windows();
        true
    }

    /// The style of the bar. That of a display with a notch is black in every scheme, as the notch is.
    pub fn bar(&self, has_notch: bool) -> &Style {
        if has_notch { &self.overview } else { &self.desktop }
    }

    /// The styles of now.
    pub fn of(cx: &App) -> &Self {
        cx.global()
    }
}

/// Whether the language of a locale is written from right to left.
fn is_rtl(locale: &str) -> bool {
    let language = locale.split('_').next().unwrap_or_default();
    matches!(language, "ar" | "ckb" | "dv" | "fa" | "he" | "ks" | "ps" | "sd" | "ug" | "ur" | "yi")
}

#[cfg(test)]
mod tests {
    use super::*;
    use nd_theme::color::{contrast, to_hex};

    #[test]
    fn both_schemes_use_the_palette_without_losing_explicit_colors() {
        let (colours, _) = Colours::read([("bar", "#123456")]);
        let source = Source {
            options: StyleOptions { colours, ..StyleOptions::default() },
            icons: String::new(),
            variant: variant(MatugenStyle::Vibrant),
            wallpaper: None,
            wrong: Vec::new(),
        };
        let red = source.clone().resolve(Some([255, 0, 0]));
        let blue = source.resolve(Some([0, 0, 255]));
        assert_ne!(red.desktop.shell.accent[0], blue.desktop.shell.accent[0]);
        assert_ne!(red.desktop.shell.surface, red.overview.shell.surface);
        for style in [red.desktop, red.overview] {
            assert_eq!(to_hex(style.bar.fill), "#123456");
            assert!(contrast(style.shell.text, style.shell.surface) >= 4.5);
            assert!(contrast(style.shell.on_accent, style.shell.accent[0]) >= 4.5);
        }
    }

    #[test]
    fn application_palettes_match_the_shell_and_can_be_turned_off() -> Result<(), Box<dyn std::error::Error>> {
        let mut appearance = Appearance::default();
        assert!(application_colors(&appearance).is_none());
        appearance.matugen_style = MatugenStyle::Expressive;
        let (css, colors) = application_colors(&appearance).ok_or("no palette")?;
        let native = format!(r#"{{"colors":{colors}}}"#);
        assert!(nd_theme::matugen::MatugenTheme::parse(&native)?.has_colours());
        let json: serde_json::Value = serde_json::from_str(&colors)?;
        let accent = json["light"]["accent"].as_str().ok_or("no accent")?;
        assert!(css.contains(&format!("theme_selected_bg_color {accent};")));
        appearance.style = Scheme::Dark;
        let (dark, _) = application_colors(&appearance).ok_or("no palette")?;
        assert_ne!(dark, css);
        appearance.colours.insert("window".into(), "#11223380".to_owned().try_into()?);
        let (css, json) = application_colors(&appearance).ok_or("no palette")?;
        assert!(css.contains("rgba(17, 34, 51, 0.501961)"));
        assert!(json.contains("#11223380"));
        Ok(())
    }

    #[test]
    fn qts_apps_get_gnomes_colours_or_those_of_the_palette_and_the_fonts_at_the_size_of_all_text() {
        let read = |text: &str| {
            let layers = [(dwerg_settings::Origin::User, text.to_owned())];
            let (settings, mistakes) = Settings::from_layers(layers, &Settings::default());
            assert_eq!(mistakes, []);
            for_qt(&settings)
        };
        let light = "fonts.interface = 'Inter Semi-Bold 10'\nfonts.scale = 1.5\nappearance.icons = 'no-such-theme'";
        let look = read(light);
        assert!(!look.dark);
        assert_eq!((&*look.interface.family, &*look.interface.style), ("Inter", "Semi-Bold"));
        assert_eq!((look.interface.points, look.icons), (15., None));
        let made = read("appearance.style = 'dark'\nappearance.matugen-style = 'vibrant'");
        assert!(made.dark);
        assert_ne!(format!("{:?}", made.dark_colours), format!("{:?}", look.dark_colours));
    }

    #[test]
    fn a_wallpaper_supplies_the_seed() -> Result<(), Box<dyn std::error::Error>> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("wallpaper.png");
        image::RgbImage::from_pixel(160, 90, image::Rgb([255, 0, 0])).save(&path)?;
        assert_eq!(read_seed(&path), Some([255, 0, 0]));
        assert_eq!(read_seed(directory.path()), None);
        let jxl = directory.path().join("wallpaper.jxl");
        std::fs::write(&jxl, include_bytes!("../../dwerg-theme/src/red-blue.jxl"))?;
        assert!(read_seed(&jxl).is_some());
        Ok(())
    }
}
