//! The style of the moment, which every view of the shell reads and is drawn again for when it is another one.

use dwerg_services::clock;
use dwerg_settings::{Scheme, Settings};
use dwerg_ui::{
    gpui::{App, Global},
    style::{Colours, Style, StyleOptions},
};

/// The shell's styles.
pub struct Look {
    /// The bar's, and that of what opens from it.
    pub desktop: Style,
    /// The overview's, which is dark in every scheme.
    pub overview: Style,
    made_from: Source,
}

/// All that a look is made from.
#[derive(PartialEq)]
struct Source {
    options: StyleOptions,
    icons: String,
    /// Colours that are none.
    wrong: Vec<String>,
}

impl Global for Look {}

impl Look {
    /// Makes both styles from the settings, draws every window again and says so, unless they would be the same ones.
    pub fn set(settings: &Settings, cx: &mut App) -> bool {
        let named = settings.appearance.colours.iter().map(|(name, colour)| (name.as_str(), colour.as_str()));
        let (colours, wrong) = Colours::read(named);
        let usual = StyleOptions::default();
        let options = StyleOptions {
            dark: settings.appearance.style == Scheme::Dark,
            reduced_motion: settings.motion.reduced,
            text_scale: settings.fonts.text_scale() as f32,
            font: settings.fonts.family().map_or(usual.font, Into::into),
            rtl: is_rtl(&clock::locale(|name| std::env::var(name).ok()).to_string()),
            accent: settings.appearance.accent_rgb(),
            colours,
        };
        let wrong = wrong.into_iter().map(Into::into).collect();
        let source = Source { options, icons: settings.appearance.icons.clone(), wrong };
        if cx.try_global::<Self>().is_some_and(|look| look.made_from == source) {
            return false;
        }
        for name in &source.wrong {
            tracing::warn!("appearance.colours.{name} is no token, or its value no colour");
        }
        nd_icons::set_desktop_theme(&source.icons);
        let overview = Style::new(&StyleOptions { dark: true, ..source.options.clone() });
        cx.set_global(Self { desktop: Style::new(&source.options), overview, made_from: source });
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
