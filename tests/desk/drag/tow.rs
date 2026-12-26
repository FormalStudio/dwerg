//! A window that goes along with what its app gives (`xdg-toplevel-drag-v1`), as a tab that is torn off does.

use wayland_protocols::xdg::{
    dialog::v1::client::{xdg_dialog_v1::XdgDialogV1, xdg_wm_dialog_v1::XdgWmDialogV1},
    shell::client::xdg_toplevel::XdgToplevel,
    toplevel_drag::v1::client::{
        xdg_toplevel_drag_manager_v1::XdgToplevelDragManagerV1, xdg_toplevel_drag_v1::XdgToplevelDragV1,
    },
};

use super::{
    rest::{settings, used},
    *,
};

/// Where the hand has a torn off window, and its size.
const INSIDE: (i32, i32) = (30, 10);
const SIZE: (i32, i32) = (120, 80);

struct Torn {
    source: WlDataSource,
    along: XdgToplevelDragV1,
}

/// The place of a torn off window with the hand there.
fn below((x, y): (f64, f64)) -> Option<[f64; 4]> {
    Some([x - 30., y - 10., 120., 80.])
}

/// The place of the window of an app, as the layout has it.
fn place(desk: &Desk, name: &str) -> [f64; 4] {
    let report = desk.report();
    let (number, ..) = report.windows.iter().find(|(_, app, _)| app == name).unwrap();
    report.places.iter().find(|(id, _)| id == number).unwrap().1
}

impl Side {
    /// Begins a drag that can have a window, and with this one when there is one already.
    fn tears(&mut self, by: &impl Proxy, window: Option<&XdgToplevel>) -> Torn {
        self.app.sync();
        self.tears_with(self.app.serial(by), window)
    }

    fn tears_with(&mut self, serial: u32, window: Option<&XdgToplevel>) -> Torn {
        let source = self.manager.create_data_source(&self.app.handle, ());
        source.offer(TEXT.into());
        source.set_actions(all());
        let along = self.tow(&source);
        if let Some(window) = window {
            along.attach(window, 100, 100);
        }
        self.device.start_drag(Some(&source), &self.window.surface, None, serial);
        self.app.sync();
        Torn { source, along }
    }

    fn tow(&self, source: &WlDataSource) -> XdgToplevelDragV1 {
        self.app.bind::<XdgToplevelDragManagerV1>().get_xdg_toplevel_drag(source, &self.app.handle, ())
    }

    /// Makes the window that a tab is torn off to, which has no picture yet.
    fn tab(&mut self, torn: &Torn) -> Window {
        let window = self.app.bare_window();
        window.toplevel.set_app_id("torn".into());
        torn.along.attach(&window.toplevel, INSIDE.0, INSIDE.1);
        self.app.sync();
        window
    }

    fn draws(&mut self, tab: &Window) {
        self.app.paint(&tab.surface, SIZE, YELLOW);
        tab.surface.commit();
        self.app.sync();
    }

    /// Opens a modal dialog of its window, and gives what says that it is one.
    fn dialog(&mut self) -> (Window, XdgDialogV1) {
        let dialog = self.app.bare_window();
        dialog.toplevel.set_app_id("torn".into());
        dialog.toplevel.set_parent(Some(&self.window.toplevel));
        let hint = self.app.bind::<XdgWmDialogV1>().get_xdg_dialog(&dialog.toplevel, &self.app.handle, ());
        hint.set_modal();
        self.draws(&dialog);
        (dialog, hint)
    }

    fn told_of(&mut self, torn: &Torn) -> Vec<String> {
        self.app.sync();
        let told = self.app.order(&[torn.source.id()]).into_iter().map(str::to_owned).collect();
        self.app.forget();
        told
    }
}

impl Scene {
    fn tear(&mut self) -> Torn {
        point(&self.desk, FROM);
        button(&self.desk, LEFT, true);
        let pointer = self.from.app.pointer.clone();
        self.from.tears(&pointer, None)
    }

    /// Takes a dialog along to the right and down.
    fn drag_dialog(&mut self, dialog: &Window) -> Torn {
        assert_eq!(place(&self.desk, "torn"), [40., 160., 120., 80.]);
        point(&self.desk, FROM);
        button(&self.desk, LEFT, true);
        let pointer = self.from.app.pointer.clone();
        let torn = self.from.tears(&pointer, Some(&dialog.toplevel));
        point(&self.desk, (420., 320.));
        torn
    }

    fn tab(&self) -> Option<[f64; 4]> {
        self.after(0).bounds(rgba(YELLOW))
    }
}

