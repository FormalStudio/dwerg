//! The real shell at a time that stands still, for pictures: `stage <settings file> <the clock's text> <status
//! icon>...`. Without a text the clock goes. `speakers=40`, `headphones=40` and `microphone=40` are devices of that
//! volume, with a minus muted, `light=<folder>` is where the light of the built-in display is, and with `osd=60` what a
//! key has done is shown for so many seconds. `ends=5` is after how many the question before the end of the session goes on
//! by itself, or never with `ends=still`. With `reads=60` the button ignores presses for 60 seconds.
//! `scans=1` repeats the Wi-Fi scan every second while the menu is open.
//! `players=goes` follows the players of the session, and with `players=still`
//! the time of what they play stands still too, and the bars of the sound with it, at `bars=0,0.5,1,1,0.5,0`.
//! With `app=playing` or `app=paused` an app has a stream to the first device.
//! `cider=10767` is where Cider listens. With `tray=goes` the bar has the icons of the apps on the session's bus. With
//! `sound=goes` the devices are PipeWire's, and with `location=goes` GeoClue on the system's bus is asked, and UDisks with
//! `drives=goes`. With `background=goes` the portal on the session's bus says which apps have no window. `displays=<folder>` is where the kernel lists them. With `machine=<file>` it follows the services of the
//! system bus, and that file is where the switches of its radios are. With `focus-bar` among the icons the bar has the
//! keyboard, and with `focus-dash` the dash once the overview is open. It has been up for a day, as a shell of a test is
//! not and that of a user is. With `STAGE_POLKIT_HELPER` and `STAGE_SYSTEM_BUS` polkit asks through it, and with
//! `STAGE_SESSION_BUS` it takes notifications from there. `STAGE_NOW` is the time for everything but the clock's text,
//! and it is `STAGE_LATER` minutes later when the surface `later` is asked for,
//! `STAGE_BANNER` how many milliseconds a banner stays, and `STAGE_AWAY` after how many a game counts as over. All that
//! moves in the shell goes by the seconds in the file `STAGE_TIME` as soon as that is there.
//! `STAGE_CHIMES` is a folder with the program `player` for the desktop's own sounds, and with their themes in `sounds`.
//! With `STAGE_COVER` the cover is that movie, and each step of the clock brings six heights of the bars to the socket
//! beside its file, with the extension `.beat`. `STAGE_ANSWERS` is after how many milliseconds the search no longer waits
//! for an app.

#[path = "stage/dialogs.rs"]
mod questions;

use std::{
    cell::RefCell,
    path::PathBuf,
    sync::Arc,
    time::{Duration, Instant},
};

use dwerg_services::{
    agents::polkit::Places,
    audio::{AudioState, Command, Defaults, Event, Link, LinkState, Node, Visual},
    chimes::Player,
    machine as services,
    media::{Channels, film::Film, spectrum::BANDS},
};
use dwerg_settings::{Origin, Settings};
use dwerg_shell::{
    Shell,
    background::Background,
    chimes::Chimes,
    dialogs,
    light::Light,
    machine::Machine,
    model::{Desktop, Overview},
    nearby::Nearby,
    notifications::{Notifications, Times},
    now_playing::NowPlaying,
    osd,
    panel::{Clock, Drives, Shown, Status, Tray},
    privacy::Privacy,
    sound::Sound,
};
use dwerg_ui::gpui::{App, AppContext, Entity, SharedString, Task};
use nd_adwaita::Glyph;
use nd_gpui::gpui_platform;
use nd_icons::Icon;

