//! The players of a bus, as the shell follows them.
#![allow(clippy::unwrap_used, reason = "a test ends at the first thing that is wrong")]

use std::{
    cell::RefCell,
    os::unix::net::UnixListener,
    pin::pin,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    task::{Context, Poll, Wake, Waker},
    time::{Duration, Instant},
};

use async_io::{Timer, block_on};
use dwerg_services::media::{self, Players, Press, Repeat};
use futures_lite::future;
use zbus::{Connection, connection::Builder};

mod players;
use players::*;

/// Follows the players until `test` is done with them.
fn follow<T>(there: &Bus, test: impl AsyncFnOnce(&Connection, &RefCell<Players>) -> T) -> T {
    block_on(async {
        let bus = there.connect().await;
        let players = RefCell::new(Players::default());
        let hear = |event| players.borrow_mut().hear(event, Instant::now());
        let follow = async {
            media::follow(&bus, Some(there.folder.path()), hear).await.unwrap();
            panic!("the bus is gone");
        };
        let late = async {
            Timer::after(Duration::from_secs(60)).await;
            panic!("it did not come to that: {:?}", players.borrow());
        };
        future::or(test(&bus, &players), future::or(follow, late)).await
    })
}

async fn until(players: &RefCell<Players>, is_so: impl Fn(&Players) -> bool) {
    while !is_so(&players.borrow()) {
        Timer::after(Duration::from_millis(5)).await;
    }
}

fn title(players: &Players) -> Option<&str> {
    players.current().map(media::Player::title)
}

async fn press(bus: &Connection, players: &RefCell<Players>, press: Press) {
    let command = players.borrow_mut().press(press, Instant::now()).unwrap();
    for event in media::carry_out(bus, command).await {
        players.borrow_mut().hear(event, Instant::now());
    }
}

#[test]
fn a_player_is_read_changes_and_goes() {
    let bus = Bus::start();
    follow(&bus, async |_, players| {
        let (connection, _) = bus.play("mock", PAUSED).await;
        until(players, |players| players.current().is_some_and(|player| player.name() == "Mock")).await;
        let is_at = |seconds| {
            move |players: &Players| {
                players.current().is_some_and(|player| player.position(Instant::now()).as_secs() == seconds)
            }
        };
        until(players, is_at(83)).await;
        {
            let players = players.borrow();
            let player = players.current().unwrap();
            assert_eq!((player.title(), player.artist()), ("Lanterns on the Water", "Marisol Vega"));
            assert_eq!(player.length(), Some(Duration::from_secs(227)));
            assert_eq!(player.desktop_entry(), Some("org.example.Mock"));
            assert_eq!(player.process(), Some(std::process::id()));
            assert!(!player.is_playing() && player.can_seek() && player.can_go_next() && player.can_go_previous());
        }
        change(&connection, Track { title: "Moving Tide", at: 5_000_000, ..PLAYING }).await;
        // It was asked again where it is, and the rest is as it was.
        until(players, is_at(5)).await;
        assert_eq!(title(&players.borrow()), Some("Moving Tide"));
        assert_eq!(players.borrow().current().unwrap().artist(), "Marisol Vega");
        connection.close().await.unwrap();
        until(players, |players| players.current().is_none()).await;
    });
}

#[test]
fn a_player_does_what_it_is_told() {
    let bus = Bus::start();
    block_on(async {
        // This one is there before anybody looks.
        let (_connection, hears) = bus.play("mock", PAUSED).await;
        follow(&bus, async |own, players| {
            until(players, |players| title(players).is_some()).await;
            press(own, players, Press::PlayPause).await;
            until(players, |players| players.current().unwrap().is_playing()).await;
            press(own, players, Press::Next).await;
            press(own, players, Press::Shuffle).await;
            press(own, players, Press::Seek(Duration::from_millis(60_900))).await;
            assert_eq!(
                ["next", "shuffle true", "/track/1 60900000"].map(|_| hears.recv().unwrap()),
                ["next", "shuffle true", "/track/1 60900000"]
            );
            // What it says of its place counts more than what was asked for.
            let at = |players: &Players| players.current().unwrap().position(Instant::now());
            until(players, |players| at(players) < Duration::from_millis(60_900)).await;
            assert!(at(&players.borrow()) >= Duration::from_secs(60));
        });
    });
}

