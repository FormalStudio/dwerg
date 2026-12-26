//! What an app says of the things in its drag, and another of the places they go to (`dwerg_drag_items_v1`).

use dwerg_protocol::items::client::{
    dwerg_drag_item_offer_v1::DwergDragItemOfferV1, dwerg_drag_item_source_v1::DwergDragItemSourceV1,
    dwerg_drag_items_manager_v1::DwergDragItemsManagerV1,
};

use super::*;

const CONTROL_AND_SHIFT: [u32; 2] = [CTRL, SHIFT];
/// Where the two things lie on the desktop. The first is under the hand that presses at [`FROM`].
const FIRST: [f64; 4] = [80., 180., 40., 40.];
const SECOND: [f64; 4] = [20., 120., 40., 40.];

/// A drag of two things, one red and one yellow.
struct Things {
    held: Held,
    says: DwergDragItemSourceV1,
    pictures: [WlSurface; 2],
}

/// Whether something is there, but for the pixels that are only partly covered.
fn is_at(is: Option<[f64; 4]>, at: [f64; 4]) -> bool {
    is.is_some_and(|is| is.iter().zip(at).all(|(is, at)| (is - at).abs() <= 1.5))
}

impl Side {
    fn items(&self) -> DwergDragItemsManagerV1 {
        self.app.bind()
    }

    fn says(&self, source: &WlDataSource) -> DwergDragItemSourceV1 {
        self.items().get_source(source, &self.app.handle, ())
    }

    fn picture(&self, color: u32) -> WlSurface {
        let surface = self.app.surface();
        self.app.paint(&surface, (40, 40), color);
        surface.commit();
        surface
    }

    fn lifts_two(&mut self, by: &impl Proxy) -> Things {
        self.lifts_from(by, [[80., 80., 40., 40.], [20., 20., 40., 40.]])
    }

    /// Lifts two that lie in these places of the window.
    fn lifts_from(&mut self, by: &impl Proxy, at: [[f64; 4]; 2]) -> Things {
        let source = self.manager.create_data_source(&self.app.handle, ());
        source.offer(TEXT.into());
        source.set_actions(all());
        let says = self.says(&source);
        let pictures = [RED, YELLOW].map(|color| self.picture(color));
        for (picture, [x, y, width, height]) in pictures.iter().zip(at) {
            says.add_item(picture, x, y, width, height, 4.);
        }
        let icon = self.app.surface();
        self.app.sync();
        let serial = self.app.serial(by);
        self.device.start_drag(Some(&source), &self.window.surface, Some(&icon), serial);
        self.app.paint(&icon, (40, 40), PURPLE);
        icon.commit();
        self.app.sync();
        Things { held: Held { source, icon }, says, pictures }
    }

    /// The numbers of the things that are home.
    fn returned(&mut self, things: &Things) -> Vec<String> {
        self.app.sync();
        self.app.told(&things.says).into_iter().map(str::to_owned).collect()
    }

    fn redraws(&mut self, color: u32) {
        self.app.paint(&self.window.surface, (200, 200), color);
        self.window.surface.commit();
        self.app.sync();
    }
}

impl Scene {
    fn lift_two(&mut self) -> Things {
        point(&self.desk, FROM);
        button(&self.desk, LEFT, true);
        let pointer = self.from.app.pointer.clone();
        self.from.lifts_two(&pointer)
    }

    /// Lifts them and carries them over the other window, which takes them and can say more.
    fn offer_two(&mut self) -> (Things, WlDataOffer, DwergDragItemOfferV1) {
        let things = self.lift_two();
        point(&self.desk, TO);
        let offer = self.to.takes(DndAction::Copy);
        let places = self.to.items().get_offer(&offer, &self.to.app.handle, ());
        self.to.app.sync();
        self.after(1000);
        (things, offer, places)
    }

    /// Where the red and the yellow picture are.
    fn both(&self, after: u64) -> [Option<[f64; 4]>; 2] {
        let image = self.after(after);
        [RED, YELLOW].map(|color| image.bounds(rgba(color)))
    }

