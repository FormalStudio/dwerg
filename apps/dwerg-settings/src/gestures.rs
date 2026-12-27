//! What a gesture on the touchpad does, as a picture: the fingers on the pad, and the desktop that follows them.

use dwerg_settings::Record;

use gpui::{linear_color_stop, linear_gradient};
use nd::{
    prelude::*,
    theme::{Palette, Preset, Scheme, color::contrast},
};
use toml::Value;

use crate::{Model, appearance::Backdrop, control::said, windows::window};

/// How wide the picture is where it has the room.
const WIDTH: f32 = 492.;
const PAD: [f32; 2] = [180., 124.];
const DESKTOP: [f32; 2] = [286., 144.];
const FINGER: f32 = 16.;
/// The longest of the sentences.
const LONGEST: &str = "Swipe right with three fingers to scroll through windows.";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Motion {
    Vertical,
    Horizontal,
    Pinch,
    Hold,
}

impl Motion {
    fn is_swipe(self) -> bool {
        matches!(self, Self::Vertical | Self::Horizontal)
    }
}

/// What the desktop does.
#[derive(Debug, PartialEq, Eq)]
enum Does {
    Nothing,
    Overview,
    Workspaces,
    Strip,
    /// Something with this name, once the fingers are lifted.
    Runs(String),
}

/// The fingers of a gesture, and how they move.
fn hand(key: &str) -> Option<(usize, Motion)> {
    let (fingers, motion) = key.strip_prefix("gestures.")?.split_once('-')?;
    let fingers = match fingers {
        "three" => 3,
        "four" => 4,
        _ => return None,
    };
    let motion = match motion {
        "vertical" => Motion::Vertical,
        "horizontal" => Motion::Horizontal,
        "pinch" => Motion::Pinch,
        "hold" => Motion::Hold,
        _ => return None,
    };
    Some((fingers, motion))
}

/// Whether a setting is what a gesture does.
pub fn is_gesture(key: &str) -> bool {
    hand(key).is_some()
}

/// Whether the desktop follows a gesture in this way. What it does when the fingers are lifted goes with all.
pub fn follows(key: &str, value: &str) -> bool {
    let Some((_, motion)) = hand(key) else { return true };
    match value {
        "sideways" => motion == Motion::Horizontal,
        "workspaces" => motion.is_swipe(),
        "overview" => motion != Motion::Hold,
        _ => true,
    }
}

fn does(record: &Record, motion: Motion, model: &Model) -> Does {
    let value = model.now(&record.key);
    match value.and_then(Value::as_str).unwrap_or("none") {
        "overview" if motion != Motion::Hold => Does::Overview,
        "sideways" if motion == Motion::Horizontal => Does::Strip,
        "sideways" | "workspaces" if motion.is_swipe() => Does::Workspaces,
        "none" | "overview" | "sideways" | "workspaces" => Does::Nothing,
        _ => Does::Runs(said(record, value)),
    }
}

/// Whether the desktop does something at a gesture.
pub fn does_something(record: &Record, model: &Model) -> bool {
    hand(&record.key).is_some_and(|(_, motion)| does(record, motion, model) != Does::Nothing)
}

/// The line under what a gesture does, where that is not plain.
pub fn help(record: &Record, model: &Model) -> &'static str {
    let Some((_, motion)) = hand(&record.key) else { return "" };
    match does(record, motion, model) {
        Does::Strip if model.vertical_workspaces() => {
            if ["gestures.three-vertical", "gestures.four-vertical"].iter().any(|key| {
                crate::words::has_effect(key, model) && model.now(key).and_then(|v| v.as_str()) == Some("workspaces")
            }) {
                "Swipe up or down to switch workspaces."
            } else {
                ""
            }
        }
        Does::Strip => "At either end, swipe again to switch workspaces.",
        Does::Runs(_) if !motion.is_swipe() => "Lift your fingers to run this action.",
        _ => "",
    }
}

fn is_natural(model: &Model) -> bool {
    model.now("touchpad.natural-scroll").and_then(Value::as_bool) != Some(false)
}

