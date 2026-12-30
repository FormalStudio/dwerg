//! The built-in backlight is set through logind. External monitors use [DDC/CI](ddc).

pub mod ambient;
pub mod ddc;

use std::{
    fs, io,
    path::{Path, PathBuf},
};

use zbus::zvariant::ObjectPath;

use crate::bus;

/// Where the kernel lists them.
pub const LIGHTS: &str = "/sys/class/backlight";

/// Steps from dark to bright, as many as GNOME has.
const STEPS: u32 = 20;

/// One light.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Backlight {
    folder: PathBuf,
    name: String,
    /// The darkest that is not dark altogether.
    least: u32,
    most: u32,
    /// Its steps are of light, of which people see half as much where there is a fifth.
    is_of_light: bool,
}

impl Backlight {
    /// The light of the built-in display among those in a folder like [`LIGHTS`], if there is one.
    pub fn find(lights: &Path) -> Option<Self> {
        let all = fs::read_dir(lights).ok()?.flatten().filter_map(|entry| Self::read(entry.path()));
        all.min_by_key(|(light, rank)| (*rank, light.name.clone())).map(|(light, _)| light)
    }

    /// A light with how far from the best choice it is. The kernel can list the same one two or three times, and says which
    /// to prefer: the firmware's, then the platform's, then the graphics driver's (`Documentation/ABI/stable/sysfs-class-backlight`).
    fn read(folder: PathBuf) -> Option<(Self, u8)> {
        let name = folder.file_name()?.to_str()?.to_owned();
        let most = number(&folder.join("max_brightness")).ok().filter(|most| *most > 0)?;
        let kind = fs::read_to_string(folder.join("type")).unwrap_or_default();
        let is_raw = kind.trim() == "raw";
        // With two graphics cards both can have one, and only that of the card with the display does anything.
        let is_off =
            fs::read_to_string(folder.join("device/enabled")).is_ok_and(|enabled| enabled.trim() == "disabled");
        let kind = match kind.trim() {
            "firmware" => 0,
            "platform" => 1,
            _ => 2,
        };
        // A driver with fine steps means it with 0, and the display can not be seen then.
        let least = u32::from(is_raw && most > 99);
        // The kernel says "non-linear" of one that has done it already, and most drivers do not know what they have.
        let scale = fs::read_to_string(folder.join("scale"));
        let is_of_light = most > 99 && scale.is_ok_and(|scale| scale.trim() != "non-linear");
        Some((Self { folder, name, least, most, is_of_light }, kind + 3 * u8::from(is_off)))
    }

    /// The name the kernel has for it.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// How bright it is, in the light's own steps.
    pub fn now(&self) -> io::Result<u32> {
        number(&self.folder.join("brightness"))
    }

    /// The same between 0 for the darkest and 1.
    pub fn share(&self, at: u32) -> f64 {
        let light = f64::from(at.saturating_sub(self.least)) / f64::from((self.most - self.least).max(1));
        if self.is_of_light { seen(light.min(1.)) } else { light }
    }

    /// The step for a share, the other way round from [`Self::share`].
    pub fn at(&self, share: f64) -> u32 {
        let share = share.clamp(0., 1.);
        let light = if self.is_of_light { light(share) } else { share };
        self.least + (light * f64::from(self.most - self.least)).round() as u32
    }

    /// Where a press of a key takes it from there.
    pub fn step(&self, from: u32, up: bool) -> u32 {
        if self.is_of_light {
            let step = 1. / f64::from(STEPS);
            let to = self.at(self.share(from) + if up { step } else { -step });
            // In the dark a step can be less than one of the light's own.
            let to = if up { to.max(from.saturating_add(1)) } else { to.min(from.saturating_sub(1)) };
            return to.clamp(self.least, self.most);
        }
        let step = ((self.most - self.least) as f32 / STEPS as f32).round().max(1.) as u32;
        let to = if up { from.saturating_add(step) } else { from.saturating_sub(step) };
        to.clamp(self.least, self.most)
    }

    /// Has logind make it this bright.
    pub async fn set(&self, to: u32) -> zbus::Result<()> {
        // The session that the caller is in, or else the one the user looks at.
        let session = ObjectPath::try_from("/org/freedesktop/login1/session/auto")?;
        let (name, interface) = ("org.freedesktop.login1", "org.freedesktop.login1.Session");
        let bus = bus::system().await?;
        bus.call_method(Some(name), session, Some(interface), "SetBrightness", &("backlight", &*self.name, to)).await?;
        Ok(())
    }
}

