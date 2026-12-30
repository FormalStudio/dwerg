//! A pair of shared printers, a nearby printer and desktop files for all nine roles.
use std::{fs, path::Path};

use dwerg_services::printers::{Found, Job, JobState, Level, Printer, State, Trouble};
use dwerg_settings_app::PrintState;

pub fn printers() -> PrintState {
    let studio = Printer {
        name: "Studio".into(),
        label: "Studio Laser".into(),
        place: "Studio".into(),
        model: "Laser".into(),
        state: State::Printing,
        accepts: true,
        is_default: false,
        waiting: 2,
        troubles: vec![Trouble::LittleInk],
        levels: vec![Level { name: "Black".into(), left: 12 }],
        uri: String::new(),
    };
    let photo = Printer {
        name: "Photo".into(),
        label: "Photo Printer".into(),
        place: String::new(),
        model: String::new(),
        state: State::Stopped,
        accepts: true,
        is_default: true,
        waiting: 0,
        troubles: vec![Trouble::NoPaper],
        levels: Vec::new(),
        uri: String::new(),
    };
    let own = Job {
        id: 7,
        name: Some("Floor plan.pdf".into()),
        user: None,
        is_own: true,
        printer: studio.name.clone(),
        state: JobState::Printing,
        since: 0,
    };
    let other = Job {
        id: 8,
        name: None,
        user: None,
        is_own: false,
        printer: studio.name.clone(),
        state: JobState::Waiting,
        since: 0,
    };
    PrintState { printers: vec![studio, photo], jobs: vec![own, other] }
}

pub fn nearby() -> Vec<Found> {
    let mut found = Found::at("office.local").unwrap();
    found.name = "Office Colour".into();
    found.place = "Reception".into();
    vec![found]
}

pub fn applications(root: &Path) {
    let apps = root.join("share/applications");
    fs::create_dir_all(&apps).unwrap();
    fs::create_dir_all(root.join("autostart")).unwrap();
    for (name, types) in [
        ("Browser", "x-scheme-handler/http;x-scheme-handler/https;text/html;"),
        ("Web", "x-scheme-handler/http;x-scheme-handler/https;text/html;"),
        ("Mail", "x-scheme-handler/mailto;"),
        ("Calendar", "text/calendar;"),
        ("Music", "audio/mpeg;"),
        ("Videos", "video/mp4;"),
        ("Photos", "image/jpeg;"),
        ("Editor", "text/plain;"),
        ("Files", "inode/directory;"),
        ("Console", "\nCategories=TerminalEmulator;"),
        (
            "Zeta",
            "x-scheme-handler/mailto;text/calendar;audio/mpeg;video/mp4;image/jpeg;text/plain;inode/directory;\nCategories=TerminalEmulator;\nNoDisplay=true",
        ),
    ] {
        let file = format!("[Desktop Entry]\nType=Application\nName={name}\nExec=true\nMimeType={types}\n");
        fs::write(apps.join(format!("{name}.desktop")), &file).unwrap();
        if matches!(name, "Calendar" | "Mail") {
            let on = name == "Mail";
            fs::write(
                root.join(format!("autostart/{name}.desktop")),
                format!("{file}X-GNOME-Autostart-enabled={on}\n"),
            )
            .unwrap();
        }
    }
}
