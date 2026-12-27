use dwerg_services::audio::{Device, Way, Wish};
use dwerg_settings::Sound as Wanted;
use dwerg_ui::gpui::{App, DisplayId};
use nd_adwaita::Glyph;
use nd_icons::Icon;

use super::Picture;
use crate::{chimes, look::Look, panel::Shown, words};

/// How much a key with Shift changes the volume.
const LITTLE: f64 = 0.02;

/// The icon of the brightness.
pub(crate) const BRIGHTNESS: Glyph = Glyph::symbolic(Icon::Lightbulb, "display-brightness-symbolic");
/// The icon of the light behind the keys.
pub(crate) const KEYS: Glyph = Glyph::symbolic(Icon::Lightbulb, "keyboard-brightness-symbolic");

/// A key for the sound or the brightness.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Key {
    /// For the volume of a device.
    Sound(Way, Turn),
    /// Brighter or darker, on every display or only on the one in use.
    Light { up: bool, here: bool },
    /// The light behind the keys: brighter, darker, or off and back on.
    Keys(Option<bool>),
}

/// What such a key does to a volume.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Turn {
    Up,
    Down,
    UpLittle,
    DownLittle,
    Mute,
}

/// Where it is shown what a key has done.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum On {
    /// Sound is everywhere.
    All,
    /// The display that got brighter or darker.
    Display(DisplayId),
}

impl Key {
    /// The key of an action, by its name in the settings.
    pub fn of(action: &str) -> Option<Self> {
        let light = |up, here| Self::Light { up, here };
        Some(match action {
            "volume-up" => Self::Sound(Way::Out, Turn::Up),
            "volume-down" => Self::Sound(Way::Out, Turn::Down),
            "volume-up-precise" => Self::Sound(Way::Out, Turn::UpLittle),
            "volume-down-precise" => Self::Sound(Way::Out, Turn::DownLittle),
            "volume-mute" => Self::Sound(Way::Out, Turn::Mute),
            "microphone-mute" => Self::Sound(Way::In, Turn::Mute),
            "brightness-up" => light(true, false),
            "brightness-down" => light(false, false),
            "brightness-up-here" => light(true, true),
            "brightness-down-here" => light(false, true),
            "keyboard-light-up" => Self::Keys(Some(true)),
            "keyboard-light-down" => Self::Keys(Some(false)),
            "keyboard-light" => Self::Keys(None),
            _ => return None,
        })
    }

    /// Does it, and says what there is to show. Nothing without a device that it is for.
    pub fn press(self, shown: &Shown, wanted: &Wanted, cx: &mut App) -> Option<(Picture, On)> {
        match self {
            Self::Sound(way, turn) => {
                let step = f64::from(wanted.volume_step) / 100.;
                let wish = match turn {
                    Turn::Up => Wish::Step(step),
                    Turn::Down => Wish::Step(-step),
                    Turn::UpLittle => Wish::Step(LITTLE),
                    Turn::DownLittle => Wish::Step(-LITTLE),
                    Turn::Mute => Wish::Mute,
                };
                let most = f64::from(wanted.maximum) / 100.;
                let before = chimes::loudness(shown, cx);
                let device = shown.sound.update(cx, |sound, cx| sound.change(way, wish, most, cx))?;
                chimes::hear_volume(before, shown, cx);
                Some((of_sound(way, device, most, Look::of(cx).desktop.is_rtl()), On::All))
            }
            Self::Keys(up) => {
                let level = shown.machine.update(cx, |machine, cx| machine.step_keys(up, cx))?;
                Some((Picture { icon: KEYS, of: words::KEYBOARD_LIGHT, level, most: 1., name: None }, On::All))
            }
            Self::Light { up, here } => {
                let desktop = shown.desktop.read(cx);
                let display = desktop.built_in(cx)?;
                if here && desktop.in_use(cx) != Some(display) {
                    return None;
                }
                let level = shown.light.update(cx, |light, cx| light.step(up, cx))?;
                Some((
                    Picture { icon: BRIGHTNESS, of: words::BRIGHTNESS, level, most: 1., name: None },
                    On::Display(display),
                ))
            }
        }
    }
}

fn of_sound(way: Way, Device { level, name, is_one_of_many }: Device, most: f64, is_rtl: bool) -> Picture {
    // One that is muted shows nothing in its bar.
    let heard = if level.muted { 0. } else { level.volume };
    let (icon, of) = match way {
        Way::Out => (speaker(heard, is_rtl), words::VOLUME),
        Way::In => (microphone(heard), words::MICROPHONE),
    };
    let most = if way == Way::Out { most } else { 1. };
    Picture { icon, of, level: heard.min(most), most, name: is_one_of_many.then(|| name.into()) }
}

/// GNOME's icons, of which each has a third. They point to where lines go.
pub(crate) fn speaker(heard: f64, is_rtl: bool) -> Glyph {
    let (icon, [name, turned]) = match (heard * 3.).ceil() as u32 {
        0 => (Icon::VolumeX, ["audio-volume-muted-symbolic", "audio-volume-muted-rtl-symbolic"]),
        1 => (Icon::Volume, ["audio-volume-low-symbolic", "audio-volume-low-rtl-symbolic"]),
        2 => (Icon::Volume1, ["audio-volume-medium-symbolic", "audio-volume-medium-rtl-symbolic"]),
        3 => (Icon::Volume2, ["audio-volume-high-symbolic", "audio-volume-high-rtl-symbolic"]),
        _ => (Icon::Volume2, ["audio-volume-overamplified-symbolic", "audio-volume-overamplified-rtl-symbolic"]),
    };
    Glyph::symbolic(icon, if is_rtl { turned } else { name })
}

pub(crate) fn microphone(heard: f64) -> Glyph {
    match (heard * 3.).ceil() as u32 {
        0 => Glyph::symbolic(Icon::MicVocal, "microphone-sensitivity-muted-symbolic"),
        1 => Glyph::symbolic(Icon::MicVocal, "microphone-sensitivity-low-symbolic"),
        2 => Glyph::symbolic(Icon::MicVocal, "microphone-sensitivity-medium-symbolic"),
        _ => Glyph::symbolic(Icon::MicVocal, "microphone-sensitivity-high-symbolic"),
    }
}