    fn are_at(&self, after: u64, at: [[f64; 4]; 2]) {
        let both = self.both(after);
        assert!(is_at(both[0], at[0]) && is_at(both[1], at[1]), "{both:?} and not {at:?}");
    }

    /// Whether what flies has arrived, one frame of 60 Hz after the other.
    fn until(&self, mut arrived: impl FnMut(&Self) -> bool) {
        assert!((0..120).any(|_| {
            self.after(16);
            arrived(self)
        }));
    }

    /// Whether the target gets to hear something in the next second.
    fn hears(&mut self, what: impl Fn(&Side) -> bool) -> bool {
        (0..60).any(|_| {
            self.to.app.sync();
            self.after(16);
            self.to.app.sync();
            what(&self.to)
        })
    }
}

#[test]
fn things_leave_their_places_and_gather_under_the_hand() {
    let mut scene = Scene::new();
    let _things = scene.lift_two();
    let [red, yellow] = scene.both(0);
    assert!(is_at(red, FIRST), "{red:?}");
    // It is one frame on its way already, down and to the right.
    let [x, y, ..] = yellow.unwrap();
    assert!((0. ..8.).contains(&(x - SECOND[0])) && (0. ..8.).contains(&(y - SECOND[1])), "{yellow:?}");
    let image = scene.after(0);
    assert_eq!(image.bounds(rgba(PURPLE)), None, "the one picture of all is not shown beside them");
    scene.after(1000);
    point(&scene.desk, (250., 400.));
    let [red, yellow] = scene.both(1000);
    let ([x, y, width, height], [_, _, right, bottom]) = (red.unwrap(), yellow.unwrap());
    assert!((x + width / 2. - 250.).abs() < 1.5 && (y + height / 2. - 400.).abs() < 1.5, "{red:?}");
    assert!(width > 41. && height > 41., "it is lifted: {red:?}");
    assert!(right > 40. && bottom > 40., "the second is below it and to the right: {yellow:?}");
    assert_eq!(scene.after(0).at(250, 400), rgba(RED), "the first is on top");
}

/// Its middle comes into the window and it is no larger than that, or it could hang anywhere on the desktop.
#[test]
fn a_thing_that_lies_outside_of_its_window_hangs_near_the_hand() {
    let mut scene = Scene::new();
    point(&scene.desk, FROM);
    button(&scene.desk, LEFT, true);
    let pointer = scene.from.app.pointer.clone();
    let _things = scene.from.lifts_from(&pointer, [[-5000., -5000., 900., 900.], [20., 20., 40., 40.]]);
    scene.after(1000);
    point(&scene.desk, (500., 420.));
    let [red, _] = scene.both(1000);
    assert!(is_at(red, [288., 208., 212., 212.]), "{red:?}");
}

#[test]
fn each_goes_to_its_place_and_stays_until_the_target_has_drawn_it() {
    let mut scene = Scene::new();
    let (things, offer, places) = scene.offer_two();
    scene.drop();
    let told = scene.to.drags();
    assert!(has(&told, "Drop"), "{told:?}");
    places.add_place(10., 10., 40., 40., 4.);
    scene.to.app.sync();
    let waits = scene.after(100).at(400, 200);
    assert_eq!(waits, rgba(RED), "the other has no place yet");
    places.add_place(100., 120., 80., 80., 4.);
    offer.finish();
    scene.to.app.sync();
    let there = [[310., 110., 40., 40.], [400., 220., 80., 80.]];
    scene.until(|scene| {
        let both = scene.both(0);
        is_at(both[0], there[0]) && is_at(both[1], there[1])
    });
    scene.to.app.sync();
    assert!(scene.to.app.last(&places, "Landed").is_some() || scene.both(50)[0].is_some());
    scene.until(|scene| scene.both(0) == [None, None]);
    scene.to.app.sync();
    assert_eq!(scene.to.app.told(&places), ["Landed"]);
    let told = scene.from.told(&things.held);
    assert!(has(&told, "DndFinished") && !has(&told, "Cancelled"), "{told:?}");
    assert!(scene.from.returned(&things).is_empty(), "nothing went home");
}