/// How bright people see this part of the most light: the lightness of CIE 1976.
fn seen(light: f64) -> f64 {
    if light > 216. / 24_389. { (116. * light.cbrt() - 16.) / 100. } else { light * 24_389. / 2700. }
}

/// The other way round.
fn light(seen: f64) -> f64 {
    if seen > 0.08 { ((100. * seen + 16.) / 116.).powi(3) } else { seen * 2700. / 24_389. }
}

fn number(file: &Path) -> io::Result<u32> {
    let text = fs::read_to_string(file)?;
    text.trim().parse().map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))
}

#[cfg(test)]
mod tests {
    use super::{Backlight, Path, fs, io};

    fn light(all: &Path, name: &str, files: &[(&str, &str)]) {
        let folder = all.join(name);
        fs::create_dir_all(folder.join("device")).unwrap();
        for (file, text) in files {
            fs::write(folder.join(file), format!("{text}\n")).unwrap();
        }
    }

    #[test]
    fn the_light_that_the_kernel_recommends_is_the_one() {
        let all = tempfile::tempdir().unwrap();
        assert_eq!(Backlight::find(all.path()), None);
        assert_eq!(Backlight::find(&all.path().join("nowhere")), None);
        light(all.path(), "broken", &[("type", "firmware")]);
        assert_eq!(Backlight::find(all.path()), None);
        let find = || Backlight::find(all.path()).unwrap().name;
        light(all.path(), "a_raw", &[("type", "raw"), ("max_brightness", "400"), ("device/enabled", "disabled")]);
        assert_eq!(find(), "a_raw");
        light(all.path(), "b_raw", &[("type", "raw"), ("max_brightness", "400"), ("device/enabled", "enabled")]);
        assert_eq!(find(), "b_raw");
        light(all.path(), "c_platform", &[("type", "platform"), ("max_brightness", "10")]);
        assert_eq!(find(), "c_platform");
        light(all.path(), "d_firmware", &[("type", "firmware"), ("max_brightness", "10")]);
        assert_eq!(find(), "d_firmware");
    }

    #[test]
    fn a_press_is_a_twentieth_and_never_turns_the_display_off() {
        let all = tempfile::tempdir().unwrap();
        light(all.path(), "fine", &[("type", "raw"), ("max_brightness", "401"), ("brightness", "101")]);
        let fine = Backlight::find(all.path()).unwrap();
        assert_eq!((fine.now().unwrap(), fine.share(101)), (101, 0.25));
        assert_eq!((fine.step(101, true), fine.step(101, false)), (121, 81));
        assert_eq!((fine.step(395, true), fine.step(8, false)), (401, 1));
        assert_eq!((fine.share(401), fine.share(1), fine.share(0)), (1., 0., 0.));
        assert_eq!((fine.at(1.), fine.at(0.25), fine.at(0.), fine.at(-1.)), (401, 101, 1, 1));
    }

    #[test]
    fn steps_of_light_are_taken_as_people_see_them() {
        let all = tempfile::tempdir().unwrap();
        light(all.path(), "nits", &[("type", "raw"), ("max_brightness", "600"), ("scale", "linear")]);
        let nits = Backlight::find(all.path()).unwrap();
        assert_eq!((nits.at(0.), nits.at(0.5), nits.at(1.)), (1, 111, 600));
        assert_eq!((nits.share(1), nits.share(600)), (0., 1.));
        for step in 1..=600 {
            assert_eq!(nits.at(nits.share(step)), step);
        }
        let next = |at: &u32| (*at > 1).then(|| nits.step(*at, false));
        let down: Vec<_> = std::iter::successors(Some(600), next).collect();
        assert!((21..=23).contains(&down.len()), "{down:?}");
        let mut up = 1;
        while up < 600 {
            let next = nits.step(up, true);
            assert!(next > up && nits.share(next) - nits.share(up) < 0.08, "{up} to {next}");
            up = next;
        }
        light(all.path(), "nits", &[("scale", "non-linear")]);
        assert_eq!(Backlight::find(all.path()).unwrap().at(0.5), 301);
    }

    #[test]
    fn a_light_with_few_steps_takes_them_one_by_one() {
        let all = tempfile::tempdir().unwrap();
        light(all.path(), "coarse", &[("type", "raw"), ("max_brightness", "7"), ("brightness", "bright")]);
        let coarse = Backlight::find(all.path()).unwrap();
        assert_eq!((coarse.step(3, true), coarse.step(3, false), coarse.step(0, false)), (4, 2, 0));
        assert_eq!(coarse.now().unwrap_err().kind(), io::ErrorKind::InvalidData);
    }
}
