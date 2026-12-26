//! Programs that arrange the displays, as `wlr-randr` and `kanshi` do.

use std::mem::take;

use dwerg_comp::control::Command;
use dwerg_test::{Client, Desk, ScriptedClient};
use wayland_client::{
    Connection, Dispatch, EventQueue, QueueHandle, WEnum,
    protocol::{
        wl_output::Transform,
        wl_registry::{self, WlRegistry},
    },
};
use wayland_protocols_wlr::output_management::v1::client::{
    zwlr_output_configuration_head_v1::{self, ZwlrOutputConfigurationHeadV1 as Part},
    zwlr_output_configuration_v1::{self, ZwlrOutputConfigurationV1 as Set},
    zwlr_output_head_v1::{self, AdaptiveSyncState, ZwlrOutputHeadV1},
    zwlr_output_manager_v1::{self, ZwlrOutputManagerV1},
    zwlr_output_mode_v1::{self, ZwlrOutputModeV1},
};

use super::{comes::outputs, ms, on, turned::TURNS, two};

const MANAGER: &str = "zwlr_output_manager_v1";

/// A monitor as the program knows it.
struct Head {
    object: ZwlrOutputHeadV1,
    /// What stays: its name, description, model and what else was said once.
    named: Vec<String>,
    modes: Vec<Mode>,
    on: bool,
    mode: Option<ZwlrOutputModeV1>,
    place: (i32, i32),
    scale: f64,
    transform: Transform,
    varies: bool,
}

struct Mode {
    object: ZwlrOutputModeV1,
    size: (i32, i32),
    rate: i32,
    preferred: bool,
}

#[derive(Default)]
struct Heard {
    globals: Vec<(u32, String)>,
    heads: Vec<Head>,
    serial: u32,
    /// The names of all events but those of the registry, in order.
    events: Vec<&'static str>,
}

impl Heard {
    fn head(&mut self, object: &ZwlrOutputHeadV1) -> &mut Head {
        self.heads.iter_mut().find(|head| head.object == *object).unwrap()
    }
}

/// Its size and rate, its place and its scale.
type Shown = ((i32, i32), i32, (i32, i32), f64);

/// What a program says of a display that is to be on.
type Says<'a> = &'a dyn Fn(&Program, &Part);

struct Program {
    connection: Connection,
    queue: EventQueue<Heard>,
    heard: Heard,
    manager: ZwlrOutputManagerV1,
}

impl Program {
    fn new(desk: &Desk, version: u32) -> Self {
        let connection = desk.connect().connection.clone();
        let mut queue = connection.new_event_queue::<Heard>();
        let handle = queue.handle();
        let registry = connection.display().get_registry(&handle, ());
        let mut heard = Heard::default();
        queue.roundtrip(&mut heard).unwrap();
        let name = heard.globals.iter().find(|global| global.1 == MANAGER).unwrap().0;
        let manager = registry.bind(name, version, &handle, ());
        let mut program = Self { connection, queue, heard, manager };
        program.sync();
        program
    }

    fn sync(&mut self) {
        self.queue.roundtrip(&mut self.heard).unwrap();
    }

    /// What it hears from now on.
    fn news(&mut self) -> Vec<&'static str> {
        self.sync();
        take(&mut self.heard.events)
    }

    /// What each monitor shows, or none for one that is off.
    fn all(&mut self) -> Vec<Option<Shown>> {
        self.sync();
        let shown = |head: &Head| {
            let mode = head.modes.iter().find(|mode| Some(&mode.object) == head.mode.as_ref());
            mode.filter(|_| head.on).map(|mode| (mode.size, mode.rate, head.place, head.scale))
        };
        self.heard.heads.iter().map(shown).collect()
    }

    fn set(&self) -> Set {
        self.manager.create_configuration(self.heard.serial, &self.queue.handle(), ())
    }

    fn part(&self, set: &Set, at: usize) -> Part {
        set.enable_head(&self.heard.heads[at].object, &self.queue.handle(), ())
    }

    fn mode(&self, at: usize, size: (i32, i32)) -> &ZwlrOutputModeV1 {
        &self.heard.heads[at].modes.iter().find(|mode| mode.size == size).unwrap().object
    }

    /// What each display is to be, or none for one that is to be off.
    fn wants(&mut self, change: &[Option<Says<'_>>]) -> Set {
        self.sync();
        let set = self.set();
        for (at, change) in change.iter().enumerate() {
            match change {
                Some(change) => change(self, &self.part(&set, at)),
                None => set.disable_head(&self.heard.heads[at].object),
            }
        }
        set
    }

    /// The answer to a set.
    fn answer(&mut self, set: &Set, test: bool) -> &'static str {
        self.news();
        if test {
            set.test()
        } else {
            set.apply()
        }
        let answers = ["succeeded", "failed", "cancelled"];
        let news = self.news();
        let all: Vec<_> = news.iter().filter(|event| answers.contains(event)).copied().collect();
        self.heard.events = news;
        let [answer] = all[..] else { panic!("{all:?}") };
        set.destroy();
        answer
    }

    fn error(&mut self) -> (String, u32) {
        assert!(self.queue.roundtrip(&mut self.heard).is_err());
        let error = self.connection.protocol_error().unwrap();
        (error.object_interface, error.code)
    }
}

