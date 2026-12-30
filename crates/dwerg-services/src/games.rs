//! The games that Steam and Heroic have installed, from the files these keep of them. Each becomes an app that its
//! launcher starts, with its own picture, also when it has no desktop file.

use std::{
    collections::HashSet,
    fs,
    path::{Path, PathBuf},
};

use serde_json::Value;
use url::Url;

use crate::apps::{App, data_folders};

const STEAM_FLATPAK: &str = "com.valvesoftware.Steam";
const HEROIC_FLATPAK: &str = "com.heroicgameslauncher.hgl";
const STEAM_URL: &str = "steam://rungameid/";

/// The bit of `StateFlags` that says that all files of a game are there.
const INSTALLED: u64 = 4;
/// What Steam has a manifest of and nobody plays.
const TOOLS: [&str; 3] = ["Proton ", "Steam Linux Runtime", "Steamworks Common Redistributables"];

/// Where the launchers keep their files.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Places {
    /// The folders of Steam, each with whether it is that of the Flatpak.
    steam: Vec<(PathBuf, bool)>,
    heroic: Vec<PathBuf>,
    /// The icon themes, in which Steam puts the icon of a game that has a desktop file.
    icons: Vec<PathBuf>,
}

impl Places {
    /// Those of the environment.
    pub fn new(variable: impl Fn(&str) -> Option<String>) -> Self {
        let set = |name| variable(name).map(PathBuf::from).filter(|folder| folder.is_absolute());
        let icons = data_folders("icons/hicolor", &variable);
        let Some(home) = set("HOME") else { return Self { icons, ..Self::default() } };
        let data = set("XDG_DATA_HOME").unwrap_or_else(|| home.join(".local/share"));
        let config = set("XDG_CONFIG_HOME").unwrap_or_else(|| home.join(".config"));
        let flatpak = |app: &str| home.join(".var/app").join(app);
        Self {
            steam: vec![
                (data.join("Steam"), false),
                (home.join(".local/share/Steam"), false),
                (home.join(".steam/steam"), false),
                (flatpak(STEAM_FLATPAK).join(".local/share/Steam"), true),
            ],
            heroic: vec![
                config.join("heroic"),
                home.join(".config/heroic"),
                flatpak(HEROIC_FLATPAK).join("config/heroic"),
            ],
            icons,
        }
    }
}

/// All installed games, each once. This reads many files, so it belongs on a thread that may wait.
pub fn read(places: &Places) -> Vec<App> {
    let (mut games, mut seen) = (Vec::new(), HashSet::new());
    for (root, is_flatpak) in &places.steam {
        steam(root, *is_flatpak, &places.icons, &mut games);
    }
    places.heroic.iter().for_each(|root| heroic(root, &mut games));
    games.retain(|game| seen.insert(game.id.clone()));
    games
}

/// The id of the game that a command starts, whoever wrote it.
pub(crate) fn started_by(command: &[String]) -> Option<String> {
    command.iter().find_map(|word| {
        if let Some(number) = word.strip_prefix(STEAM_URL) {
            return Some(steam_id(number));
        }
        let url = Url::parse(word).ok().filter(|url| url.scheme() == "heroic" && url.host_str() == Some("launch"))?;
        let named = url.query_pairs().find(|(key, _)| key == "appName").map(|(_, name)| name.into_owned());
        // The form without a query was the first one, with the store before the name or without it.
        let last = || url.path_segments()?.rfind(|part| !part.is_empty()).map(ToOwned::to_owned);
        named.or_else(last).map(|name| heroic_id(&name))
    })
}

/// The class that its windows have, which Proton takes from the number too.
fn steam_id(number: &str) -> String {
    format!("steam_app_{number}")
}

fn heroic_id(name: &str) -> String {
    format!("heroic_{name}")
}

fn game(id: String, name: &str, icon: String, command: &[&str]) -> App {
    App {
        class: id.clone(),
        id,
        name: name.to_owned(),
        icon,
        exec: command.iter().map(|word| (*word).to_owned()).collect(),
        single_window: true,
        game: true,
        ..App::default()
    }
}

fn text(file: &Path) -> String {
    fs::read(file).map(|bytes| String::from_utf8_lossy(&bytes).into_owned()).unwrap_or_default()
}

fn steam(root: &Path, is_flatpak: bool, icons: &[PathBuf], games: &mut Vec<App>) {
    let said = pairs(&text(&root.join("steamapps/libraryfolders.vdf")));
    let others =
        said.iter().filter_map(|(path, value)| match path.iter().map(String::as_str).collect::<Vec<_>>()[..] {
            ["libraryfolders", _, "path"] => Some(PathBuf::from(value)),
            // Until 2021 the folder was the value itself.
            ["libraryfolders", number] if number.bytes().all(|b| b.is_ascii_digit()) => Some(PathBuf::from(value)),
            _ => None,
        });
    for library in [root.to_owned()].into_iter().chain(others) {
        let files = fs::read_dir(library.join("steamapps")).into_iter().flatten().flatten();
        let is_manifest = |name: &str| name.starts_with("appmanifest_") && name.ends_with(".acf");
        for file in files.filter(|file| file.file_name().to_str().is_some_and(is_manifest)) {
            let said = pairs(&text(&file.path()));
            let get = |key: &str| {
                let of = said.iter().find(|(path, _)| path.len() == 2 && path[0] == "appstate" && path[1] == key);
                of.map_or("", |(_, value)| value)
            };
            let (number, name) = (get("appid"), get("name"));
            let is_there = get("stateflags").parse::<u64>().is_ok_and(|flags| flags & INSTALLED != 0);
            let is_tool = TOOLS.iter().any(|tool| name.starts_with(tool));
            if !is_there || is_tool || name.is_empty() || number.parse::<u64>().is_err() {
                continue;
            }
            let url = format!("{STEAM_URL}{number}");
            let command: &[&str] = if is_flatpak { &["flatpak", "run", STEAM_FLATPAK, &url] } else { &["steam", &url] };
            games.push(game(steam_id(number), name, steam_picture(root, number, icons), command));
        }
    }
}