fn sentence(fingers: usize, motion: Motion, does: &Does, is_natural: bool) -> String {
    let fingers = if fingers == 3 { "three fingers" } else { "four fingers" };
    let to = match does {
        Does::Overview => "to open the overview",
        Does::Workspaces => "to switch workspaces",
        Does::Strip => "to scroll through windows",
        Does::Nothing => {
            return match motion {
                Motion::Vertical => format!("Swiping up or down with {fingers} does nothing."),
                Motion::Horizontal => format!("Swiping left or right with {fingers} does nothing."),
                Motion::Pinch => format!("Pinching or spreading {fingers} does nothing."),
                Motion::Hold => format!("Resting {fingers} does nothing."),
            };
        }
        Does::Runs(_) => {
            return match motion {
                Motion::Vertical => format!("Swipe up or down with {fingers}, then lift them."),
                Motion::Horizontal => format!("Swipe left or right with {fingers}, then lift them."),
                Motion::Pinch => format!("Pinch or spread {fingers}, then lift them."),
                Motion::Hold => format!("Rest {fingers} on the touchpad, then lift them."),
            };
        }
    };
    let way = match (motion, is_natural) {
        (Motion::Vertical, true) => "up",
        (Motion::Vertical, false) => "down",
        (Motion::Horizontal, true) => "left",
        (Motion::Horizontal, false) => "right",
        (Motion::Pinch | Motion::Hold, _) => return format!("Pinch {fingers} {to}."),
    };
    format!("Swipe {way} with {fingers} {to}.")
}

/// The picture of a gesture, and what it says. `room` is how wide the page is.
pub fn picture(record: &Record, room: f32, model: &Entity<Model>, cx: &App) -> Option<AnyElement> {
    let (fingers, motion) = hand(&record.key)?;
    let state = model.read(cx);
    let (does, is_natural) = (does(record, motion, state), is_natural(state));
    let scale = (room / WIDTH).min(1.);
    let pad = pad(fingers, motion, matches!(does, Does::Runs(_)), is_natural, scale, cx);
    let desktop = desktop(&does, scale, model, cx);
    let both = h_flex().justify_center().items_center().gap(px(26. * scale)).child(pad).child(desktop);
    let centered = |words: String| text(words).w_full().text_center();
    // The rows under it stay where they are when another sentence takes more lines.
    let room = div().w_full().invisible().child(centered(LONGEST.into()));
    let words = div().absolute().inset_0().child(centered(sentence(fingers, motion, &does, is_natural)));
    let line = div().relative().w_full().child(room).child(words);
    Some(v_flex().w_full().gap(px(10.)).child(both).child(line).into_any_element())
}

/// Places a box by the measures of the picture at its full size.
fn place(scale: f32) -> impl Fn([f32; 4]) -> Div + Copy {
    let to = move |length: f32| px((length * scale).round());
    move |[x, y, width, height]| div().absolute().left(to(x)).top(to(y)).w(to(width)).h(to(height))
}