/// Sends what it has.
fn same(program: &Program, part: &Part, at: usize) {
    let head = &program.heard.heads[at];
    if let Some(mode) = &head.mode {
        part.set_mode(mode);
    }
    part.set_position(head.place.0, head.place.1);
    part.set_transform(head.transform);
    part.set_scale(head.scale);
    part.set_adaptive_sync(if head.varies { AdaptiveSyncState::Enabled } else { AdaptiveSyncState::Disabled });
}

impl Dispatch<WlRegistry, ()> for Heard {
    fn event(
        heard: &mut Self,
        _: &WlRegistry,
        event: wl_registry::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wl_registry::Event::Global { name, interface, .. } = event {
            heard.globals.push((name, interface));
        }
    }
}

impl Dispatch<ZwlrOutputManagerV1, ()> for Heard {
    fn event(
        heard: &mut Self,
        _: &ZwlrOutputManagerV1,
        event: zwlr_output_manager_v1::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        use zwlr_output_manager_v1::Event;
        heard.events.push(match event {
            Event::Head { head } => {
                heard.heads.push(Head {
                    object: head,
                    named: Vec::new(),
                    modes: Vec::new(),
                    on: false,
                    mode: None,
                    place: (0, 0),
                    scale: 0.,
                    transform: Transform::Normal,
                    varies: false,
                });
                "head"
            }
            Event::Done { serial } => {
                heard.serial = serial;
                "done"
            }
            _ => "stopped",
        });
    }

    wayland_client::event_created_child!(Heard, ZwlrOutputManagerV1, [
        zwlr_output_manager_v1::EVT_HEAD_OPCODE => (ZwlrOutputHeadV1, ()),
    ]);
}

impl Dispatch<ZwlrOutputHeadV1, ()> for Heard {
    fn event(
        heard: &mut Self,
        object: &ZwlrOutputHeadV1,
        event: zwlr_output_head_v1::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        use zwlr_output_head_v1::Event;
        let head = heard.head(object);
        let name = match event {
            Event::Name { name: text }
            | Event::Description { description: text }
            | Event::Make { make: text }
            | Event::Model { model: text }
            | Event::SerialNumber { serial_number: text } => {
                head.named.push(text);
                "named"
            }
            Event::Mode { mode } => {
                head.modes.push(Mode { object: mode, size: (0, 0), rate: 0, preferred: false });
                "mode"
            }
            Event::Enabled { enabled } => {
                head.on = enabled != 0;
                "enabled"
            }
            Event::CurrentMode { mode } => {
                head.mode = Some(mode);
                "current_mode"
            }
            Event::Position { x, y } => {
                head.place = (x, y);
                "position"
            }
            Event::Transform { transform } => {
                head.transform = transform.into_result().unwrap();
                "transform"
            }
            Event::Scale { scale } => {
                head.scale = scale;
                "scale"
            }
            Event::AdaptiveSync { state } => {
                head.varies = state == WEnum::Value(AdaptiveSyncState::Enabled);
                "adaptive_sync"
            }
            Event::Finished => {
                heard.heads.retain(|head| head.object != *object);
                "gone"
            }
            _ => "size",
        };
        heard.events.push(name);
    }

    wayland_client::event_created_child!(Heard, ZwlrOutputHeadV1, [
        zwlr_output_head_v1::EVT_MODE_OPCODE => (ZwlrOutputModeV1, ()),
    ]);
}

impl Dispatch<ZwlrOutputModeV1, ()> for Heard {
    fn event(
        heard: &mut Self,
        object: &ZwlrOutputModeV1,
        event: zwlr_output_mode_v1::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        use zwlr_output_mode_v1::Event;
        let mode = heard.heads.iter_mut().flat_map(|head| &mut head.modes).find(|mode| mode.object == *object);
        let Some(mode) = mode else { return };
        match event {
            Event::Size { width, height } => mode.size = (width, height),
            Event::Refresh { refresh } => mode.rate = refresh,
            Event::Preferred => mode.preferred = true,
            _ => {}
        }
    }
}

