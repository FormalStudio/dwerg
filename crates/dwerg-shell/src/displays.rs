//! The ways to use more than one display, for the key that goes through them.

use dwerg_protocol::client::dwerg_desktop_v1::Arrangement;
use dwerg_ui::{
    gpui::{IntoElement, ParentElement, Styled, div, px},
    style::Style,
};
use nd_adwaita::{Glyph, button::STROKE, glyph};
use nd_icons::Icon;

use crate::{
    choices::{Choice, Choices, PICTURE},
    model::{Desktop, Displays},
    words,
};

/// The side of a sign.
const SIGN: f32 = 48.;

/// What the row is of.
pub struct Ways;

/// All of them with their names and signs, for the displays there are.
fn ways(displays: Displays) -> [(Arrangement, &'static str, &'static str); 4] {
    // One of the signs has a 1 in it. GNOME gives it to the one beside a laptop, and with monitors alone it is the main one.
    let (one, other) = ("video-single-display-symbolic", "video-display-symbolic");
    let (others, main) = match displays {
        Displays { builtin: true, .. } => ((words::EXTERNAL_ONLY, one), (words::BUILT_IN_ONLY, "computer-symbolic")),
        Displays { others: 1, .. } => ((words::SECOND_ONLY, other), (words::MAIN_ONLY, one)),
        _ => ((words::OTHERS_ONLY, other), (words::MAIN_ONLY, one)),
    };
    [
        (Arrangement::Mirror, words::MIRROR, "view-mirror-symbolic"),
        (Arrangement::Join, words::JOIN, "video-joined-displays-symbolic"),
        (Arrangement::Others, others.0, others.1),
        (Arrangement::Main, main.0, main.1),
    ]
}

impl Choices for Ways {
    const NAME: &str = "displays";
    const LABEL: &str = words::DISPLAYS;
    const COUNT: usize = 4;
    const WIDTH: f32 = 160.;

    fn all(style: &Style, desktop: &Desktop) -> Vec<Choice> {
        let Some(displays) = desktop.displays else { return Vec::new() };
        let choice = |(way, label, sign)| {
            let sign = glyph(Glyph::symbolic(Icon::Square, sign), px(SIGN), style.shell.text, STROKE);
            let room = div().w(px(PICTURE.0)).h(px(PICTURE.1)).flex().items_center().justify_center();
            Choice {
                label,
                is_selected: displays.selected == way,
                picture: room.child(sign).into_any_element(),
                take: Box::new(move |desktop| desktop.arrange(way)),
            }
        };
        ways(displays).map(choice).into()
    }
}
