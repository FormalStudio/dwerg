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
}

impl Global for Look {}

impl Look {
    /// Makes both styles from the settings and draws every window again.
    pub fn set(settings: &Settings, cx: &mut App) {
        let named = settings.appearance.colours.iter().map(|(name, colour)| (name.as_str(), colour.as_str()));
        let (colours, wrong) = Colours::read(named);
        for name in wrong {
            tracing::warn!("appearance.colours.{name} is no token, or its value no colour");
        }
        let options = StyleOptions {
            dark: settings.appearance.style == Scheme::Dark,
            reduced_motion: settings.motion.reduced,
            text_scale: settings.fonts.scale as f32,
            rtl: is_rtl(&clock::locale(|name| std::env::var(name).ok()).to_string()),
            colours,
            ..StyleOptions::default()
        };
        let overview = Style::new(&StyleOptions { dark: true, ..options.clone() });
        nd_icons::set_desktop_theme(&settings.appearance.icons);
        cx.set_global(Self { desktop: Style::new(&options), overview });
        cx.refresh_windows();
    }

    /// Whether two settings have the same look, as [`Look::set`] reads them.
    pub fn is_same(a: &Settings, b: &Settings) -> bool {
        a.appearance == b.appearance && a.motion == b.motion && a.fonts == b.fonts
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