impl Dispatch<Set, ()> for Heard {
    fn event(
        heard: &mut Self,
        _: &Set,
        event: zwlr_output_configuration_v1::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        use zwlr_output_configuration_v1::Event;
        heard.events.push(match event {
            Event::Succeeded => "succeeded",
            Event::Failed => "failed",
            _ => "cancelled",
        });
    }
}

impl Dispatch<Part, ()> for Heard {
    fn event(
        _: &mut Self,
        _: &Part,
        _: zwlr_output_configuration_head_v1::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

type Change<'a> = Option<Says<'a>>;

fn say(desk: &Desk, toml: &str) {
    desk.control(&Command::Settings { toml: toml.into() });
}

const FIRST: Change<'static> = Some(&|program, part| same(program, part, 0));
const SECOND: Change<'static> = Some(&|program, part| same(program, part, 1));

#[test]
fn a_program_hears_what_each_display_is_and_can_be() {
    let desk = Desk::start(&["1280x800@120+vrr", "1024x768*1.25"]);
    say(&desk, "[[display]]\nmodel = 'Headless 1'\nvrr = 'off'\n");
    let mut program = Program::new(&desk, 4);
    let all = [Some(((1280, 800), 120_000, (0, 0), 1.)), Some(((1024, 768), 60_000, (1280, 0), 1.25))];
    assert_eq!(program.all(), all);
    let [first, second] = &program.heard.heads[..] else { panic!("not two") };
    assert_eq!(first.named, ["HEADLESS-1", "Unknown - Headless 1 - HEADLESS-1", "Headless 1"]);
    let modes = |head: &Head| -> Vec<_> { head.modes.iter().map(|mode| (mode.size, mode.preferred)).collect() };
    let offers = desk.report().offers;
    let offered = |at: usize| -> Vec<_> { offers[at].modes.iter().map(|mode| (mode.0, mode.1)).collect() };
    assert_eq!(modes(first).iter().map(|mode| mode.0).collect::<Vec<_>>(), offered(0));
    assert_eq!(modes(second).iter().filter(|mode| mode.1).collect::<Vec<_>>(), [&((1024, 768), true)]);
    assert!(!first.varies && !second.varies);
    assert_eq!(program.news().last(), Some(&"done"));
    say(&desk, "[[display]]\nmodel = 'Headless 1'\nvrr = 'games'\n");
    assert_eq!(program.news(), ["adaptive_sync", "done"], "only what is different");
    assert!(program.heard.heads[0].varies);

    // One that knows the first version is told no more than that has.
    let mut old = Program::new(&desk, 1);
    assert_eq!(old.all(), all);
    assert_eq!(old.heard.heads[0].named.len(), 2);
    old.manager.stop();
    assert_eq!(old.news().last(), Some(&"stopped"));
    say(&desk, "");
    assert_eq!(old.news(), [""; 0]);
}

#[test]
fn a_program_changes_one_display_and_the_other_stays_as_it_is() {
    let (desk, _app, _window) = two();
    let mut program = Program::new(&desk, 4);
    let smaller: Change<'_> = Some(&|program, part| {
        part.set_mode(program.mode(1, (800, 600)));
        part.set_scale(1.25);
        part.set_position(0, 800);
    });
    let set = program.wants(&[FIRST, smaller]);
    assert_eq!(program.answer(&set, true), "succeeded");
    assert_eq!(program.all(), [Some(((1280, 800), 60_000, (0, 0), 1.)), Some(((1280, 800), 60_000, (1280, 0), 1.))]);
    // One that nothing is said of stays where it is.
    let set = program.wants(&[Some(&|_, _| {}), smaller]);
    assert_eq!(program.answer(&set, false), "succeeded");
    let now = [Some(((1280, 800), 60_000, (0, 0), 1.)), Some(((800, 600), 60_000, (0, 800), 1.25))];
    assert_eq!(program.all(), now);
    let shown = desk.report().offers;
    assert_eq!(shown.iter().map(|offer| offer.modes[offer.mode.unwrap()].1).collect::<Vec<_>>(), [800, 600]);