/// The touchpad. Fingers that only do something when they are lifted are rings.
fn pad(fingers: usize, motion: Motion, is_lifted: bool, is_natural: bool, scale: f32, cx: &App) -> Div {
    let theme = cx.theme();
    let (ground, ink) = (theme.surface.sidebar, theme.text.primary);
    let is_seen = contrast(theme.accent, ground) >= 3.;
    let place = place(scale);
    let round = |[x, y]: [f32; 2]| place([x - FINGER / 2., y - FINGER / 2., FINGER, FINGER]).rounded_full();
    let across = |at: usize| 22. * (at as f32 - (fingers as f32 - 1.) / 2.);
    // No finger is as long as the one beside it.
    let along = |at: usize| if fingers == 3 { [6., 0., 5.][at] } else { [7., 0., 3., 11.][at] };
    // Without natural scrolling the same comes of the opposite way.
    let turned = |[x, y]: [f32; 2]| match motion {
        Motion::Vertical if !is_natural => [x, PAD[1] - y],
        Motion::Horizontal if !is_natural => [PAD[0] - x, y],
        _ => [x, y],
    };
    let centers: Vec<[f32; 2]> = (0..fingers)
        .map(|at| match motion {
            Motion::Vertical => turned([90. + across(at), 48. + along(at)]),
            Motion::Horizontal => turned([66. + along(at), 60. + across(at)]),
            Motion::Hold => [90. + across(at), 55. + along(at)],
            Motion::Pinch if fingers == 3 => [[90., 41.], [71., 74.], [109., 74.]][at],
            Motion::Pinch => [[73., 43.], [107., 43.], [73., 77.], [107., 77.]][at],
        })
        .collect();
    let mut tails = Vec::new();
    for [x, y] in &centers {
        let half = FINGER / 2.;
        let swept = |at: [f32; 4], angle: f32| {
            let stops =
                [linear_color_stop(theme.accent.opacity(0.4), 0.), linear_color_stop(theme.accent.opacity(0.), 1.)];
            place(at).bg(linear_gradient(angle, stops[0], stops[1]))
        };
        match (motion, is_natural) {
            (Motion::Vertical, true) => tails.push(swept([x - half, *y, FINGER, 47.], 180.)),
            (Motion::Vertical, false) => tails.push(swept([x - half, y - 47., FINGER, 47.], 0.)),
            (Motion::Horizontal, true) => tails.push(swept([*x, y - half, 64., FINGER], 90.)),
            (Motion::Horizontal, false) => tails.push(swept([x - 64., y - half, 64., FINGER], 270.)),
            (Motion::Pinch, _) => tails.extend((1..=12).map(|step| {
                let far = step as f32 / 12.;
                round([x + (x - 90.) * far, y + (y - 60.) * far]).bg(theme.accent.opacity(0.13 - 0.12 * far))
            })),
            (Motion::Hold, _) => {}
        }
    }
    let contact = |at: &[f32; 2]| match (is_lifted, is_seen) {
        (true, _) => round(*at).bg(ground).border(px(2.5)).border_color(if is_seen { theme.accent } else { ink }),
        (false, true) => round(*at).bg(theme.accent),
        (false, false) => round(*at).bg(theme.accent).border(px(1.)).border_color(ink),
    };
    let arrow = match (motion, is_natural) {
        (Motion::Vertical, true) => Some((Icon::ChevronUp, [90., 22.])),
        (Motion::Vertical, false) => Some((Icon::ChevronDown, [90., 22.])),
        (Motion::Horizontal, true) => Some((Icon::ChevronLeft, [36., 60.])),
        (Motion::Horizontal, false) => Some((Icon::ChevronRight, [36., 60.])),
        (Motion::Pinch | Motion::Hold, _) => None,
    };
    let arrow = arrow.map(|(way, at)| {
        let [x, y] = turned(at);
        place([x - 13., y - 13., 26., 26.]).child(icon(way, 26. * scale).text_color(ink))
    });
    div()
        .relative()
        .flex_none()
        .w(px(PAD[0] * scale))
        .h(px(PAD[1] * scale))
        .rounded(px(12.))
        .bg(ground)
        .border(px(1.))
        .border_color(ink.opacity(0.24))
        .child(place([89., 109., 1., 14.]).bg(ink.opacity(0.19)))
        .children(tails)
        .children(centers.iter().map(contact))
        .children(arrow)
}

