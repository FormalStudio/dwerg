//! Desktop files, as the Desktop Entry Specification has them.

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
};

/// What the user's session says about which entries it wants and how.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Session {
    /// The languages for names, the best first, like `pt_BR` and `pt`.
    pub languages: Vec<String>,
    /// `XDG_CURRENT_DESKTOP`.
    pub desktops: Vec<String>,
    /// `PATH`.
    pub programs: Vec<PathBuf>,
}

impl Session {
    /// From the variables of the environment.
    pub fn new(variable: impl Fn(&str) -> Option<String>) -> Self {
        let list = |name| variable(name).unwrap_or_default();
        let set = |name| variable(name).filter(|value| !value.is_empty());
        let locale = set("LC_ALL").or_else(|| set("LC_MESSAGES")).or_else(|| set("LANG")).unwrap_or_default();
        Self {
            languages: languages(&locale),
            desktops: list("XDG_CURRENT_DESKTOP").split(':').filter(|name| !name.is_empty()).map(Into::into).collect(),
            programs: std::env::split_paths(&list("PATH")).collect(),
        }
    }

    fn has_program(&self, name: &str) -> bool {
        let is_file = |path: &Path| path.metadata().is_ok_and(|file| file.is_file());
        if name.contains('/') {
            is_file(Path::new(name))
        } else {
            self.programs.iter().any(|dir| is_file(&dir.join(name)))
        }
    }
}

/// `lang_COUNTRY.ENCODING@MODIFIER` in the order in which the specification looks for a translation.
fn languages(locale: &str) -> Vec<String> {
    let (locale, modifier) = locale.split_once('@').map_or((locale, None), |(locale, m)| (locale, Some(m)));
    let locale = locale.split('.').next().unwrap_or_default();
    let language = locale.split('_').next().unwrap_or_default();
    let mut found = Vec::new();
    for name in [locale, language] {
        if let Some(modifier) = modifier {
            found.push(format!("{name}@{modifier}"));
        }
        found.push(name.to_owned());
    }
    found.dedup();
    found
}

/// Something else an app can do, from its `Actions`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Action {
    /// Its name in the file.
    pub id: String,
    /// Its name for the user.
    pub name: String,
    /// What to run.
    pub exec: Vec<String>,
}

/// An installed app.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct App {
    /// The name of its desktop file without the ending, which is the `app_id` of its windows too.
    pub id: String,
    /// The desktop file.
    pub file: PathBuf,
    /// Its name.
    pub name: String,
    /// The kind of application in the user's language.
    pub generic_name: String,
    /// Words it is found by besides its name.
    pub keywords: Vec<String>,
    /// The name of its icon in the theme, or a path.
    pub icon: String,
    /// The program and its arguments.
    pub exec: Vec<String>,
    /// The folder it wants to run in.
    pub folder: Option<PathBuf>,
    /// Whether it has to run in a terminal.
    pub terminal: bool,
    /// Whether it is started and asked for things over the bus.
    pub on_bus: bool,
    /// The class of its windows, when that is not its id.
    pub class: String,
    /// Whether it can have several windows, as far as it says so.
    pub single_window: bool,
    /// Whether it is for the user to start. The others are here for their windows' names and icons.
    pub shown: bool,
    /// Whether it is a game that its launcher knows of and no desktop file. It is found by its name and in no list.
    pub game: bool,
    /// What else it can do.
    pub actions: Vec<Action>,
    /// What `XDG_CURRENT_DESKTOP` is in it, when it is a session to log into.
    pub desktops: Vec<String>,
    /// The types of files that it opens, and of addresses as `x-scheme-handler/https`.
    pub types: Vec<String>,
    /// What it is, by the names of the Desktop Menu Specification.
    pub categories: Vec<String>,
}

impl App {
    /// Whether "New Window" makes sense: it has an action for it, or starting it again does it.
    pub fn opens_windows(&self) -> bool {
        // Started again, a program on the bus only comes to the front.
        self.action(NEW_WINDOW).is_some() || !self.single_window && !self.on_bus
    }

