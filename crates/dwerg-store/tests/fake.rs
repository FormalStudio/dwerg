//! The made-up store, through the whole of what an app does with one.

#![allow(clippy::unwrap_used, reason = "a test ends at the first thing that is wrong")]

use std::{
    thread,
    time::{Duration, Instant},
};

use async_io::block_on;
use dwerg_store::{
    AppId, EngineKind, Error, Event, OfferId, Phase, Question, SourceId, Store, Transaction,
    fake::{self, Behaviour},
};

fn quick() -> Behaviour {
    Behaviour { step: Duration::from_millis(1), fails: false }
}

/// The next event, which has to come some time.
fn next(transaction: &Transaction) -> Event {
    let began = Instant::now();
    loop {
        if let Ok(event) = transaction.events().try_recv() {
            return event;
        }
        assert!(began.elapsed() < Duration::from_secs(30), "nothing more is told");
        thread::sleep(Duration::from_millis(1));
    }
}

fn all(transaction: Transaction, answer: bool) -> (Vec<Phase>, Result<(), Error>) {
    let mut phases = Vec::new();
    loop {
        match next(&transaction) {
            Event::Progress(progress) if phases.last() == Some(&progress.phase) => {}
            Event::Progress(progress) => phases.push(progress.phase),
            Event::Question(id, Question::Build(scripts)) => {
                assert_eq!(scripts[0].files[0].0, "PKGBUILD");
                assert!(transaction.answer(id, answer));
            }
            Event::Question(_, question) => unreachable!("{question:?}"),
            Event::Ended(result) => return (phases, result),
        }
    }
}

fn is_installed(store: &Store, id: &str) -> bool {
    store.catalog().get(&AppId(id.into())).unwrap().installed().is_some()
}

#[test]
fn an_app_is_found_installed_and_removed() {
    let store = fake::store(quick());
    let told = store.follow();
    block_on(store.load());
    assert_eq!(told.len(), 1);
    let (found, failed) = block_on(store.search("draw"));
    assert_eq!((found[0].name.as_str(), failed.len()), ("Inkscape", 0));
    assert_eq!(store.engine_for(&found[0].offers[0].id), EngineKind::Direct);
    let (phases, result) = all(store.install(&found[0].offers[0]), true);
    assert_eq!((phases, result), (vec![Phase::Preparing, Phase::Downloading, Phase::Installing], Ok(())));
    assert!(is_installed(&store, "org.inkscape.Inkscape"));
    let offer = store.catalog().get(&AppId("org.inkscape.Inkscape".into())).unwrap().installed().unwrap().clone();
    assert_eq!(all(store.remove(&offer), true), (vec![Phase::Removing], Ok(())));
    assert!(!is_installed(&store, "org.inkscape.Inkscape"));
}

#[test]
fn a_build_waits_for_a_yes_and_a_no_ends_it() {
    let store = fake::store(quick());
    let catalog = block_on(store.load());
    let id = OfferId { source: SourceId::Aur, reference: "spotify".into() };
    let offer = catalog.with_offer(&id).unwrap().1;
    assert_eq!(all(store.install(offer), false), (vec![], Err(Error::Cancelled)));
    assert!(!is_installed(&store, "com.spotify.Client"));
    assert_eq!(all(store.install(offer), true).1, Ok(()));
    assert!(is_installed(&store, "com.spotify.Client"));
}

#[test]
fn a_transaction_is_cancelled_and_the_next_one_waits_for_its_turn() {
    let store = fake::store(Behaviour { step: Duration::from_millis(40), fails: false });
    let catalog = block_on(store.load());
    let offer = &catalog.get(&AppId("org.inkscape.Inkscape".into())).unwrap().offers[0];
    let first = store.install(offer);
    let Event::Progress(progress) = next(&first) else { unreachable!("it begins") };
    assert!(progress.can_cancel);
    let second = store.install(offer);
    let Event::Progress(progress) = next(&second) else { unreachable!("it waits") };
    assert_eq!(progress.phase, Phase::Waiting);
    assert!(first.cancel());
    assert_eq!(all(first, true).1, Err(Error::Cancelled));
    assert_eq!(all(second, true).1, Ok(()));
}

#[test]
fn updates_are_one_list_and_a_failure_is_told() {
    let store = fake::store(quick());
    block_on(store.load());
    let updates = store.updates();
    let told: Vec<_> =
        updates.iter().map(|update| (update.name.as_str(), update.to.as_deref(), update.together)).collect();
    assert_eq!(told, [("Firefox", Some("152.0-1"), true), ("linux", Some("7.0.2.arch1-1"), true)]);
    let ids: Vec<_> = updates.into_iter().map(|update| update.offer).collect();
    assert_eq!(all(store.update(&ids), true).1, Ok(()));
    assert_eq!(store.updates(), []);
    let store = fake::store(Behaviour { fails: true, ..quick() });
    let catalog = block_on(store.load());
    let offer = &catalog.get(&AppId("org.inkscape.Inkscape".into())).unwrap().offers[0];
    assert!(matches!(all(store.install(offer), true).1, Err(Error::Offline(_))));
}
