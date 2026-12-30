//! What the users look like.

use std::path::PathBuf;

use dwerg_ui::gpui::{Div, Hsla, IntoElement, ParentElement, Pixels, Styled, StyledImage, div, img};
use nd_adwaita::{Glyph, button::STROKE, glyph};
use nd_icons::Icon;

pub(crate) struct Profile {
    pub name: dwerg_ui::gpui::SharedString,
    picture: Option<PathBuf>,
}

impl Profile {
    pub fn own(accounts: &[dwerg_setup::Account]) -> Option<Self> {
        let id = crate::lock::own_id();
        if let Some(user) = accounts.iter().find(|user| user.id == id) {
            return Some(Self { name: user.shown_name().to_owned().into(), picture: user.avatar.clone() });
        }
        let (login, shown) = crate::lock::user(id)?;
        Some(Self { name: shown.into(), picture: Some(picture(login.to_str().ok()?, true)?) })
    }

    pub fn draw(&self, side: Pixels, ink: Hsla) -> Div {
        if let Some(file) = &self.picture {
            return draw(Some(file.clone()), side, ink);
        }
        let mut words = self.name.split_whitespace();
        let letters: String = [words.next(), words.next_back()]
            .into_iter()
            .flatten()
            .filter_map(|word| word.chars().next())
            .flat_map(char::to_uppercase)
            .collect();
        div()
            .size(side)
            .rounded_full()
            .bg(ink.opacity(0.13))
            .flex()
            .items_center()
            .justify_center()
            .text_size(side * 0.4)
            .text_color(ink)
            .child(letters)
    }
}

pub(crate) async fn accounts() -> Vec<dwerg_setup::Account> {
    let Ok(bus) = dwerg_services::bus::system().await else { return Vec::new() };
    dwerg_setup::Users::new(&bus).list().await.unwrap_or_default()
}

/// The picture of a user, by the name they log in with. Only `is_own` has one in the home folder that can be read.
pub(crate) fn picture(login: &str, is_own: bool) -> Option<PathBuf> {
    dwerg_settings::face(login, std::env::home_dir().filter(|_| is_own).as_deref())
}

/// Draws it in a circle, or the sign for somebody without one.
pub(crate) fn draw(picture: Option<PathBuf>, side: Pixels, ink: Hsla) -> Div {
    let nobody = move || {
        let sign = glyph(Glyph::symbolic(Icon::User, "avatar-default-symbolic"), side / 2., ink, STROKE);
        div().size(side).rounded_full().bg(ink.opacity(0.1)).flex().items_center().justify_center().child(sign)
    };
    let place = div().flex_none().size(side);
    match picture {
        Some(file) => {
            place.child(img(file).size_full().rounded_full().with_fallback(move || nobody().into_any_element()))
        }
        None => place.child(nobody()),
    }
}
