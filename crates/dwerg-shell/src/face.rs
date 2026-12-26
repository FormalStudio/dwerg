//! What the users look like.

use std::path::PathBuf;

use dwerg_ui::gpui::{Div, Hsla, IntoElement, ParentElement, Pixels, Styled, StyledImage, div, img};
use nd_adwaita::{Glyph, button::STROKE, glyph};
use nd_icons::Icon;

/// The picture of a user, by the name they log in with. Only `is_own` has one in the home folder that can be read.
pub(crate) fn picture(login: &str, is_own: bool) -> Option<PathBuf> {
    // Where AccountsService keeps the pictures, readable for everybody.
    let kept = PathBuf::from("/var/lib/AccountsService/icons").join(login);
    let home = std::env::home_dir().filter(|_| is_own).map(|home| home.join(".face"));
    [Some(kept), home].into_iter().flatten().find(|file| file.is_file())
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