#[test]
fn a_torn_off_tab_hangs_from_the_hand_and_stays_where_it_is_let_go() {
    let mut scene = Scene::new();
    let torn = scene.tear();
    let tab = scene.from.tab(&torn);
    // It has no say in where it opens.
    tab.toplevel.set_maximized();
    point(&scene.desk, (250., 60.));
    assert_eq!(scene.tab(), None);
    scene.from.draws(&tab);
    assert_eq!(scene.tab(), below((250., 60.)), "in the first frame that has it");
    for at in [(252., 61.), (300., 100.), TO] {
        point(&scene.desk, at);
        assert_eq!(scene.tab(), below(at));
    }
    assert_eq!(scene.to.drags()[..2], ["DataOffer", "Enter"], "what hangs from the hand is not what it is over");
    scene.to.refuses();
    let at = (450., 350.);
    point(&scene.desk, at);
    scene.from.app.forget();
    scene.drop();
    let told = scene.from.told_of(&torn);
    assert_eq!(told.last_chunk().unwrap(), &["DndDropPerformed", "Cancelled"], "it is let go, and nobody has it");
    assert!(!has(&scene.to.drags(), "Drop"));
    scene.after(1000);
    point(&scene.desk, (200., 60.));
    assert_eq!(scene.tab(), below(at));
    assert_eq!(used(&scene.desk), "torn");
    torn.along.destroy();
    scene.from.app.sync();
}

#[test]
fn a_target_takes_it_and_the_window_goes_to_no_edge() {
    let mut scene = Scene::on(Desk::start(&["500x480"]));
    let torn = scene.tear();
    let tab = scene.from.tab(&torn);
    scene.from.draws(&tab);
    let at = (480., 200.);
    point(&scene.desk, at);
    scene.after(500);
    let offer = scene.to.takes(DndAction::Move);
    scene.drop();
    assert_eq!(scene.to.drags().last_chunk().unwrap(), &["Drop", "Leave"]);
    assert_eq!(place(&scene.desk, "torn"), [450., 190., 120., 80.]);
    assert_eq!(used(&scene.desk), "torn", "it is still there");
    offer.finish();
    scene.to.app.sync();
    let told = scene.from.told_of(&torn);
    assert_eq!(told.last_chunk().unwrap(), &["DndDropPerformed", "DndFinished"], "{told:?}");
    tab.toplevel.destroy();
    scene.from.app.sync();
    assert_eq!(used(&scene.desk), "to", "it went into that one");
}

/// The window that is dragged by its only tab is moved as with `xdg_toplevel.move`.
#[test]
fn a_window_that_is_there_goes_along_snaps_and_goes_back() {
    let mut scene = Scene::new();
    let tear = |scene: &mut Scene, at| {
        point(&scene.desk, at);
        button(&scene.desk, LEFT, true);
        scene.from.app.sync();
        let (pointer, window) = (scene.from.app.pointer.clone(), scene.from.window.toplevel.clone());
        scene.from.tears(&pointer, Some(&window))
    };
    let torn = tear(&mut scene, (60., 110.));
    assert_eq!(scene.from.app.last(&scene.from.device, "Enter"), None, "it is never over itself");
    assert_eq!(place(&scene.desk, "from"), [0., 100., 200., 200.]);
    point(&scene.desk, (360., 160.));
    assert_eq!(scene.after(0).bounds(rgba(BLUE)), Some([301., 151., 198., 198.]), "from where it was pressed");
    key(&scene.desk, ESCAPE, true);
    key(&scene.desk, ESCAPE, false);
    assert_eq!(place(&scene.desk, "from"), [0., 100., 200., 200.]);
    let told = scene.from.told_of(&torn);
    assert!(has(&told, "Cancelled") && !has(&told, "DndDropPerformed"), "{told:?}");
    scene.drop();

    let _torn = tear(&mut scene, (60., 110.));
    point(&scene.desk, (639., 240.));
    scene.drop();
    assert_eq!(place(&scene.desk, "from"), [320., 0., 320., 480.], "it is let go at an edge");
}

#[test]
fn one_that_opens_after_the_drop_is_where_that_was() {
    for is_taken in [false, true] {
        let mut scene = Scene::new();
        settings(&scene.desk, "windows.focus-new = \"never\"");
        let torn = scene.tear();
        let tab = scene.from.tab(&torn);
        let at = if is_taken { TO } else { (450., 350.) };
        point(&scene.desk, at);
        if is_taken {
            scene.to.takes(DndAction::Move);
        }
        scene.drop();
        torn.along.destroy();
        point(&scene.desk, (200., 60.));
        scene.from.draws(&tab);
        let [x, y, width, height] = below(at).unwrap();
        assert_eq!(place(&scene.desk, "torn"), [x, y, width, height]);
        assert_eq!(used(&scene.desk), "torn");
    }
}