/// The desktop in the middle of what the fingers do to it.
fn desktop(does: &Does, scale: f32, model: &Entity<Model>, cx: &App) -> Div {
    let theme = cx.theme();
    let is_dark = theme.is_dark();
    let palette = Palette::baked_for(Preset::Adwaita, if is_dark { Scheme::Dark } else { Scheme::Light });
    let place = place(scale);
    let wallpaper = |at: [f32; 4], radius: f32| {
        let backdrop = Backdrop::of_style(is_dark, model.read(cx)).draw(px(radius * scale), model);
        place(at).overflow_hidden().rounded(px(radius * scale)).child(backdrop)
    };
    // A window in a box of this size.
    let window = |[x, y, width, height]: [f32; 4], of: [f32; 2]| {
        let window = window(&palette, x / of[0], y / of[1], width / of[0], height / of[1]);
        if is_dark { window.border(px(1.)).border_color(palette.text_primary.opacity(0.25)) } else { window }
    };
    let whole = [0., 0., DESKTOP[0], DESKTOP[1]];
    // What is behind the workspaces is dark in both styles.
    let behind = || {
        let ground = Palette::baked_for(Preset::Adwaita, Scheme::Dark).surface;
        place(whole).bg(ground).child(div().absolute().inset_0().bg(gpui::black().opacity(0.16)))
    };
    let parts: Vec<Div> = match does {
        Does::Nothing => {
            let windows = [[23., 14., 160., 86.], [97., 43., 166., 86.]];
            vec![wallpaper(whole, 9.).children(windows.map(|at| window(at, DESKTOP)))]
        }
        Does::Overview => {
            let windows = [[46., 45., 68., 54.], [120., 49., 54., 46.], [180., 41., 60., 62.]];
            let app = |at: usize| {
                let color = if at == 1 { theme.accent } else { gpui::white().opacity(0.75) };
                place([109. + 15. * at as f32, 129., 8., 8.]).rounded(px(2.)).bg(color)
            };
            let mut parts = vec![behind()];
            parts.extend([-192., 36., 264.].map(|x| wallpaper([x, 24., 214., 96.], 7.)));
            parts.push(place(whole).children(windows.map(|at| window(at, DESKTOP))));
            parts.push(place([113., 10., 60., 6.]).rounded_full().bg(gpui::white().opacity(0.25)));
            parts.push(place([101., 126., 84., 14.]).rounded(px(6. * scale)).bg(gpui::white().opacity(0.15)));
            parts.extend((0..5).map(app));
            parts
        }
        Does::Workspaces => {
            // Each has its windows from its own left.
            let leaves = [[52., 22., 150., 87.], [119., 46., 142., 78.]];
            let comes = [[22., 18., 119., 108.], [152., 18., 112., 108.]];
            let workspace = |x: f32, y: f32, windows: [[f32; 4]; 2]| {
                wallpaper([x, y, DESKTOP[0], DESKTOP[1]], 0.).children(windows.map(|at| window(at, DESKTOP)))
            };
            if model.read(cx).vertical_workspaces() {
                vec![behind(), workspace(0., -76., leaves), workspace(0., 78., comes)]
            } else {
                vec![behind(), workspace(-164., 0., leaves), workspace(132., 0., comes)]
            }
        }
        Does::Strip => {
            let columns = [-108., 64., 236.].map(|x| window([x, 13., 158., 118.], DESKTOP));
            vec![wallpaper(whole, 9.).children(columns)]
        }
        Does::Runs(name) => {
            let name = text(name.clone()).text_size(px(19.)).font_weight(FontWeight::BOLD).text_color(gpui::white());
            let over = h_flex().absolute().inset_0().px(px(16.)).justify_center().items_center();
            vec![wallpaper(whole, 9.), over.bg(gpui::black().opacity(0.6)).child(name)]
        }
    };
    // What is cut off is cut off straight, so the page goes over the corners.
    let corners = div().absolute().inset(px(-9.)).rounded(px(18.)).border(px(9.)).border_color(theme.surface.base);
    let edge = if is_dark { gpui::white() } else { gpui::black() };
    div()
        .relative()
        .flex_none()
        .w(px(DESKTOP[0] * scale))
        .h(px(DESKTOP[1] * scale))
        .overflow_hidden()
        .children(parts)
        .child(corners)
        .child(div().absolute().inset_0().rounded(px(9.)).border(px(1.)).border_color(edge.opacity(0.1)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_gesture_is_said_with_its_fingers_and_its_way() {
        let runs = Does::Runs("Lock Screen".into());
        for (key, does, is_natural, wanted) in [
            ("gestures.three-vertical", &Does::Overview, true, "Swipe up with three fingers to open the overview."),
            ("gestures.three-vertical", &Does::Overview, false, "Swipe down with three fingers to open the overview."),
            (
                "gestures.four-horizontal",
                &Does::Workspaces,
                false,
                "Swipe right with four fingers to switch workspaces.",
            ),
            ("gestures.four-pinch", &Does::Overview, false, "Pinch four fingers to open the overview."),
            ("gestures.three-hold", &runs, true, "Rest three fingers on the touchpad, then lift them."),
            ("gestures.three-hold", &Does::Nothing, true, "Resting three fingers does nothing."),
        ] {
            let (fingers, motion) = hand(key).unwrap_or((0, Motion::Hold));
            assert_eq!(sentence(fingers, motion, does, is_natural), wanted);
        }
        for fingers in [3, 4] {
            for motion in [Motion::Vertical, Motion::Horizontal, Motion::Pinch, Motion::Hold] {
                for does in [&runs, &Does::Nothing, &Does::Overview, &Does::Workspaces, &Does::Strip] {
                    assert!(sentence(fingers, motion, does, false).len() <= LONGEST.len());
                }
            }
        }
        assert!(!is_gesture("gestures.distance"));
    }

    #[test]
    fn only_what_the_desktop_can_follow_is_offered() {
        for (key, wanted) in [
            ("gestures.three-vertical", [true, true, false]),
            ("gestures.four-horizontal", [true, true, true]),
            ("gestures.four-pinch", [true, false, false]),
            ("gestures.three-hold", [false, false, false]),
        ] {
            assert_eq!(["overview", "workspaces", "sideways"].map(|value| follows(key, value)), wanted, "{key}");
            assert!(follows(key, "none") && follows(key, "lock"));
        }
    }
}