#[test]
fn the_pictures_go_with_the_commit_that_has_the_things() {
    let mut scene = Scene::new();
    let (_things, offer, places) = scene.offer_two();
    scene.drop();
    places.add_place(10., 10., 40., 40., 4.);
    places.add_place(100., 120., 40., 40., 4.);
    offer.finish();
    scene.to.app.sync();
    for _ in 0..200 {
        scene.after(10);
        scene.to.app.sync();
        if scene.to.app.last(&places, "Landed").is_some() {
            break;
        }
    }
    scene.are_at(0, [[310., 110., 40., 40.], [400., 220., 40., 40.]]);
    scene.to.redraws(ORANGE);
    assert_eq!(scene.both(0), [None, None], "in that very frame");
}

/// Whether the part is shown with its own commit or with the next one of its window.
#[test]
fn a_part_of_a_window_takes_them_over_with_what_it_draws_itself() {
    for waits in [false, true] {
        let mut scene = Scene::new();
        let app = &mut scene.to.app;
        let part = app.surface();
        let place = app.subcompositor.get_subsurface(&part, &scene.to.window.surface, &app.handle, ());
        if !waits {
            place.set_desync();
        }
        app.paint(&part, (200, 200), BLUE);
        part.commit();
        scene.to.window.surface.commit();
        app.sync();
        scene.after(0);
        let (_things, _offer, places) = scene.offer_two();
        scene.drop();
        places.add_place(10., 10., 40., 40., 4.);
        places.add_place(100., 120., 40., 40., 4.);
        assert!(scene.hears(|to| to.app.last(&places, "Landed").is_some()));
        scene.to.redraws(GREEN);
        scene.are_at(0, [[310., 110., 40., 40.], [400., 220., 40., 40.]]);
        scene.to.app.paint(&part, (200, 200), ORANGE);
        part.commit();
        scene.to.app.sync();
        if waits {
            assert!(scene.both(0)[0].is_some(), "nobody sees it yet");
            scene.to.window.surface.commit();
            scene.to.app.sync();
        }
        assert_eq!(scene.both(0), [None, None]);
    }
}

/// It lies nowhere, so there is one picture as in any other drag.
#[test]
fn a_drag_out_of_a_surface_that_nobody_sees_has_its_icon() {
    let mut scene = Scene::new();
    point(&scene.desk, FROM);
    button(&scene.desk, LEFT, true);
    scene.from.app.sync();
    let from = &mut scene.from;
    let source = from.manager.create_data_source(&from.app.handle, ());
    let says = from.says(&source);
    let picture = from.picture(RED);
    says.add_item(&picture, 0., 0., 40., 40., 4.);
    let (origin, icon) = (from.app.surface(), from.app.surface());
    let serial = from.app.serial(&from.app.pointer.clone());
    from.device.start_drag(Some(&source), &origin, Some(&icon), serial);
    from.app.paint(&icon, (40, 40), PURPLE);
    icon.commit();
    from.app.sync();
    let image = scene.after(1000);
    assert!(image.bounds(rgba(PURPLE)).is_some() && image.bounds(rgba(RED)).is_none());
}

#[test]
fn a_drag_without_a_picture_lands_too() {
    let mut scene = Scene::new();
    point(&scene.desk, FROM);
    button(&scene.desk, LEFT, true);
    scene.from.app.sync();
    let from = &mut scene.from;
    let source = from.manager.create_data_source(&from.app.handle, ());
    source.offer(TEXT.into());
    source.set_actions(all());
    let serial = from.app.serial(&from.app.pointer.clone());
    from.device.start_drag(Some(&source), &from.window.surface, None, serial);
    from.app.sync();
    point(&scene.desk, TO);
    let offer = scene.to.takes(DndAction::Copy);
    let places = scene.to.items().get_offer(&offer, &scene.to.app.handle, ());
    scene.to.app.sync();
    scene.drop();
    places.add_place(10., 10., 40., 40., 4.);
    assert!(scene.hears(|to| to.app.last(&places, "Landed").is_some()));
}