/// A private, already connected pair of buds. Nothing here opens the real Bluetooth service.
#[allow(clippy::expect_used, reason = "a missing command record must fail this test fixture")]
fn headphones(log: PathBuf, cx: &mut App) -> Entity<Machine> {
    use dwerg_services::{
        headphones::{Headset, Level, Noise},
        machine::{
            Ask, Told,
            bluetooth::{Bluetooth, Device, DeviceState},
        },
    };

    dwerg_shell::headphone_pictures(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../packaging/earbuds"));
    let path = "/stage/buds".to_owned();
    let moment = std::env::var("STAGE_MOMENT").ok();
    let device = Device {
        path: path.clone(),
        alias: std::env::var("STAGE_NAME")
            .unwrap_or_else(|_| if moment.is_some() { "AirPods Pro" } else { "AirPods Pro 3" }.into()),
        icon: "audio-headset".into(),
        paired: true,
        trusted: true,
        connected: true,
        state: DeviceState::Connected,
        ..Device::default()
    };
    let bluetooth = Bluetooth { is_on: true, exists: true, devices: vec![device], ..Bluetooth::default() };
    let set = Headset {
        path,
        model: "airpods_pro_3".into(),
        advanced: Default::default(),
        left: Some(Level { percent: 84, charging: false }),
        right: Some(Level { percent: 16, charging: false }),
        case: Some(Level { percent: 64, charging: true }),
        single: None,
        pending: None,
        mode: Some(Noise::Adaptive),
        modes: vec![Noise::Transparency, Noise::Adaptive, Noise::Cancelling],
        worn: Some(std::env::var_os("STAGE_BUDS_OUT").is_none()),
        control_held: false,
        unanswered: false,
    };
    cx.new(|cx| {
        let demo = set.clone();
        let radio = bluetooth.clone();
        let trigger = log.with_extension("show");
        let fail = moment.as_deref() == Some("failed");
        let mut machine = Machine::new(move |ask, cx| {
            let change = match ask {
                Ask::Device(device, true) if device.path == demo.path => {
                    std::fs::write(&log, "connect").expect("record the connection");
                    if fail {
                        return Task::ready(Err(services::network::Failure::Other));
                    }
                    let finish = log.with_extension("finish");
                    let done = radio.clone();
                    return cx.spawn(async move |_, cx| {
                        while !finish.exists() {
                            cx.background_executor().timer(Duration::from_millis(20)).await;
                        }
                        Ok(Some(Told::Bluetooth(done)))
                    });
                }
                Ask::Noise(path, mode) if path == demo.path => {
                    std::fs::write(&log, format!("{mode:?}")).expect("record the mode");
                    Some(Told::Headphones(vec![Headset { mode: Some(mode), ..demo.clone() }]))
                }
                Ask::Device(device, false) if device.path == demo.path => {
                    std::fs::write(&log, "disconnect").expect("record the disconnection");
                    let mut radio = radio.clone();
                    radio.devices[0].connected = false;
                    radio.devices[0].state = DeviceState::Disconnected;
                    Some(Told::Bluetooth(radio))
                }
                _ => None,
            };
            Task::ready(Ok(change))
        });
        if let Some(state) = moment {
            let mut off = bluetooth.clone();
            off.devices[0].connected = false;
            off.devices[0].state = DeviceState::Disconnected;
            machine.hear(Told::Bluetooth(off), cx);
            cx.spawn(async move |machine, cx| {
                while !trigger.exists() {
                    cx.background_executor().timer(Duration::from_millis(20)).await;
                }
                machine
                    .update(cx, |machine: &mut Machine, cx| {
                        let mut radio = bluetooth;
                        let full = std::env::var_os("STAGE_FULL").is_some();
                        let charge =
                            move |percent| Some(Level { percent: if full { 100 } else { percent }, charging: false });
                        let mut buds = Headset { left: charge(82), right: charge(79), case: charge(64), ..set };
                        match state.as_str() {
                            "connected" | "motion" => {}
                            "late" => {
                                buds = Headset { path: buds.path, ..Default::default() };
                            }
                            "closed" => buds.case = None,
                            "single" => {
                                radio.devices[0].alias = "CMF Headphone Pro".into();
                                buds = Headset {
                                    model: "b175_black".into(),
                                    single: charge(76),
                                    path: buds.path,
                                    ..Default::default()
                                };
                            }
                            "low" => {
                                radio.devices[0].alias = "CMF Buds Pro 2".into();
                                buds.model = "b172_orange".into();
                                buds.case = charge(30);
                            }
                            _ => {
                                buds.left = charge(80);
                                buds.right = charge(80);
                                buds.case = charge(60);
                                let event = dwerg_services::headphones::Nearby::opened(buds, 1, Some(state == "busy"));
                                machine.hear(Told::Nearby(vec![event]), cx);
                                return;
                            }
                        }
                        machine.hear(Told::Headphones(vec![buds.clone()]), cx);
                        machine.hear(Told::Bluetooth(radio), cx);
                        if state == "late" {
                            cx.spawn(async move |machine, cx| {
                                while !trigger.with_extension("battery").exists() {
                                    cx.background_executor().timer(Duration::from_millis(20)).await;
                                }
                                machine
                                    .update(cx, |machine, cx| {
                                        buds.single = charge(76);
                                        machine.hear(Told::Headphones(vec![buds]), cx);
                                    })
                                    .ok();
                            })
                            .detach();
                        } else if state == "low" {
                            cx.spawn(async move |machine, cx| {
                                cx.background_executor().timer(Duration::from_millis(100)).await;
                                machine
                                    .update(cx, |machine, cx| {
                                        buds.left = charge(9);
                                        buds.right = charge(12);
                                        machine.hear(Told::Headphones(vec![buds]), cx);
                                    })
                                    .ok();
                            })
                            .detach();
                        }
                    })
                    .ok();
            })
            .detach();
        } else {
            machine.hear(Told::Bluetooth(bluetooth), cx);
            machine.hear(Told::Headphones(vec![set]), cx);
        }
        machine
    })
}

/// The number of the app that is heard.
const APP: u32 = 90;

/// A device by its name and volume, with the number of its place.
fn device(id: usize, name: &str, volume: &str) -> Node {
    let class = if name == "microphone" { "Audio/Source" } else { "Audio/Sink" };
    let title = name[..1].to_uppercase() + &name[1..];
    let props = [("node.name", name), ("media.class", class), ("node.description", &title)];
    let mut node = Node::from_props(id as u32, props.map(|(key, value)| (key.into(), value.into())).into());
    let share = volume.trim_start_matches('-').parse::<f64>().unwrap_or_default() / 100.;
    let volumes = vec![Visual::from_f64(share); 2];
    node.audio = Some(AudioState { channels: vec![0, 1], volumes, muted: volume.starts_with('-') });
    node
}

/// Devices that do what they are told at once. The first one of each kind is in use.
fn sound(devices: Vec<Node>, app: Option<LinkState>, cx: &mut App) -> Entity<Sound> {
    let first = |sink| devices.iter().find(|node| node.node_type.sink == sink).map(|node| node.name.clone());
    let defaults = Defaults {
        sink: first(true).unwrap_or_default(),
        source: first(false).unwrap_or_default(),
        ..Defaults::default()
    };
    let there = RefCell::new(devices.clone());
    let sound = cx.new(|_| {
        Sound::new(move |command, cx| {
            let mut there = there.borrow_mut();
            let (Command::SetVolumes { node: of, .. } | Command::SetMuted { node: of, .. }) = command else { return };
            let Some(node) = there.iter_mut().find(|node| node.id == of) else { return };
            match (&mut node.audio, command) {
                (Some(audio), Command::SetVolumes { volumes, .. }) => audio.volumes = volumes,
                (Some(audio), Command::SetMuted { muted, .. }) => audio.muted = muted,
                _ => {}
            }
            let event = Event::Node(node.clone());
            cx.spawn(async move |sound, cx| sound.update(cx, |sound, cx| sound.hear(event, cx))).detach();
        })
    });
    sound.update(cx, |sound, cx| {
        devices.into_iter().for_each(|node| sound.hear(Event::Node(node), cx));
        sound.hear(Event::Defaults(defaults), cx);
        let Some(state) = app else { return };
        let props = [("media.class", "Stream/Output/Audio"), ("application.name", "Music")];
        let app = Node::from_props(APP, props.map(|(key, value)| (key.into(), value.into())).into());
        sound.hear(Event::Node(app), cx);
        let link = Link { id: APP, output_node: APP, input_node: 40, state, ..Link::default() };
        sound.hear(Event::Link(link), cx);
    });
    sound
}

/// A program that is played with in place of PipeWire's, and the themes beside it.
fn player(folder: PathBuf) -> Player {
    Player::new(folder.join("player"), vec![folder.join("sounds")])
}

/// A light that takes a moment to change, as the real one does. With a file `refuses` beside it that is not allowed.
fn light(folder: PathBuf) -> Light {
    let to_file = folder.clone();
    Light::new(folder, move |light, to| {
        let folder = to_file.join(light.name());
        Box::pin(async move {
            async_io::Timer::after(Duration::from_millis(20)).await;
            anyhow::ensure!(!folder.join("refuses").exists(), "it is not allowed");
            Ok(std::fs::write(folder.join("brightness"), to.to_string())?)
        })
    })
}

#[allow(clippy::expect_used, reason = "the test shows the message")]
fn play(playing: Entity<NowPlaying>, cover: PathBuf, clock: PathBuf, cx: &mut App) {
    let beats = async_io::Async::<std::os::unix::net::UnixDatagram>::bind(clock.with_extension("beat")).expect("beats");
    let mut film = Film::open(&cover).expect("a moving cover");
    cx.spawn(async move |cx| {
        let mut start = None;
        let mut bytes = [0; BANDS * 4];
        while let Ok(size) = beats.recv(&mut bytes).await {
            assert_eq!(size, bytes.len());
            let heights = std::array::from_fn(|i| f32::from_le_bytes(*bytes[i * 4..].first_chunk().expect("a bar")));
            let now: f64 = std::fs::read_to_string(&clock).expect("the clock").trim().parse().expect("seconds");
            let elapsed = Duration::from_secs_f64(now - *start.get_or_insert(now));
            let picture = film.at(elapsed).expect("a picture");
            playing.update(cx, |playing, cx| playing.step(elapsed, heights, Arc::unwrap_or_clone(picture), cx));
        }
    })
    .detach();
}

#[allow(clippy::expect_used, reason = "the test shows the message")]
fn main() {
    tracing_subscriber::fmt().with_max_level(tracing::Level::INFO).with_writer(std::io::stderr).init();
    // As the shell's own `main` does.
    dwerg_shell::memory::keep_small().expect("small pages");
    dwerg_ui::style::up_for(Duration::from_secs(86_400));
    if let Some(file) = std::env::var_os("STAGE_TIME") {
        let begin = Instant::now();
        let read = move || std::fs::read_to_string(&file).ok()?.trim().parse().ok();
        dwerg_ui::style::go_by(move || read().unwrap_or_else(|| 86_400. + begin.elapsed().as_secs_f64()));
    }
    let mut arguments = std::env::args().skip(1);
    let file = PathBuf::from(arguments.next().expect("a settings file"));
    let text: SharedString = arguments.next().expect("the clock's text").into();
    // A glyph keeps the name for as long as the program runs.
    let (machine, names): (Vec<&str>, Vec<&str>) =
        arguments.map(|name| &*name.leak()).partition(|name| name.contains('='));
    let (asks, icons): (Vec<&str>, _) = names.into_iter().partition(|name| name.starts_with("focus-"));
    let (mut devices, mut folder, mut players, mut bars) = (Vec::new(), PathBuf::new(), None, [0.; BANDS]);
    let (mut covers, mut has_tray, mut has_sound, mut has_location) = (None, false, false, false);
    let (mut displays, mut has_drives, mut has_background, mut switches) = (PathBuf::new(), false, false, None);
    let (mut channels, mut app) = (Channels::of_session(), None);
    let mut follows_surroundings = false;
    for (name, value) in machine.into_iter().filter_map(|given| given.split_once('=')) {
        match name {
            "light" => folder = value.into(),
            "machine" => switches = Some(PathBuf::from(value)),
            "players" => players = Some(value),
            "tray" => has_tray = value == "goes",
            "drives" => has_drives = value == "goes",
            "background" => has_background = value == "goes",
            "sound" => has_sound = value == "goes",
            "app" => app = Some(if value == "playing" { LinkState::Active } else { LinkState::Paused }),
            "location" => has_location = value == "goes",
            "surroundings" => follows_surroundings = value == "goes",
            "displays" => displays = value.into(),
            "covers" => covers = Some(value.into()),
            "cider" => channels.cider = value.parse().expect("a port"),
            "bars" => {
                bars.iter_mut().zip(value.split(',')).for_each(|(bar, high)| *bar = high.parse().expect("a height"))
            }
            "ends" => {
                dialogs::end::stay_for((value != "still").then(|| Duration::from_secs(value.parse().expect("seconds"))))
            }
            "scans" => dwerg_shell::scan_every(Duration::from_secs(value.parse().expect("seconds"))),
            "reads" => dialogs::end::read_for(Duration::from_secs(value.parse().expect("seconds"))),
            "osd" => osd::stay_for(Duration::from_secs(value.parse().expect("seconds"))),
            _ => devices.push(device(devices.len() + 40, name, value)),
        }
    }
    gpui_platform::application().with_quit_mode(dwerg_ui::gpui::QuitMode::Explicit).run(move |cx: &mut App| {
        let (settings, changes) = dwerg_shell::settings::read(&file, None);
        let desktop = cx.new(|_| Desktop::default());
        let sound = if has_sound { Sound::start(cx) } else { sound(devices, app, cx) };
        let privacy = cx.new(|cx| Privacy::new(&sound, &desktop, displays, cx));
        if has_location {
            privacy.update(cx, |privacy, cx| privacy.follow_location(cx));
        }
        let variable = |name| std::env::var(name).ok();
        let time = |name| variable(name).map(|time| Duration::from_millis(time.parse().expect("milliseconds")));
        let times = Times { stays: time("STAGE_BANNER"), away: time("STAGE_AWAY").unwrap_or(Times::default().away) };
        if let Some(limit) = time("STAGE_ANSWERS") {
            dwerg_shell::wait_for_providers(limit, cx);
        }
        let notices = cx.new(|cx| Notifications::new(desktop.clone(), times, cx));
        if let Some(bus) = variable("STAGE_SESSION_BUS") {
            Notifications::serve(&notices, Some(bus), cx);
        }
        let shown = Shown {
            desktop: desktop.clone(),
            privacy,
            clock: match text.is_empty() {
                true => Clock::start(&settings.clock, cx),
                false => cx.new(|_| match variable("STAGE_NOW") {
                    Some(now) => Clock::still_at(text, now.parse().expect("a time")),
                    None => Clock::still(text),
                }),
            },
            machine: match switches {
                _ if let Some(log) = variable("STAGE_HEADPHONES") => headphones(log.into(), cx),
                Some(switches) => Machine::start(services::Machine::new(switches, None), cx),
                None => cx.new(|_| Machine::new(|_, _| Task::ready(Ok(None)))),
            },
            status: if variable("STAGE_PLUGINS").is_some() {
                Status::with_host(false, || Ok(std::env::current_exe()?.with_file_name("../dwerg-plugin-host")), cx)
            } else {
                cx.new(|_| match icons.is_empty() {
                    true => Status::default(),
                    false => Status::of(icons.into_iter().map(|name| Glyph::symbolic(Icon::Settings, name)).collect()),
                })
            },
            sound,
            chimes: cx.new(|_| Chimes::new(variable("STAGE_CHIMES").map(PathBuf::from).map(player))),
            light: cx.new(|_| light(folder)),
            notices,
            playing: match players {
                Some(time) => {
                    let playing = NowPlaying::start(channels, covers, cx);
                    if time == "still" {
                        playing.update(cx, |playing, _| playing.stand_still(bars));
                        if let Some(cover) = variable("STAGE_COVER") {
                            play(playing.clone(), cover.into(), variable("STAGE_TIME").expect("a clock").into(), cx);
                        }
                    }
                    playing
                }
                None => cx.new(|_| NowPlaying::default()),
            },
            tray: cx.new(|cx| Tray::new(has_tray, cx)),
            drives: cx.new(|cx| Drives::new(has_drives, cx)),
            background: cx.new(|cx| Background::new(has_background, cx)),
            nearby: cx.new(|cx| Nearby::new(&desktop, cx)),
        };
        let twice = variable("STAGE_RESIZE_TWICE").map(|_| settings.clone());
        if let Some(minutes) = variable("STAGE_LATER") {
            let (clock, time) =
                (shown.clock.clone(), Duration::from_secs(60 * minutes.parse::<u64>().expect("minutes")));
            cx.subscribe(&desktop, move |_, dwerg_shell::model::Wanted(name), cx| {
                if name == "later" {
                    clock.update(cx, |clock, cx| clock.pass(time, cx));
                }
            })
            .detach();
        }
        if follows_surroundings {
            dwerg_shell::surroundings::start(&settings, &shown, cx);
        }
        let (machine, nearby) = (shown.machine.clone(), shown.nearby.clone());
        let shell = Shell::start(settings, Some(file), shown, cx);
        changes.reach(&shell, cx);
        if let Some(original) = twice {
            let change = shell.clone();
            cx.subscribe(&desktop, move |_, _: &dwerg_shell::model::Wanted, cx| {
                // Both measurements have to precede the first configure that answers them.
                let change_font = [(Origin::User, "fonts.scale = 1.5".into())];
                let (larger, _) = Settings::from_layers(change_font, &original);
                change.update(cx, |shell, cx| {
                    shell.set_settings(larger, cx);
                    shell.set_settings(original.clone(), cx);
                });
            })
            .detach();
        }
        let case = variable("STAGE_DIALOG");
        let agents = std::env::var_os("STAGE_AGENTS").is_some();
        let helper = std::env::var_os("STAGE_POLKIT_HELPER");
        if agents && helper.is_some() {
            cx.observe(&desktop, |desktop, cx| {
                let desktop = desktop.read(cx);
                if desktop.outputs.is_empty() && desktop.is_proving() {
                    tracing::info!("polkit is waiting for a display");
                }
            })
            .detach();
        }
        if case.is_some() || agents || helper.is_some() {
            let desktop = desktop.clone();
            shell.update(cx, |shell, cx| {
                let apps = shell.apps();
                shell.after_panels(cx, move |cx| {
                    if let Some(case) = case {
                        questions::show(case, desktop.clone(), machine, apps, cx);
                    } else if agents {
                        let asker = dialogs::ask::start(desktop.clone(), machine, apps, cx);
                        nearby.update(cx, |nearby, cx| nearby.start(asker, cx));
                    }
                    if let Some(helper) = helper {
                        let places = Places { bus: std::env::var("STAGE_SYSTEM_BUS").ok(), helper: helper.into() };
                        dialogs::auth::start(desktop, places, cx);
                    }
                });
            });
        }
        if asks.contains(&"focus-bar") {
            shell.update(cx, |shell, cx| shell.focus_bar(cx));
        }
        let mut waits = asks.contains(&"focus-dash");
        cx.observe(&desktop, move |desktop, cx| {
            if waits && desktop.read(cx).overview != Overview::Closed {
                waits = false;
                shell.update(cx, |shell, cx| shell.focus_dash(cx));
            }
        })
        .detach();
    });
}