    /// The action of this name.
    pub fn action(&self, id: &str) -> Option<&Action> {
        self.actions.iter().find(|action| action.id == id)
    }

    /// Reads the text of a desktop file. Nothing for what is no app or is not installed for good.
    pub(super) fn read(id: &str, file: &Path, text: &str, session: &Session) -> Option<Self> {
        let groups = groups(text);
        let entry = Group { keys: groups.get("Desktop Entry")?, session };
        if entry.get("Type") != Some("Application") || entry.is("Hidden") {
            return None;
        }
        let needs = entry.get("TryExec").map(unescape).filter(|program| !program.is_empty());
        if needs.is_some_and(|program| !session.has_program(&program)) {
            return None;
        }
        let name = entry.text("Name")?;
        let icon = entry.text("Icon").unwrap_or_default();
        let on_bus = entry.is("DBusActivatable");
        let command = |exec: &str| arguments(&unescape(exec), &name, &icon, file);
        let exec = entry.get("Exec").and_then(command).unwrap_or_default();
        if exec.is_empty() && !on_bus {
            return None;
        }
        let here = |key| entry.list(key).iter().any(|name| session.desktops.contains(name));
        let shown =
            !entry.is("NoDisplay") && (entry.get("OnlyShowIn").is_none() || here("OnlyShowIn")) && !here("NotShowIn");
        let actions = entry.list("Actions").into_iter().filter_map(|id| {
            let group = Group { keys: groups.get(&*format!("Desktop Action {id}"))?, session };
            let exec = group.get("Exec").and_then(command).unwrap_or_default();
            (on_bus || !exec.is_empty()).then_some(Action { name: group.text("Name")?, exec, id })
        });
        Some(Self {
            id: id.to_owned(),
            file: file.to_owned(),
            generic_name: entry.text("GenericName").unwrap_or_default(),
            keywords: entry.list("Keywords"),
            folder: entry.text("Path").filter(|path| !path.is_empty()).map(PathBuf::from),
            terminal: entry.is("Terminal"),
            class: entry.text("StartupWMClass").unwrap_or_default(),
            single_window: entry.is("SingleMainWindow") || entry.is("X-GNOME-SingleWindow"),
            shown,
            game: false,
            actions: actions.collect(),
            desktops: entry.list("DesktopNames"),
            types: entry.list("MimeType"),
            categories: entry.list("Categories"),
            exec,
            on_bus,
            icon,
            name,
        })
    }
}

/// The action that opens another window, by the name most apps give it.
pub const NEW_WINDOW: &str = "new-window";

struct Group<'a> {
    keys: &'a HashMap<&'a str, &'a str>,
    session: &'a Session,
}

impl<'a> Group<'a> {
    fn get(&self, key: &str) -> Option<&'a str> {
        self.keys.get(key).copied()
    }

    fn is(&self, key: &str) -> bool {
        self.get(key) == Some("true")
    }

    /// The value in the user's language.
    fn local(&self, key: &str) -> Option<&'a str> {
        let translated = self.session.languages.iter().find_map(|language| self.get(&format!("{key}[{language}]")));
        translated.or_else(|| self.get(key))
    }

    fn text(&self, key: &str) -> Option<String> {
        self.local(key).map(unescape)
    }

    fn list(&self, key: &str) -> Vec<String> {
        let mut items = vec![String::new()];
        let mut chars = self.local(key).unwrap_or_default().chars();
        while let (Some(c), Some(item)) = (chars.next(), items.last_mut()) {
            match c {
                ';' => items.push(String::new()),
                '\\' => match chars.next() {
                    Some(';') => item.push(';'),
                    Some(other) => item.extend(['\\', other]),
                    None => {}
                },
                c => item.push(c),
            }
        }
        items.iter().map(|item| unescape(item)).filter(|item| !item.is_empty()).collect()
    }
}