/// The pictures are gone then, and the apps would wait for them for good.
#[test]
fn what_is_on_its_way_when_another_drag_begins_counts_as_there() {
    let mut scene = Scene::new();
    let things = scene.lift_two();
    point(&scene.desk, (500., 420.));
    scene.after(1000);
    scene.drop();
    scene.after(100);
    assert!(scene.from.returned(&things).is_empty());
    let _held = scene.lift();
    assert_eq!(scene.from.returned(&things), ["Returned { item: 0 }", "Returned { item: 1 }"]);
    button(&scene.desk, LEFT, false);

    let mut scene = Scene::new();
    let (_things, _offer, places) = scene.offer_two();
    scene.drop();
    places.add_place(10., 10., 40., 40., 4.);
    places.add_place(100., 120., 40., 40., 4.);
    scene.to.app.sync();
    scene.after(50);
    scene.to.app.sync();
    assert!(scene.to.app.told(&places).is_empty());
    let _held = scene.lift();
    scene.to.app.sync();
    assert_eq!(scene.to.app.told(&places), ["Landed"]);
}

#[test]
fn what_is_not_taken_flies_home_and_says_so() {
    let mut scene = Scene::new();
    let things = scene.lift_two();
    point(&scene.desk, (500., 420.));
    scene.after(1000);
    // The list has scrolled.
    things.says.set_origin(1, 140., 140., 40., 40.);
    scene.from.app.sync();
    scene.drop();
    let told = scene.from.told(&things.held);
    assert!(has(&told, "Cancelled"), "{told:?}");
    let mut last = [None, None];
    let mut home = Vec::new();
    for _ in 0..200 {
        let both = scene.both(10);
        home = scene.from.returned(&things);
        if home.len() == 2 {
            last = both;
            break;
        }
    }
    assert_eq!(home, ["Returned { item: 0 }", "Returned { item: 1 }"]);
    let there = [FIRST, [140., 240., 40., 40.]];
    assert!(is_at(last[0], there[0]) && is_at(last[1], there[1]), "{last:?}");
    scene.from.redraws(BLUE);
    assert_eq!(scene.both(0), [None, None], "the app has drawn them again");
}

/// The place that one had is not in its window any more, and that of the other changes while it flies.
#[test]
fn a_thing_goes_where_its_place_is_by_now() {
    let mut scene = Scene::new();
    let things = scene.lift_two();
    point(&scene.desk, (500., 420.));
    scene.after(1000);
    things.says.set_origin(1, 0., 0., 0., 0.);
    scene.from.app.sync();
    scene.drop();
    scene.after(100);
    things.says.set_origin(0, 10., 10., 40., 40.);
    scene.from.app.sync();
    let there = [10., 110., 40., 40.];
    scene.until(|scene| is_at(scene.both(0)[0], there));
    assert_eq!(scene.both(0)[1], None);
}

#[test]
fn a_place_that_changes_without_end_keeps_nothing_in_the_air() {
    let mut scene = Scene::new();
    let things = scene.lift_two();
    point(&scene.desk, (500., 420.));
    scene.after(1000);
    scene.drop();
    for i in 0..60 {
        things.says.set_origin(0, if i % 2 == 0 { 10. } else { 150. }, 10., 40., 40.);
        scene.from.app.sync();
        scene.after(50);
    }
    assert_eq!(scene.both(0), [None, None]);
}