/// The name of the icon that Steam made for a desktop file, or else the picture of the game in Steam's own library.
fn steam_picture(root: &Path, number: &str, icons: &[PathBuf]) -> String {
    let icon = format!("steam_icon_{number}");
    let sizes = icons.iter().flat_map(|theme| fs::read_dir(theme).into_iter().flatten().flatten());
    if sizes.map(|size| size.path().join("apps").join(format!("{icon}.png"))).any(|file| file.is_file()) {
        return icon;
    }
    let cache = root.join("appcache/librarycache");
    let own = cache.join(number);
    // Some of its files are in folders below, each called after what is in it.
    let below =
        fs::read_dir(&own).into_iter().flatten().flatten().map(|entry| entry.path()).filter(|path| path.is_dir());
    let folders: Vec<_> = [own.clone()].into_iter().chain(below).collect();
    let names = ["library_600x900.jpg", "library_capsule.jpg", "header.jpg", "library_header.jpg"];
    let new = names.iter().flat_map(|name| folders.iter().map(move |folder| folder.join(name)));
    let old = ["library_600x900", "header", "icon"].map(|name| cache.join(format!("{number}_{name}.jpg")));
    let found = new.chain(old).find(|file| file.is_file());
    found.map(|file| file.to_string_lossy().into_owned()).unwrap_or_default()
}

/// All values of a file in Valve's format, each with the names of the blocks it is in and its own, in small letters. Of a
/// file that was cut off, what comes before that.
fn pairs(text: &str) -> Vec<(Vec<String>, String)> {
    let (mut found, mut path, mut key) = (Vec::new(), Vec::new(), None::<String>);
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        let word = match c {
            '{' => {
                path.push(key.take().unwrap_or_default().to_lowercase());
                continue;
            }
            '}' => {
                path.pop();
                key = None;
                continue;
            }
            '"' => {
                let mut word = String::new();
                while let Some(c) = chars.next().filter(|c| *c != '"') {
                    word.extend(if c == '\\' { chars.next() } else { Some(c) });
                }
                word
            }
            '/' if chars.peek() == Some(&'/') => {
                chars.by_ref().find(|c| *c == '\n');
                continue;
            }
            _ => continue,
        };
        match key.take() {
            Some(key) => found.push(([&path[..], &[key.to_lowercase()]].concat(), word)),
            None => key = Some(word),
        }
    }
    found
}

fn heroic(root: &Path, games: &mut Vec<App>) {
    let read = |file: &str| serde_json::from_str::<Value>(&text(&root.join(file))).unwrap_or_default();
    let get = |of: &Value, key: &str| of.get(key).and_then(Value::as_str).map(ToOwned::to_owned);
    let is = |of: &Value, key: &str| of.get(key).and_then(Value::as_bool).unwrap_or(false);
    let list = |of: &Value, key: &str| of.get(key).and_then(Value::as_array).cloned().unwrap_or_default();

    let epic = read("legendaryConfig/legendary/installed.json");
    let epic = epic.as_object().into_iter().flatten().filter(|(_, of)| !is(of, "is_dlc"));
    let mut found: Vec<_> =
        epic.filter_map(|(name, of)| Some(("legendary", name.clone(), get(of, "title")?))).collect();

    // What is installed of GOG has no title there.
    let library = list(&read("store_cache/gog_library.json"), "games");
    let title = |name: &str| library.iter().find(|of| get(of, "app_name").as_deref() == Some(name));
    let gog = list(&read("gog_store/installed.json"), "installed");
    found.extend(gog.iter().filter(|of| !is(of, "is_dlc")).filter_map(|of| {
        let name = get(of, "appName")?;
        let title = get(title(&name)?, "title")?;
        Some(("gog", name, title))
    }));

    let own = list(&read("sideload_apps/library.json"), "games");
    let own = own.iter().filter(|of| is(of, "is_installed"));
    found.extend(own.filter_map(|of| Some(("sideload", get(of, "app_name")?, get(of, "title")?))));

    for (store, name, title) in found.iter().filter(|(_, name, title)| !name.contains('/') && !title.is_empty()) {
        let Ok(url) = Url::parse_with_params("heroic://launch", [("appName", &**name), ("runner", *store)]) else {
            continue;
        };
        let pictures = ["jpg", "png", "webp"].map(|kind| root.join("icons").join(format!("{name}.{kind}")));
        let picture = pictures.iter().find(|file| file.is_file()).map(|file| file.to_string_lossy().into_owned());
        // It has no place of its own that is the same for a package, an AppImage and a Flatpak, but its addresses are known.
        games.push(game(heroic_id(name), title, picture.unwrap_or_default(), &["gio", "open", url.as_str()]));
    }
}