/// Its place is still its own, but an app can not keep such a window and come up in front of the user with it.
#[test]
fn one_that_opens_long_after_the_drop_is_like_any_other() {
    for is_taken in [false, true] {
        let mut scene = Scene::new();
        settings(&scene.desk, "windows.focus-new = \"never\"");
        let torn = scene.tear();
        let tab = scene.from.tab(&torn);
        let at = if is_taken { TO } else { (450., 350.) };
        point(&scene.desk, at);
        if is_taken {
            scene.to.takes(DndAction::Move);
        }
        scene.drop();
        if is_taken {
            scene.after(3000);
        } else {
            point(&scene.desk, TO);
            button(&scene.desk, LEFT, true);
            button(&scene.desk, LEFT, false);
        }
        assert_eq!(used(&scene.desk), "to");
        scene.from.draws(&tab);
        assert_eq!(used(&scene.desk), "to", "{is_taken}");
        assert_eq!(place(&scene.desk, "torn"), below(at).unwrap());
    }
}

/// A finger moves the window beside it meanwhile.
#[test]
fn a_hand_that_can_not_have_its_window_moves_no_other_one() {
    let mut scene = Scene::new();
    let finger = |x, y| Touch::Move { finger: 1, x, y };
    point(&scene.desk, FROM);
    button(&scene.desk, LEFT, true);
    scene.from.app.sync();
    let pressed = scene.from.app.serial(&scene.from.app.pointer);
    scene.desk.touch(Touch::Down { finger: 1, x: TO.0, y: TO.1 });
    scene.to.app.sync();
    scene.to.window.toplevel._move(&scene.to.app.seat, scene.to.app.serial(&scene.to.app.touch));
    scene.to.app.sync();
    scene.desk.touch(finger(TO.0, TO.1 + 60.));
    let there = [300., 160., 200., 200.];
    assert_eq!(place(&scene.desk, "to"), there);

    let window = scene.from.window.toplevel.clone();
    let torn = scene.from.tears_with(pressed, Some(&window));
    point(&scene.desk, (250., 60.));
    assert!(!has(&scene.from.told_of(&torn), "Cancelled"), "it is a drag all the same");
    scene.drop();
    assert_eq!(place(&scene.desk, "to"), there);
    assert_eq!(place(&scene.desk, "from"), [0., 100., 200., 200.]);
    scene.desk.touch(finger(TO.0, TO.1 + 40.));
    assert_eq!(place(&scene.desk, "to"), [300., 140., 200., 200.], "the finger still has it");
}

#[test]
fn a_dialog_that_closes_leaves_its_window_where_the_hand_had_it() {
    let mut scene = Scene::new();
    let (dialog, _) = scene.from.dialog();
    let _torn = scene.drag_dialog(&dialog);
    dialog.surface.attach(None, 0, 0);
    dialog.surface.commit();
    scene.from.app.sync();
    point(&scene.desk, (250., 60.));
    assert_eq!(place(&scene.desk, "from"), [280., 160., 200., 200.]);
}

#[test]
fn a_dialog_goes_along_with_the_window_that_it_is_part_of() {
    for comes_off in [false, true] {
        let mut scene = Scene::new();
        let (dialog, hint) = scene.from.dialog();
        let _torn = scene.drag_dialog(&dialog);
        let there = ([320., 220., 120., 80.], [280., 160., 200., 200.]);
        let places = |desk: &Desk| (place(desk, "torn"), place(desk, "from"));
        assert_eq!(places(&scene.desk), there);
        scene.from.app.sync();
        assert_eq!(
            scene.from.app.last(&scene.from.device, "Enter"),
            None,
            "the hand is over the window, which goes along"
        );
        if comes_off {
            hint.unset_modal();
            scene.from.app.sync();
        }
        scene.drop();
        point(&scene.desk, (250., 60.));
        assert_eq!(places(&scene.desk), there, "it is let go");
    }
}

#[test]
fn a_tab_that_goes_into_a_strip_comes_off_the_drag_and_another_one_can_go_along() {
    let mut scene = Scene::new();
    let torn = scene.tear();
    let tab = scene.from.tab(&torn);
    scene.from.draws(&tab);
    point(&scene.desk, TO);
    tab.surface.attach(None, 0, 0);
    tab.surface.commit();
    scene.from.app.sync();
    scene.desk.advance(ms(500));
    assert_eq!(scene.tab(), None);
    point(&scene.desk, (450., 350.));
    let next = scene.from.tab(&torn);
    scene.from.draws(&next);
    assert_eq!(scene.tab(), below((450., 350.)));
}