#[test]
fn a_marked_thing_gets_it_small_and_takes_it_in() {
    let mut scene = Scene::new();
    let (_things, offer, places) = scene.offer_two();
    let width = |scene: &Scene| scene.both(1000)[0].unwrap()[2];
    assert!(width(&scene) > 41., "it is over a view");
    places.set_target(20., 20., 60., 60.);
    scene.to.app.sync();
    assert!(width(&scene) < 26.);
    places.set_target(0., 0., 0., 0.);
    scene.to.app.sync();
    assert!(width(&scene) > 41., "it is marked no more");
    places.set_target(20., 20., 60., 60.);
    scene.to.app.sync();
    scene.after(1000);
    scene.drop();
    offer.finish();
    scene.to.app.sync();
    scene.after(100);
    let image = scene.after(0);
    assert_eq!(image.at(400, 200), rgba(GREEN), "it is on its way");
    assert!(image.at(352, 152) != rgba(GREEN), "into the thing");
    assert_eq!(scene.after(150).at(352, 152), rgba(GREEN));
}

#[test]
fn it_waits_for_a_place_for_a_while_and_for_the_user_without_an_end() {
    let mut scene = Scene::new();
    let (_things, _offer, _places) = scene.offer_two();
    scene.drop();
    assert_eq!(scene.after(190).at(400, 200), rgba(RED));
    assert_eq!(scene.after(250).at(400, 200), rgba(GREEN), "no place has come");

    let mut scene = Scene::new();
    let (things, offer, places) = scene.offer_two();
    scene.drop();
    places.hold();
    scene.to.app.sync();
    scene.to.app.forget();
    point(&scene.desk, (450., 280.));
    scene.to.app.sync();
    assert!(scene.to.app.last(&scene.to.app.pointer, "Motion").is_some(), "the pointer has a menu to go to");
    for _ in 0..15 {
        assert_eq!(scene.after(1000).at(400, 200), rgba(RED));
        scene.to.app.sync();
    }
    assert!(!has(&scene.from.told(&things.held), "Cancelled"));
    // The user has chosen to do nothing.
    offer.destroy();
    scene.to.app.sync();
    assert!(has(&scene.from.told(&things.held), "Cancelled"));
    scene.until(|scene| is_at(scene.both(0)[0], FIRST));
}

#[test]
fn hold_ends_with_a_place_or_with_its_object() {
    for has_place in [true, false] {
        let mut scene = Scene::new();
        let (_things, _offer, places) = scene.offer_two();
        scene.drop();
        places.hold();
        scene.to.app.sync();
        assert_eq!(scene.after(1000).at(400, 200), rgba(RED));
        if has_place {
            // The one place is for both, and nothing waits after it.
            places.add_place(10., 10., 40., 40., 4.);
            places.hold();
            scene.to.app.sync();
            scene.until(|scene| is_at(scene.both(0)[0], [310., 110., 40., 40.]));
        } else {
            places.destroy();
            scene.to.app.sync();
            assert_eq!(scene.after(250).at(400, 200), rgba(GREEN));
        }
    }
}

/// It would lie over what they use then for as long as the target likes.
#[test]
fn hold_ends_when_the_user_goes_somewhere_else() {
    let ways: [fn(&Scene); 2] =
        [|scene| click(scene, FROM), |scene| drop(scene.desk.control(&Command::Overview { view: 1 }))];
    for (goes, is_late) in ways.into_iter().flat_map(|goes| [(goes, false), (goes, true)]) {
        let mut scene = Scene::new();
        let (_things, _offer, places) = scene.offer_two();
        scene.drop();
        if is_late {
            goes(&scene);
        }
        places.hold();
        scene.to.app.sync();
        if !is_late {
            assert!(scene.after(1000).bounds(rgba(RED)).is_some());
            goes(&scene);
        }
        assert_eq!(scene.after(1000).bounds(rgba(RED)), None);
        places.hold();
        scene.to.app.sync();
        assert_eq!(scene.after(0).bounds(rgba(RED)), None);
    }
}

/// It has gone into the target a while ago, and the target took it for longer than it could be asked.
#[test]
fn what_is_refused_after_its_picture_is_gone_is_home_at_once() {
    for after in [1000, 30_000] {
        let mut scene = Scene::new();
        let (things, offer, _places) = scene.offer_two();
        scene.drop();
        scene.to.app.sync();
        assert_eq!(scene.both(after), [None, None]);
        assert!(scene.from.returned(&things).is_empty());
        offer.destroy();
        scene.to.app.sync();
        assert_eq!(scene.from.returned(&things), ["Returned { item: 0 }", "Returned { item: 1 }"]);
        assert!(has(&scene.from.told(&things.held), "Cancelled"));
    }
}