#[test]
fn one_that_hangs_holds_up_no_other() {
    let bus = Bus::start();
    block_on(async {
        // It has the name, and nobody there who answers.
        let name = "org.mpris.MediaPlayer2.hangs";
        let _hangs = Builder::address(&*bus.address).unwrap().name(name).unwrap().build().await.unwrap();
        follow(&bus, async |own, players| {
            let ask = own.call_method(Some(name), PATH, None::<&str>, "Raise", &());
            let begin = Instant::now();
            let mut ask = pin!(ask);
            assert!(future::poll_once(&mut ask).await.is_none());
            let (_connection, _) = bus.play("mock", PLAYING).await;
            until(players, |players| title(players).is_some()).await;
            assert!(future::poll_once(&mut ask).await.is_none(), "it answers");
            assert!(begin.elapsed() < Duration::from_secs(20));
        });
    });
}

const SOCKET: &str = "kopuz/kopuzd.sock";
const NIGHTLY: &str = "app/moe.kopuz.kopuz.nightly/kopuzd-nightly.sock";

fn liked(players: &Players) -> Option<bool> {
    players.current()?.liked()
}

#[test]
fn kopuz_says_and_does_more_than_mpris() {
    let bus = Bus::start();
    // Another one runs beside it, and one that has crashed has left its socket behind.
    let other = Kopuz::start(&bus.folder.path().join(SOCKET), "Something Else");
    let dead = bus.folder.path().join("kopuz-nightly");
    std::fs::create_dir(&dead).unwrap();
    drop(UnixListener::bind(dead.join("kopuzd.sock")).unwrap());
    let kopuz = Kopuz::start(&bus.folder.path().join(NIGHTLY), PLAYING.title);
    let key = format!("key of {}", PLAYING.title);
    kopuz.change(|kopuz| kopuz.favorites.extend([key.clone()]));
    follow(&bus, async |own, players| {
        let (connection, _) = bus.play("kopuz_nightly", PLAYING).await;
        until(players, |players| liked(players) == Some(true)).await;
        assert_eq!(other.asked("Subscribe"), 0);
        {
            let players = players.borrow();
            let player = players.current().unwrap();
            assert_eq!((player.shuffle(), player.repeat()), (Some(false), Some(Repeat::Off)));
            assert_eq!(player.apple_album().unwrap().id, "1440833449");
        }
        press(own, players, Press::Like).await;
        press(own, players, Press::Shuffle).await;
        press(own, players, Press::Repeat).await;
        kopuz.change(|kopuz| {
            assert!(kopuz.favorites.is_empty());
            assert_eq!((kopuz.shuffle, kopuz.repeat), (true, 2));
        });
        press(own, players, Press::Shuffle).await;
        kopuz.change(|kopuz| assert!(!kopuz.shuffle));

        // It shows at once, and goes back when Kopuz does not do it.
        kopuz.change(|kopuz| kopuz.refuses = true);
        let command = players.borrow_mut().press(Press::Like, Instant::now()).unwrap();
        assert_eq!(liked(&players.borrow()), Some(true));
        for event in media::carry_out(own, command).await {
            players.borrow_mut().hear(event, Instant::now());
        }
        assert_eq!(liked(&players.borrow()), Some(false));

        // Another window of Kopuz likes it.
        kopuz.change(|kopuz| kopuz.favorites.extend([key.clone()]));
        kopuz.tell(6, &written(|change| change.enumeration(1, 4)));
        until(players, |players| liked(players) == Some(true)).await;

        // Kopuz is on the next track before its player says so. A favourite of that one is none of this one.
        kopuz.change(|kopuz| {
            kopuz.title = "Moving Tide";
            kopuz.favorites.insert("key of Moving Tide".into());
        });
        kopuz.tell(6, &written(|change| change.enumeration(1, 4)));
        let state = kopuz.0.lock().unwrap().state();
        kopuz.tell(1, &state);
        until(players, |players| liked(players) == Some(false)).await;
        assert!(players.borrow_mut().press(Press::Like, Instant::now()).is_none());
        assert_eq!(players.borrow().current().unwrap().apple_album(), None);

        // Without Kopuz' own channel there is still MPRIS, which knows no favourites.
        drop(connection);
        let (_connection, _) = bus.play("mock", PLAYING).await;
        until(players, |players| {
            players.current().is_some_and(|player| player.bus_name().ends_with(".mock") && player.shuffle().is_some())
        })
        .await;
        assert_eq!(liked(&players.borrow()), None);
    });
}