#[test]
fn a_finger_carries_a_window_too() {
    let mut scene = Scene::new();
    scene.desk.touch(Touch::Down { finger: 3, x: FROM.0, y: FROM.1 });
    scene.from.app.sync();
    let touch = scene.from.app.touch.clone();
    let torn = scene.from.tears(&touch, None);
    let tab = scene.from.tab(&torn);
    scene.from.draws(&tab);
    let at = (450., 350.);
    scene.desk.touch(Touch::Move { finger: 3, x: at.0, y: at.1 });
    assert_eq!(scene.tab(), below(at));
    scene.desk.touch(Touch::Up { finger: 3 });
    assert_eq!(place(&scene.desk, "torn"), [420., 340., 120., 80.]);
    assert!(has(&scene.from.told_of(&torn), "DndDropPerformed"));
}

/// It would have a column there, and push the others away under the hand.
#[test]
fn among_windows_that_are_laid_out_it_is_under_the_hand_and_moves_none_of_them() {
    for is_late in [false, true] {
        let desk = Desk::start(&["640x480"]);
        desk.control(&Command::Settings { toml: "tiling.layout = \"scrolling\"".into() });
        let mut scene = Scene::on(desk);
        let others = |desk: &Desk| [place(desk, "from"), place(desk, "to")];
        let before = others(&scene.desk);
        let [x, y, width, height] = before[0];
        let middle = (x + width / 2., y + height / 2.);
        let at = if (0. ..640.).contains(&middle.0) { middle } else { (x.max(0.) + 5., middle.1) };
        point(&scene.desk, at);
        button(&scene.desk, LEFT, true);
        let pointer = scene.from.app.pointer.clone();
        let torn = scene.from.tears(&pointer, None);
        let tab = scene.from.tab(&torn);
        if is_late {
            scene.drop();
        }
        scene.from.draws(&tab);
        assert_eq!(scene.tab(), below(at), "{is_late}");
        assert_eq!(others(&scene.desk), before, "{is_late}");
        if !is_late {
            scene.drop();
        }
        scene.after(1000);
        assert_eq!((place(&scene.desk, "torn"), others(&scene.desk)), (below(at).unwrap(), before), "it is let go");
    }
}

/// The window that comes up under the hand does not cover the one that is in it.
#[test]
fn a_covered_window_comes_up_below_what_is_carried() {
    let mut scene = Scene::new();
    let _over = Side::new(&scene.desk, "over", 350., ORANGE);
    let torn = scene.tear();
    let tab = scene.from.tab(&torn);
    scene.from.draws(&tab);
    point(&scene.desk, (320., 200.));
    let image = scene.after(600);
    assert_eq!(image.at(450, 120), rgba(GREEN), "it came up");
    assert_eq!(image.bounds(rgba(YELLOW)), below((320., 200.)));
}

#[test]
fn what_the_protocol_forbids_ends_the_app() {
    let manager = |code| ("xdg_toplevel_drag_manager_v1".to_owned(), code);
    let drag = |code| ("xdg_toplevel_drag_v1".to_owned(), code);

    let mut scene = Scene::new();
    let torn = scene.tear();
    scene.from.tow(&torn.source);
    assert_eq!(scene.from.app.error(), manager(0), "one for each source");

    let mut scene = Scene::new();
    let held = scene.lift();
    scene.from.tow(&held.source);
    assert_eq!(scene.from.app.error(), manager(0), "and before its drag");

    let mut scene = Scene::new();
    let torn = scene.tear();
    let tab = scene.from.tab(&torn);
    scene.from.draws(&tab);
    torn.along.attach(&scene.from.window.toplevel, 0, 0);
    assert_eq!(scene.from.app.error(), drag(0), "one window at a time");

    let mut scene = Scene::new();
    let torn = scene.tear();
    torn.along.destroy();
    // The app has forgotten the object that this is about.
    assert_eq!(scene.from.app.error().1, 1, "not before it is let go");
}

/// It can be let go everywhere, and so no place is refused.
#[test]
fn nothing_is_refused_to_a_hand_that_has_a_window_along() {
    let shapes: [(&str, &[u32], u32); 2] = [("default", &[ORANGE], 0), ("no-drop", &[WHITE], 0)];
    let mut scene = Scene::on(with_shapes(&["640x480"], &shapes));
    let shows = |scene: &Scene, color| once(&scene.desk, 1, |image| image.at(402, 202) == rgba(color));
    let torn = scene.tear();
    point(&scene.desk, TO);
    scene.to.refuses();
    shows(&scene, WHITE);
    let tab = scene.from.tab(&torn);
    scene.from.draws(&tab);
    shows(&scene, ORANGE);
}
