//! What plugins have in the bar, and the icons that they can name.

use dwerg_plugin_api::BarItem;
use dwerg_ui::{
    gpui::{Div, Hsla, ParentElement, SharedString, Styled},
    style::{Style, Type},
};
use nd_adwaita::Glyph;
use nd_icons::Icon;

/// The labels of all plugins, and those of them that have an icon.
#[derive(Clone, Debug, Default, PartialEq)]
pub(in crate::panel) struct Labels {
    pub text: SharedString,
    pub items: Vec<BarItem>,
}

impl Labels {
    pub fn is_empty(&self) -> bool {
        self.text.is_empty() && self.items.is_empty()
    }

    /// For a screen reader.
    pub fn spoken(&self) -> SharedString {
        let items = self.items.iter().map(|item| item.label.as_str());
        let all: Vec<_> = items.chain(Some(&*self.text).filter(|text| !text.is_empty())).collect();
        all.join(", ").into()
    }

    pub fn draw(&self, style: &Style, ink: Hsla) -> Div {
        let item = |item: &BarItem| {
            let icon = style.bar_icons(item.icon.as_deref().and_then(symbol), ink);
            let text = style.bar_text_of_icon(SharedString::from(item.text.clone())).pr(style.em(13.));
            style.row().child(icon).child(text)
        };
        let text = (!self.text.is_empty()).then(|| style.bar_text(self.text.clone()).max_w(style.em(200.)).truncate());
        style.text(style.row().children(self.items.iter().map(item)).children(text), Type::Title).text_color(ink)
    }
}

/// An icon of the desktop's theme that a plugin may name.
pub(crate) fn symbol(name: &str) -> Option<Glyph> {
    const NAMES: [&str; 11] = [
        "weather-clear-symbolic",
        "weather-clear-night-symbolic",
        "weather-few-clouds-symbolic",
        "weather-few-clouds-night-symbolic",
        "weather-overcast-symbolic",
        "weather-fog-symbolic",
        "weather-showers-scattered-symbolic",
        "weather-showers-symbolic",
        "weather-snow-symbolic",
        "weather-storm-symbolic",
        "x-office-calendar-symbolic",
    ];
    let name = NAMES.into_iter().find(|known| *known == name)?;
    let fallback = match name {
        "x-office-calendar-symbolic" => Icon::Calendar,
        _ if name.contains("-night-") => Icon::Moon,
        _ => Icon::MapPin,
    };
    Some(Glyph::symbolic(fallback, name))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_screen_reader_says_each_and_only_known_icons_are_drawn() {
        let bar = BarItem { icon: None, text: "4°".into(), label: "New York, Overcast, 4°".into() };
        let labels = Labels { text: "Hello".into(), items: vec![bar] };
        assert_eq!(&*labels.spoken(), "New York, Overcast, 4°, Hello");
        assert!(Labels::default().is_empty());
        assert!(symbol("weather-snow-symbolic").is_some());
        assert!(symbol("../../secret").is_none());
    }
}