    // Over the first one and to its left. What is there now is sent for the others, and they keep to each other.
    let above: Change<'_> = Some(&|_, part| part.set_position(0, -480));
    let set = program.wants(&[FIRST, above]);
    assert_eq!(program.answer(&set, false), "succeeded");
    assert_eq!(program.all().iter().map(|one| one.unwrap().2).collect::<Vec<_>>(), [(0, 480), (0, 0)]);

    // The settings are not written, and are in force again when they say something else.
    say(&desk, "[[display]]\nmodel = 'Headless 1'\nscale = 2\n");
    assert_eq!(program.all(), [Some(((1280, 800), 60_000, (0, 0), 2.)), Some(((1280, 800), 60_000, (640, 0), 1.))]);
}

#[test]
fn a_display_goes_off_and_on_and_what_the_settings_say_of_it_stays() {
    let (desk, _app, _window) = two();
    say(&desk, "[[display]]\nmodel = 'Headless 2'\nprimary = true\nscale = 1.5\n");
    let mut program = Program::new(&desk, 4);
    let before = program.all();
    let set = program.wants(&[FIRST, None]);
    assert_eq!(program.answer(&set, false), "succeeded");
    assert_eq!((program.all()[1], outputs(&desk), on(&desk)), (None, vec![1], 1));
    let set = program.wants(&[None, None]);
    assert_eq!(program.answer(&set, false), "failed", "none would be used");
    assert_eq!(outputs(&desk), [1]);
    let set = program.wants(&[FIRST, Some(&|_, _| {})]);
    assert_eq!(program.answer(&set, false), "succeeded");
    desk.advance(ms(1000));
    let after = program.all();
    assert_eq!((after[1].unwrap().3, outputs(&desk).len()), (1.5, 2));
    assert_eq!(after[0].unwrap().0, before[0].unwrap().0);
    // The second one is the primary one still, and is what the first one shows when both are in one place.
    let set = program.wants(&[Some(&|program, part| part.set_position(program.heard.heads[1].place.0, 0)), SECOND]);
    assert_eq!(program.answer(&set, false), "succeeded");
    assert_eq!(outputs(&desk), [2]);
}

#[test]
fn what_cannot_be_is_refused_and_changes_nothing() {
    let desk = Desk::start(&["1280x800", "1280x800+refuses=800x600+drops=1024x768"]);
    let mut program = Program::new(&desk, 4);
    let before = program.all();
    let wrong: [Says<'_>; 5] = [
        &|program, part| part.set_mode(program.mode(1, (800, 600))),
        &|program, part| part.set_mode(program.mode(1, (1024, 768))),
        &|_, part| part.set_custom_mode(1280, 801, 0),
        &|_, part| part.set_custom_mode(100_000, 800, 60_000),
        &|_, part| part.set_scale(0.5),
    ];
    for (at, wrong) in wrong.into_iter().enumerate() {
        let set = program.wants(&[FIRST, Some(wrong)]);
        assert_eq!(program.answer(&set, false), "failed", "{at}");
        assert_eq!(program.all(), before, "{at}");
    }
    let set = program.wants(&[FIRST, Some(&|_, part| part.set_custom_mode(1280, 800, 0))]);
    assert_eq!(program.answer(&set, false), "succeeded", "it has that one");
}

#[test]
fn a_program_turns_a_display_and_hears_that_one_is_turned() {
    let (desk, _app, _window) = two();
    let mut program = Program::new(&desk, 4);
    let turned = |program: &Program| program.heard.heads.iter().map(|head| head.transform).collect::<Vec<_>>();
    let size = || {
        let shown = desk.capture(2);
        (shown.width, shown.height)
    };
    for (at, (_, transform)) in TURNS.into_iter().enumerate() {
        let turn: Change<'_> = Some(&|program, part| {
            part.set_mode(program.mode(1, (800, 600)));
            part.set_transform(transform);
        });
        let set = program.wants(&[FIRST, turn]);
        assert_eq!(program.answer(&set, false), "succeeded", "{transform:?}");
        // Its mode is what it was. What it has room for is not.
        assert_eq!(program.all()[1].unwrap().0, (800, 600));
        assert_eq!(turned(&program), [Transform::Normal, transform]);
        assert_eq!(size(), if at % 2 == 1 { (600, 800) } else { (800, 600) }, "{transform:?}");
    }
    // It stays when something else of it changes.
    let set = program.wants(&[FIRST, Some(&|_, part| part.set_scale(2.))]);
    assert_eq!(program.answer(&set, false), "succeeded");
    assert_eq!(turned(&program), [Transform::Normal, Transform::Flipped270]);
    say(&desk, "[[display]]\nmodel = 'Headless 1'\ntransform = 'flipped-180'\n");
    program.sync();
    assert_eq!(turned(&program), [Transform::Flipped180, Transform::Normal]);
}