#[test]
fn a_target_that_hangs_while_it_holds_is_given_up() {
    let mut scene = Scene::new();
    let (things, _offer, places) = scene.offer_two();
    scene.drop();
    places.hold();
    scene.to.app.sync();
    scene.after(9000);
    // It has answered until now.
    scene.to.app.sync();
    assert!(!has(&scene.from.told(&things.held), "Cancelled"));
    scene.after(2000);
    scene.after(10_000);
    assert!(has(&scene.from.told(&things.held), "Cancelled"));
}

fn click(scene: &Scene, at: (f64, f64)) {
    point(&scene.desk, at);
    button(&scene.desk, LEFT, true);
    button(&scene.desk, LEFT, false);
}

#[test]
fn what_the_target_could_not_do_after_all_comes_back_from_where_it_lies() {
    let mut scene = Scene::new();
    let (things, offer, places) = scene.offer_two();
    scene.drop();
    places.add_place(10., 10., 40., 40., 4.);
    places.add_place(100., 120., 40., 40., 4.);
    scene.to.app.sync();
    scene.until(|scene| is_at(scene.both(0)[0], [310., 110., 40., 40.]));
    offer.destroy();
    scene.to.app.sync();
    let [x, ..] = scene.both(60)[0].expect("it is still seen");
    assert!(x < 309. && x > 80., "{x}");
    scene.until(|scene| is_at(scene.both(0)[0], FIRST));
    let returns = (0..60).any(|_| {
        scene.after(16);
        !scene.from.returned(&things).is_empty()
    });
    assert!(returns);
}

/// The app where it lands knows more than the one where it began.
#[test]
fn the_one_picture_of_a_plain_drag_flies_into_a_place_too() {
    let mut scene = Scene::new();
    let _held = scene.lift();
    point(&scene.desk, TO);
    let offer = scene.to.takes(DndAction::Copy);
    let places = scene.to.items().get_offer(&offer, &scene.to.app.handle, ());
    scene.to.app.sync();
    scene.after(1000);
    scene.drop();
    places.add_place(10., 10., 20., 20., 4.);
    scene.to.app.sync();
    scene.until(|scene| is_at(scene.picture(), [310., 110., 20., 20.]));
}

#[test]
fn the_wheel_and_the_wish_for_a_link_go_to_the_target() {
    let shapes: [(&str, &[u32], u32); 2] = [("default", &[ORANGE], 0), ("alias", &[PURPLE], 0)];
    let mut scene = Scene::on(with_shapes(&["640x480"], &shapes));
    let (_things, _offer, places) = scene.offer_two();
    scene.desk.control(&Command::Wheel { x: 0, y: 120 });
    scene.to.app.sync();
    let told = scene.to.app.told(&places).join(" ");
    assert!(told.contains("Scroll") && told.contains("VerticalScroll") && !told.contains("Horizontal"), "{told}");
    scene.to.app.forget();
    CONTROL_AND_SHIFT.into_iter().for_each(|code| key(&scene.desk, code, true));
    scene.to.app.sync();
    assert_eq!(scene.to.app.told(&places), ["Link { wanted: 1 }"]);
    assert!(scene.after(0).bounds(rgba(PURPLE)).is_some(), "the pointer says so");
    key(&scene.desk, SHIFT, false);
    scene.to.app.sync();
    assert_eq!(scene.to.app.told(&places), ["Link { wanted: 1 }", "Link { wanted: 0 }"]);
    assert!(scene.after(0).bounds(rgba(PURPLE)).is_none());
    key(&scene.desk, SHIFT, true);
    assert!(scene.after(0).bounds(rgba(PURPLE)).is_some());
    places.destroy();
    scene.to.app.sync();
    assert!(scene.after(0).bounds(rgba(PURPLE)).is_none(), "nobody would make one any more");
    CONTROL_AND_SHIFT.into_iter().for_each(|code| key(&scene.desk, code, false));
}

