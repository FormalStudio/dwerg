//! Which app a process belongs to, by the systemd unit that it runs in. That is named after the app that it was started for,
//! by us as by other launchers and by Flatpak, and whoever speaks on the bus for the app is in it as well.

use std::path::Path;

/// The id of the app of a process, if it was started as one.
pub fn app_of(process: u32) -> Option<String> {
    let folder = Path::new("/proc").join(process.to_string());
    let read = |name| std::fs::read_to_string(folder.join(name)).ok();
    if has_terminal(&read("stat")?)? {
        return None;
    }
    let groups = read("cgroup")?;
    app_id(groups.lines().find_map(|line| line.strip_prefix("0::"))?)
}

/// Whether it runs in a terminal. That is in the unit of the terminal, which is another app.
fn has_terminal(stat: &str) -> Option<bool> {
    // The name of the program is in brackets, and can have spaces and brackets of its own.
    let (_, after) = stat.rsplit_once(')')?;
    Some(after.split_ascii_whitespace().nth(4)? != "0")
}

/// `app[-launcher]-id[@random].service` or `app[-launcher]-id-random.scope`, in which a dash of the id itself is escaped.
fn app_id(path: &str) -> Option<String> {
    path.rsplit('/').find_map(|unit| {
        let name = unit.strip_prefix("app-")?;
        let name = match name.strip_suffix(".service") {
            Some(name) => name.split_once('@').map_or(name, |(name, _)| name),
            None => name.strip_suffix(".scope")?.rsplit_once('-')?.0,
        };
        unescape(name.rsplit('-').next()?)
    })
}

fn unescape(name: &str) -> Option<String> {
    let mut parts = name.split("\\x");
    let mut bytes = parts.next()?.as_bytes().to_vec();
    for part in parts {
        let (code, rest) = part.split_at_checked(2)?;
        bytes.push(u8::from_str_radix(code, 16).ok()?);
        bytes.extend(rest.bytes());
    }
    String::from_utf8(bytes).ok().filter(|name| !name.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_unit_has_the_id_of_its_app() {
        let session = "/user.slice/user-1000.slice/user@1000.service";
        let of = |unit: &str| app_id(&format!("{session}/app.slice/{unit}"));
        let is = |unit, id: &str| assert_eq!(of(unit).as_deref(), Some(id), "{unit}");
        is("app-dwerg-org.example.Note\\x2dPad@00af.service", "org.example.Note-Pad");
        is("app-firefox@autostart.service", "firefox");
        is("app-gnome-org.gnome.Music-4711.scope", "org.gnome.Music");
        is("app-flatpak-com.spotify.Client-99.scope", "com.spotify.Client");
        is("app-gnome-mpv-12.scope/part.scope", "mpv");
        for unit in ["mpd.service", "run-r1.scope", "app-mpv.scope", "app-a\\x2.service", "app-a\\xff@1.service", ""] {
            assert_eq!(of(unit), None, "{unit}");
        }
        assert_eq!(app_id("/user.slice/session-2.scope"), None);
    }

    #[test]
    fn what_runs_in_a_terminal_is_not_the_terminal() {
        assert_eq!(has_terminal("70 (a) b) c) S 1 70 70 0 -1 4194560"), Some(false));
        assert_eq!(has_terminal("70 (cmus) S 1 70 70 34817 70 4194304"), Some(true));
        assert_eq!(has_terminal("70 (cut"), None);
    }
}