#[test]
fn a_set_for_displays_that_are_others_now_is_cancelled() {
    let desk = Desk::start(&["1280x800"]);
    let mut program = Program::new(&desk, 4);
    let old = program.wants(&[FIRST]);
    desk.control(&Command::Connect { output: "800x600".into() });
    assert_eq!(program.answer(&old, false), "cancelled");
    assert_eq!(program.all().len(), 2);
    let old = program.wants(&[None, Some(&|_, _| {})]);
    program.news();
    desk.control(&Command::Disconnect { output: 2 });
    let news = program.news();
    assert_eq!((news.contains(&"gone"), news.last()), (true, Some(&"done")));
    assert_eq!(program.answer(&old, false), "cancelled");
    assert_eq!(outputs(&desk), [1]);
}

#[test]
fn two_displays_in_one_place_show_the_same() {
    let (desk, _app, _window) = two();
    let mut program = Program::new(&desk, 4);
    let onto: Change<'_> = Some(&|_, part| part.set_position(0, 0));
    let set = program.wants(&[FIRST, onto]);
    assert_eq!(program.answer(&set, false), "succeeded");
    assert_eq!((program.all().len(), outputs(&desk)), (2, vec![1]));
    // What it sends of the mirror is what the first one has, and that is no scale and no place of its own.
    let larger: Change<'_> = Some(&|_, part| part.set_scale(2.));
    let set = program.wants(&[larger, SECOND]);
    assert_eq!(program.answer(&set, false), "succeeded");
    desk.advance(ms(1000));
    assert_eq!(outputs(&desk), [1]);
    assert!(program.all().iter().all(|one| one.unwrap().3 == 2.));
    let set = program.wants(&[FIRST, Some(&|_, part| part.set_position(640, 0))]);
    assert_eq!(program.answer(&set, false), "succeeded");
    desk.advance(ms(1000));
    assert_eq!(outputs(&desk), [1, 2]);
    assert_eq!(program.all().iter().map(|one| one.unwrap().3).collect::<Vec<_>>(), [2., 1.]);
}

#[test]
fn a_wrong_request_is_an_error_of_that_program() {
    type Wrong = (&'static dyn Fn(&Program, &Set), &'static str, u32);
    let (set, part) = ("zwlr_output_configuration_v1", "zwlr_output_configuration_head_v1");
    let all: [Wrong; 10] = [
        (&|_, set| set.apply(), set, 2),
        (
            &|program, set| {
                program.part(set, 0);
                set.disable_head(&program.heard.heads[0].object);
            },
            set,
            1,
        ),
        (
            &|program, set| {
                program.part(set, 0);
                set.disable_head(&program.heard.heads[1].object);
                (0..2).for_each(|_| set.test());
            },
            set,
            3,
        ),
        (&|program, set| (0..2).for_each(|_| program.part(set, 0).set_scale(1.)), set, 1),
        (
            &|program, set| {
                let part = program.part(set, 0);
                (0..2).for_each(|_| part.set_scale(1.));
            },
            part,
            1,
        ),
        (&|program, set| program.part(set, 0).set_mode(program.mode(1, (800, 600))), part, 2),
        (&|program, set| program.part(set, 0).set_custom_mode(0, 800, 0), part, 3),
        (&|program, set| program.part(set, 0).set_custom_mode(1280, 800, -1), part, 3),
        (&|program, set| program.part(set, 0).set_scale(0.), part, 5),
        (
            &|program, set| {
                let part = program.part(set, 0);
                part.set_mode(program.mode(0, (800, 600)));
                part.set_custom_mode(800, 600, 0);
            },
            part,
            1,
        ),
    ];
    let mut desk = Desk::start(&["1280x800", "1280x800"]);
    for (at, (does, interface, code)) in all.into_iter().enumerate() {
        let mut program = Program::new(&desk, 4);
        does(&program, &program.set());
        assert_eq!(program.error(), (interface.into(), code), "{at}");
    }
    assert!(desk.is_alive());
}

#[test]
fn an_app_in_a_sandbox_does_not_see_that() {
    let desk = Desk::start(&["640x480"]);
    let sees = |client: ScriptedClient| client.sees(MANAGER);
    assert!(sees(desk.connect()));
    assert!(!sees(desk.connect_as(Client::Sandboxed)) && !sees(desk.connect_as(Client::Lock)));
}