/// Counts how often what it stands for is woken.
struct Counts(AtomicUsize, Waker);

impl Wake for Counts {
    fn wake(self: Arc<Self>) {
        self.0.fetch_add(1, Ordering::Relaxed);
        self.1.wake_by_ref();
    }
}

#[test]
fn nothing_wakes_while_nothing_plays() {
    let bus = Bus::start();
    let kopuz = Kopuz::start(&bus.folder.path().join(SOCKET), PLAYING.title);
    block_on(async {
        let (connection, _) = bus.play("kopuz", PLAYING).await;
        let own = bus.connect().await;
        let players = RefCell::new(Players::default());
        let mut follow = pin!(media::follow(&own, Some(bus.folder.path()), |event| {
            players.borrow_mut().hear(event, Instant::now());
        }));
        let counts = RefCell::new(None::<Arc<Counts>>);
        let follow = std::future::poll_fn(|context| {
            let mut counts = counts.borrow_mut();
            let counts = counts.get_or_insert_with(|| Arc::new(Counts(AtomicUsize::new(0), context.waker().clone())));
            let ended = follow.as_mut().poll(&mut Context::from_waker(&Waker::from(counts.clone())));
            assert!(ended.is_pending());
            Poll::<()>::Pending
        });
        let woken = || counts.borrow().as_ref().unwrap().0.load(Ordering::Relaxed);
        let test = async {
            until(&players, |players| liked(players).is_some()).await;
            // While it plays a link that is lost is looked for again.
            kopuz.hang_up();
            until(&players, |players| liked(players).is_none()).await;
            until(&players, |players| liked(players).is_some()).await;
            assert_eq!(kopuz.asked("Subscribe"), 2);

            let mock = connection.object_server().interface::<_, Player>(PATH).await.unwrap();
            mock.get_mut().await.track = PAUSED;
            mock.get().await.playback_status_changed(mock.signal_emitter()).await.unwrap();
            until(&players, |players| !players.current().unwrap().is_playing()).await;
            kopuz.hang_up();
            until(&players, |players| liked(players).is_none()).await;
            Timer::after(Duration::from_millis(500)).await;
            let before = woken();
            // Others come and go on the bus.
            for _ in 0..3 {
                let other = Builder::address(&*bus.address).unwrap().name("org.example.Other").unwrap();
                other.build().await.unwrap().close().await.unwrap();
            }
            Timer::after(Duration::from_secs(4)).await;
            assert_eq!(woken(), before);
            assert_eq!(kopuz.asked("Subscribe"), 2);

            mock.get_mut().await.track = PLAYING;
            mock.get().await.playback_status_changed(mock.signal_emitter()).await.unwrap();
            until(&players, |players| liked(players).is_some()).await;
        };
        let late = async {
            Timer::after(Duration::from_secs(60)).await;
            panic!("it did not come to that: {:?}", players.borrow());
        };
        future::or(test, future::or(follow, late)).await;
    });
}
