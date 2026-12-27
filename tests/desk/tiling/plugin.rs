//! A synthetic v7 desktop object supplies answers, with the compositor clock under test control.

use super::*;

const CHOSEN: &str = "tiling.layout = 'dwindle'\ntiling.plugin = 'example'";
const SPLIT: &str = "[0,0.7,1,2]";

fn questions(t: &mut Tiles) -> Vec<(u32, u32)> {
    // The provider asks at the end of the turn, after the first sync response.
    t.shell.sync();
    t.shell.sync();
    let asked = t
        .shell
        .told(&t.model)
        .into_iter()
        .filter_map(|line| {
            let fields = line.strip_prefix("LayoutQuestion { serial: ")?.strip_suffix(" }").unwrap();
            let (serial, count) = fields.split_once(", count: ").unwrap();
            Some((serial.parse().unwrap(), count.parse().unwrap()))
        })
        .collect();
    t.shell.forget();
    asked
}

fn next(t: &mut Tiles, windows: u32) -> u32 {
    let events = questions(t);
    assert_eq!(events.len(), 1, "{events:?}");
    assert_eq!(events[0].1, windows);
    events[0].0
}

fn desk() -> Tiles {
    let t = Tiles::with(&["1280x800"], CHOSEN, 2);
    t.model.layout_provider("example".into());
    t
}

#[test]
fn the_setting_and_provider_must_agree_and_an_answer_does_not_ask_again() {
    let mut t = Tiles::new(&["1280x800"], "dwindle", 2);
    t.model.layout_provider("example".into());
    assert!(questions(&mut t).is_empty());
    t.desk.control(&Command::Settings { toml: CHOSEN.into() });
    let serial = next(&mut t, 2);
    let stacking = t.desk.report().windows;
    assert_eq!(place(&t.desk, 1)[2], 640.);
    t.model.layout_answer(serial, SPLIT.into());
    assert!(questions(&mut t).is_empty());
    assert_eq!(place(&t.desk, 1)[2], 896.);
    assert_eq!(place(&t.desk, 2)[2], 384.);
    assert_eq!(t.desk.report().windows, stacking);
    t.model.layout_answer(serial, "[0,0.3,1,2]".into());
    t.model.layout_provider(String::new());
    assert!(questions(&mut t).is_empty());
    assert_eq!(place(&t.desk, 1)[2], 896.);
    t.model.layout_provider("another".into());
    assert!(questions(&mut t).is_empty());
    for layout in ["free", "scrolling"] {
        t.desk.control(&Command::Settings { toml: CHOSEN.replace("dwindle", layout) });
        t.model.layout_provider("example".into());
        assert!(questions(&mut t).is_empty());
    }
}

#[test]
fn changes_coalesce_and_only_the_latest_workspace_revision_can_move_windows() {
    let mut t = desk();
    let serial = next(&mut t, 2);
    t.open();
    t.open();
    assert!(questions(&mut t).is_empty());
    let before = t.desk.report().places;
    t.model.layout_answer(serial, SPLIT.into());
    let latest = next(&mut t, 4);
    assert_ne!(serial, latest);
    assert_eq!(before, t.desk.report().places);
    t.model.layout_answer(latest, "[0,0.5,[1,0.5,1,2],[1,0.5,3,4]]".into());
    assert!(questions(&mut t).is_empty());
    assert_eq!(place(&t.desk, 1), [0., 0., 640., 400.]);
}

#[test]
fn three_expirations_or_bad_answers_leave_dwindle_in_charge() {
    let mut t = desk();
    let first = next(&mut t, 2);
    t.desk.advance(ms(99));
    assert!(questions(&mut t).is_empty());
    t.desk.advance(ms(1));
    let second = next(&mut t, 2);
    assert_ne!(first, second);
    t.model.layout_answer(first, SPLIT.into());
    t.model.layout_answer(second, "[0,0.7,1,1]".into());
    let third = next(&mut t, 2);
    t.model.layout_answer(third, String::new());
    t.desk.advance(ms(400));
    assert!(questions(&mut t).is_empty());
    assert_eq!(place(&t.desk, 1)[2], 640.);
    t.model.layout_provider("example".into());
    next(&mut t, 2);
    t.desk.advance(ms(300));
    assert_eq!(questions(&mut t).len(), 2);
    t.open();
    assert!(questions(&mut t).is_empty());
    assert_eq!(t.desk.report().places.len(), 3);
}

#[test]
fn a_swipe_withdraws_the_question_and_a_lost_provider_cannot_leave_one_running() {
    use dwerg_test::Swipe;
    let mut t = desk();
    let first = next(&mut t, 2);
    t.desk.swipe(Swipe::Begin { fingers: 3 });
    t.model.layout_answer(first, SPLIT.into());
    t.desk.advance(ms(500));
    assert!(questions(&mut t).is_empty());
    assert_eq!(place(&t.desk, 1)[2], 640.);
    t.desk.swipe(Swipe::End { cancelled: true });
    let second = next(&mut t, 2);
    assert_ne!(first, second);
    let other = t.shell.shell.as_ref().unwrap().get_desktop(&t.shell.handle, ());
    other.layout_answer(second, SPLIT.into());
    t.model.destroy();
    t.shell.sync();
    t.desk.advance(ms(500));
    assert_eq!(place(&t.desk, 1)[2], 640.);
    t.model = other;
    assert!(questions(&mut t).is_empty());
    t.model.layout_provider("example".into());
    let third = next(&mut t, 2);
    t.model.layout_answer(third, SPLIT.into());
    assert!(questions(&mut t).is_empty());
    assert_eq!(place(&t.desk, 1)[2], 896.);
}

#[test]
fn two_workspaces_can_answer_in_reverse_order_without_changing_focus() {
    let mut t = Tiles::with(&["1280x800"], CHOSEN, 2);
    t.shell.sync();
    t.model.activate_workspace(t.next_workspace());
    t.shell.sync();
    t.rest();
    for _ in 0..3 {
        t.open();
    }
    t.rest();
    t.model.layout_provider("example".into());
    let events = questions(&mut t);
    assert_eq!(events.iter().map(|(_, count)| *count).collect::<Vec<_>>(), [2, 3]);
    let focus = t.desk.report().windows.last().unwrap().0;
    t.model.layout_answer(events[1].0, "[1,0.5,1,[0,0.5,2,3]]".into());
    t.model.layout_answer(events[0].0, SPLIT.into());
    assert!(questions(&mut t).is_empty());
    assert_eq!(place(&t.desk, 1)[2], 896.);
    assert_eq!(place(&t.desk, 3), [0., 0., 1280., 400.]);
    assert_eq!(t.desk.report().windows.last().unwrap().0, focus);
}

#[test]
fn deadlines_count_even_when_windows_keep_opening() {
    let mut t = desk();
    for count in 2..=4 {
        next(&mut t, count);
        t.open();
        t.desk.advance(ms(100));
    }
    assert!(questions(&mut t).is_empty());
}

#[test]
fn a_temporary_change_of_layout_does_not_revive_a_stalled_provider() {
    let mut t = desk();
    next(&mut t, 2);
    t.desk.advance(ms(300));
    assert_eq!(questions(&mut t).len(), 2);
    for layout in ["free", "dwindle"] {
        t.desk.control(&Command::Settings { toml: CHOSEN.replace("dwindle", layout) });
        t.answer();
        assert!(questions(&mut t).is_empty());
    }
    t.model.layout_provider("example".into());
    next(&mut t, 2);
}