pub(crate) fn groups(text: &str) -> HashMap<&str, HashMap<&str, &str>> {
    let mut groups: HashMap<&str, HashMap<&str, &str>> = HashMap::new();
    let mut group = None;
    for line in text.lines().map(str::trim_end).filter(|line| !line.starts_with('#')) {
        if let Some(name) = line.strip_prefix('[').and_then(|line| line.strip_suffix(']')) {
            group = Some(name);
        } else if let (Some(group), Some((key, value))) = (group, line.split_once('=')) {
            groups.entry(group).or_default().insert(key.trim_end(), value.trim_start());
        }
    }
    groups
}

fn unescape(value: &str) -> String {
    let mut text = String::with_capacity(value.len());
    let mut chars = value.chars();
    while let Some(c) = chars.next() {
        match (c, if c == '\\' { chars.next() } else { None }) {
            ('\\', Some('s')) => text.push(' '),
            ('\\', Some('n')) => text.push('\n'),
            ('\\', Some('t')) => text.push('\t'),
            ('\\', Some('r')) => text.push('\r'),
            ('\\', Some('\\') | None) => text.push('\\'),
            ('\\', Some(other)) => text.extend(['\\', other]),
            (c, _) => text.push(c),
        }
    }
    text
}

/// The program and its arguments from an `Exec`, started without a file, as GLib reads them: with the quotes of a shell,
/// and with the codes also inside of quotes. Nothing when a quote is not closed.
fn arguments(exec: &str, name: &str, icon: &str, file: &Path) -> Option<Vec<String>> {
    let mut found = Vec::new();
    let mut argument: Option<String> = None;
    let mut quote = None;
    let mut chars = exec.chars().peekable();
    while let Some(c) = chars.next() {
        match (c, quote) {
            (c, None) if c.is_whitespace() => found.extend(argument.take()),
            ('"' | '\'', None) => {
                quote = Some(c);
                // One without anything in it is an argument too.
                argument.get_or_insert_default();
            }
            (c, Some(open)) if c == open => quote = None,
            ('%', _) => match chars.next() {
                Some('c') => argument.get_or_insert_default().push_str(name),
                Some('k') => argument.get_or_insert_default().push_str(&file.to_string_lossy()),
                Some('i') if !icon.is_empty() => {
                    let argument = argument.get_or_insert_default();
                    argument.push_str("--icon");
                    match quote {
                        Some(_) => argument.push(' '),
                        None => found.push(std::mem::take(argument)),
                    }
                    argument.push_str(icon);
                }
                Some('%') | None => argument.get_or_insert_default().push('%'),
                // The files and addresses it would open, and codes that are no longer in use.
                Some(_) => {}
            },
            ('\\', None) => argument.get_or_insert_default().extend(chars.next()),
            ('\\', Some('"')) => {
                let escaped = chars.next_if(|c| matches!(c, '"' | '\\' | '`' | '$' | '\n'));
                argument.get_or_insert_default().push(escaped.unwrap_or('\\'));
            }
            (c, _) => argument.get_or_insert_default().push(c),
        }
    }
    found.extend(argument);
    quote.is_none().then_some(found)
}

#[cfg(test)]
mod tests {
    use super::*;

    const EDITOR: &str = "# comment
[Desktop Entry]
Type=Application
Name=Text Editor
GenericName=Editor
GenericName[pt]=Redator
Keywords[pt]=escrever;
Name[pt]=Editor de texto
Name[pt_BR]=Editor de textos
Keywords=write;a\\;b;
Icon=org.example.Editor
Exec=editor --name %c \"a \\\\$b\" 100%% %U
DBusActivatable=true
Actions=new-window;broken;
OnlyShowIn=GNOME;

[Desktop Action new-window]
Name=New Window
Exec=editor --new-window

[Desktop Action broken]
Exec=editor
";