#[test]
fn a_picture_is_drawn_again_and_stays_when_its_surface_goes() {
    let mut scene = Scene::new();
    let things = scene.lift_two();
    scene.after(1000);
    scene.from.app.paint(&things.pictures[0], (40, 40), ORANGE);
    things.pictures[0].commit();
    scene.from.app.sync();
    assert_eq!(scene.after(0).at(100, 200), rgba(ORANGE));
    point(&scene.desk, (500., 420.));
    scene.drop();
    things.pictures.iter().for_each(WlSurface::destroy);
    things.says.destroy();
    scene.from.app.sync();
    assert!(scene.after(50).bounds(rgba(ORANGE)).is_some());
    scene.until(|scene| scene.after(0).bounds(rgba(ORANGE)).is_none());
}

#[test]
fn without_motion_they_go_out_here_and_come_in_there() {
    let mut scene = Scene::new();
    scene.desk.control(&Command::Settings { toml: "[motion]\nreduced = true".into() });
    let (_things, _offer, places) = scene.offer_two();
    scene.drop();
    places.add_place(10., 10., 40., 40., 4.);
    places.add_place(100., 120., 40., 40., 4.);
    scene.to.app.sync();
    let way = scene.after(50);
    assert!(way.at(400, 200) != rgba(RED) && way.at(400, 200) != rgba(GREEN));
    assert_eq!(way.at(330, 130), rgba(GREEN));
    scene.until(|scene| {
        let both = scene.both(0);
        is_at(both[0], [310., 110., 40., 40.]) && is_at(both[1], [400., 220., 40., 40.])
    });

    let mut scene = Scene::new();
    scene.desk.control(&Command::Settings { toml: "[motion]\nreduced = true".into() });
    let (_things, _offer, places) = scene.offer_two();
    scene.drop();
    places.add_place(10., 10., 40., 40., 4.);
    places.add_place(100., 120., 40., 40., 4.);
    scene.to.app.sync();
    scene.after(50);
    scene.to.window.toplevel.destroy();
    scene.to.app.sync();
    assert_eq!(scene.both(1000), [None, None], "their window has closed on the way");
}

#[test]
fn an_app_that_says_it_wrongly_is_ended() {
    let source = "dwerg_drag_item_source_v1";
    type Wrong = fn(&Side, &DwergDragItemSourceV1);
    let wrong: [(Wrong, &str, u32); 5] = [
        (|app, says| (0..9).for_each(|_| says.add_item(&app.picture(RED), 0., 0., 9., 9., 0.)), source, 0),
        (|app, says| says.add_item(&app.window.surface, 0., 0., 9., 9., 0.), source, 1),
        (|_, says| says.set_origin(0, 0., 0., 9., 9.), source, 2),
        (|app, says| says.add_item(&app.picture(RED), 0., 0., 0., 9., 0.), source, 3),
        (|app, says| says.add_item(&app.picture(RED), 0., 0., 9., 9., -1.), source, 3),
    ];
    let desk = Desk::start(&["640x480"]);
    for (act, of, code) in wrong {
        let mut side = Side::new(&desk, "wrong", 0., BLUE);
        let data = side.manager.create_data_source(&side.app.handle, ());
        let says = side.says(&data);
        act(&side, &says);
        assert_eq!(side.app.error(), (of.to_owned(), code));
    }

    let mut scene = Scene::new();
    let things = scene.lift_two();
    things.says.add_item(&scene.from.picture(RED), 0., 0., 9., 9., 0.);
    assert_eq!(scene.from.app.error(), (source.to_owned(), 4), "the drag has begun");

    let mut scene = Scene::new();
    let held = scene.lift();
    scene.from.says(&held.source);
    assert_eq!(scene.from.app.error(), ("dwerg_drag_items_manager_v1".to_owned(), 0));
}