    fn session(locale: &str) -> Session {
        let locale = locale.to_owned();
        Session::new(move |name| match name {
            "LANG" => Some(locale.clone()),
            "XDG_CURRENT_DESKTOP" => Some("Dwerg:GNOME".into()),
            _ => None,
        })
    }

    fn read(text: &str, session: &Session) -> Option<App> {
        App::read("org.example.Editor", Path::new("/apps/org.example.Editor.desktop"), text, session)
    }

    #[test]
    fn a_session_to_log_into_says_which_desktop_it_is() {
        let text = "[Desktop Entry]\nType=Application\nName=GNOME Classic\nExec=env MODE=classic gnome-session\n\
                    DesktopNames=GNOME-Classic;GNOME;\n";
        let session = App::read("gnome-classic", Path::new("/a"), text, &Session::default()).unwrap();
        assert_eq!(session.desktops, ["GNOME-Classic", "GNOME"]);
        assert_eq!(session.exec, ["env", "MODE=classic", "gnome-session"]);
    }

    #[test]
    fn an_app_is_read_with_its_actions_and_its_command() {
        let app = read(EDITOR, &session("en_US.UTF-8")).unwrap();
        assert_eq!((app.name.as_str(), app.shown, app.on_bus), ("Text Editor", true, true));
        assert_eq!(app.generic_name, "Editor");
        let local = read(EDITOR, &session("pt_BR.UTF-8")).unwrap();
        assert_eq!(local.generic_name, "Redator");
        assert_eq!(local.keywords, ["escrever"]);
        assert_eq!(app.keywords, ["write", "a;b"]);
        assert_eq!(app.exec, ["editor", "--name", "Text Editor", "a $b", "100%"]);
        // One without a name cannot be shown.
        assert_eq!(app.actions.iter().map(|action| &*action.id).collect::<Vec<_>>(), ["new-window"]);
        assert!(app.opens_windows());
    }

    #[test]
    fn names_are_in_the_users_language_and_the_nearest_to_it() {
        for (locale, name) in
            [("pt_BR.UTF-8", "Editor de textos"), ("pt_PT@euro", "Editor de texto"), ("nl_NL.UTF-8", "Text Editor")]
        {
            assert_eq!(read(EDITOR, &session(locale)).unwrap().name, name, "{locale}");
        }
    }

    #[test]
    fn what_is_not_for_here_is_known_but_not_shown_and_what_is_gone_is_not_there() {
        let session = session("C");
        let with = |line: &str| read(&EDITOR.replace("OnlyShowIn=GNOME;", line), &session);
        for line in ["OnlyShowIn=KDE;", "NotShowIn=GNOME;", "NoDisplay=true"] {
            assert!(!with(line).unwrap().shown, "{line}");
        }
        for line in ["Hidden=true", "TryExec=/there/is/no/such/program", "Type=Link"] {
            assert_eq!(with(line), None, "{line}");
        }
        assert!(with("TryExec=").is_some(), "it needs nothing");
    }

    #[test]
    fn a_command_is_read_as_glib_reads_it() {
        let of = |exec| arguments(exec, "My App", "icon", Path::new("/a.desktop"));
        assert_eq!(of("run \"a"), None);
        for (exec, arguments) in [
            ("run \"\" %f %i --file=%k %U", ["run", "", "--icon", "icon", "--file=/a.desktop"].as_slice()),
            ("sh -c \"date +%%F\"", &["sh", "-c", "date +%F"]),
            ("viewer \"%U\"", &["viewer", ""]),
            ("viewer --open=%u", &["viewer", "--open="]),
            ("sh -c 'echo \"hi\"  there \\n'", &["sh", "-c", "echo \"hi\"  there \\n"]),
            ("run a\\ b \"\\$x \\n\" 100%", &["run", "a b", "$x \\n", "100%"]),
            ("run --name=\"%c\" %c", &["run", "--name=My App", "My App"]),
        ] {
            assert_eq!(of(exec).unwrap(), arguments, "{exec}");
        }
    }
}
