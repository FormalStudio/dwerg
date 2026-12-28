//! The players of a bus, as the shell follows them.
#![allow(clippy::unwrap_used, reason = "a test ends at the first thing that is wrong")]

use std::{
    cell::RefCell,
    os::unix::net::UnixListener,
    pin::pin,
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    task::{Context, Poll, Wake, Waker},
    time::{Duration, Instant},
};

use async_io::{Timer, block_on};
use dwerg_services::media::{self, Channels, Players, Press, Repeat};
use futures_lite::future;
use zbus::{Connection, connection::Builder};

mod players;
use players::{cider::*, *};

/// Follows the players until `test` is done with them.
fn follow<T>(there: &Bus, test: impl AsyncFnOnce(&Connection, &RefCell<Players>) -> T) -> T {
    // Nobody listens there.
    follow_with(there, 1, test)
}

/// The same with a Cider at a port.
fn follow_with<T>(there: &Bus, cider: u16, test: impl AsyncFnOnce(&Connection, &RefCell<Players>) -> T) -> T {
    let channels = Channels { runtime: Some(there.folder.path().into()), cider };
    block_on(async {
        let bus = there.connect().await;
        let players = RefCell::new(Players::default());
        let hear = |event| players.borrow_mut().hear(event, Instant::now());
        let follow = async {
            media::follow(&bus, &channels, hear).await.unwrap();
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
    media::carry_out(bus, command, |event| players.borrow_mut().hear(event, Instant::now())).await;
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
            assert_eq!(hears.recv().unwrap(), "play-pause");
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
        media::carry_out(own, command, |event| players.borrow_mut().hear(event, Instant::now())).await;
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

fn modes(players: &Players) -> (Option<bool>, Option<bool>, Option<Repeat>) {
    let player = players.current().unwrap();
    (player.liked(), player.shuffle(), player.repeat())
}

fn wants_key(players: &Players) -> bool {
    players.current().is_some_and(|player| players.wants_key(player.bus_name()))
}

fn permission(players: &Players) -> Option<bool> {
    players.current()?.wants_permission()
}

#[test]
fn cider_says_and_does_more_than_mpris() {
    let bus = Bus::start();
    let cider = Cider::start(PLAYING.title);
    follow_with(&bus, cider.1, async |own, players| {
        let (connection, hears) = bus.play("cider", PLAYING).await;
        until(players, |players| liked(players) == Some(false)).await;
        assert_eq!(modes(&players.borrow()), (Some(false), Some(false), Some(Repeat::Off)));
        assert_eq!(players.borrow().current().unwrap().apple_album().unwrap().storefront, "es");

        // It shows at once. What Cider said before is not believed any more.
        let command = players.borrow_mut().press(Press::Like, Instant::now()).unwrap();
        assert_eq!(liked(&players.borrow()), Some(true));
        media::carry_out(own, command, |event| players.borrow_mut().hear(event, Instant::now())).await;
        press(own, players, Press::Shuffle).await;
        press(own, players, Press::Repeat).await;
        assert_eq!(modes(&players.borrow()), (Some(true), Some(true), Some(Repeat::Track)));
        cider.change(|cider| assert_eq!((cider.liked, cider.shuffle, cider.repeat), (true, 1, 1)));
        assert!(hears.try_recv().is_err(), "its player was told too");

        // The user has changed it in Cider, which is heard with the next thing that happens.
        cider.change(|cider| (cider.liked, cider.repeat) = (false, 2));
        change(&connection, PAUSED).await;
        until(players, |players| players.current().unwrap().repeat() == Some(Repeat::Playlist)).await;
        assert_eq!(liked(&players.borrow()), Some(false));

        // Cider is still on the track before, and then on this one.
        cider.change(|cider| (cider.liked, cider.asked) = (true, Vec::new()));
        change(&connection, Track { title: "Moving Tide", ..PLAYING }).await;
        let is_behind = || cider.asked("/api/v1/playback/now-playing") > 2;
        while !is_behind() {
            Timer::after(Duration::from_millis(5)).await;
        }
        assert_eq!((title(&players.borrow()), liked(&players.borrow())), (Some("Moving Tide"), Some(false)));
        assert!(players.borrow_mut().press(Press::Like, Instant::now()).is_none());
        cider.change(|cider| cider.title = "Moving Tide");
        until(players, |players| liked(players) == Some(true)).await;
    });
}

#[test]
fn without_its_channel_cider_has_no_order_to_choose() {
    let bus = Bus::start();
    follow(&bus, async |_, players| {
        let named = Track { identity: "Cider", ..PLAYING };
        let (_connection, _) = bus.play("chromium.instance7", named).await;
        until(players, |players| players.current().is_some_and(|player| player.shuffle().is_none())).await;
        until(players, |players| players.current().is_some_and(|player| player.name() == "Cider")).await;
        assert_eq!(modes(&players.borrow()), (None, None, None));
        assert_eq!(permission(&players.borrow()), None);
    });
}

/// A keyring that has this key for Cider.
fn safe_with(key: &str) -> Kept {
    let attributes = [("xdg:schema", "dev.formalsnake.NowPlaying"), ("app", "cider")];
    let attributes = attributes.map(|(name, value)| (name.to_owned(), value.to_owned())).into();
    Arc::new(Mutex::new(Safe { kept: Some((attributes, key.into())), ..Safe::default() }))
}

#[test]
fn cider_is_asked_with_the_key_in_the_keyring() {
    let bus = Bus::start();
    let cider = Cider::start(PLAYING.title);
    cider.change(|cider| cider.key = Some("a key"));
    let safe = safe_with("a key");
    follow_with(&bus, cider.1, async |own, players| {
        let _keyring = keyring(&bus.address, &safe).await;
        let (_connection, _) = bus.play("cider", PLAYING).await;
        until(players, |players| liked(players).is_some()).await;
        assert_eq!(permission(&players.borrow()), None);
        press(own, players, Press::Like).await;
        assert!(cider.change(|cider| cider.liked));
        assert_eq!(safe.lock().unwrap().asked, 0);
    });
}

#[test]
fn a_locked_keyring_asks_for_its_password_only_when_the_user_connects() {
    let bus = Bus::start();
    let cider = Cider::start(PLAYING.title);
    cider.change(|cider| cider.key = Some("a key"));
    let safe = safe_with("a key");
    safe.lock().unwrap().is_locked = true;
    follow_with(&bus, cider.1, async |own, players| {
        let _keyring = keyring(&bus.address, &safe).await;
        let (_connection, _) = bus.play("cider", PLAYING).await;
        until(players, |players| permission(players) == Some(false)).await;
        assert_eq!(safe.lock().unwrap().asked, 0);

        press(own, players, Press::Connect).await;
        assert_eq!((permission(&players.borrow()), liked(&players.borrow())), (None, Some(false)));
        assert_eq!((safe.lock().unwrap().asked, cider.asked(ASK)), (1, 0), "its key is good");

        // One that it does not take any more.
        cider.change(|cider| cider.key = Some("a new key"));
        press(own, players, Press::Like).await;
        assert_eq!(permission(&players.borrow()), Some(false));
        press(own, players, Press::Connect).await;
        assert_eq!((permission(&players.borrow()), cider.asked(ASK)), (None, 1));
        assert_eq!(safe.lock().unwrap().kept.as_ref().unwrap().1, "a new key");
    });
}

#[test]
fn a_keyring_that_stays_locked_is_not_asked_for_twice() {
    let bus = Bus::start();
    let cider = Cider::start(PLAYING.title);
    cider.change(|cider| cider.key = Some("a new key"));
    let safe = safe_with("a key");
    {
        let mut safe = safe.lock().unwrap();
        (safe.is_locked, safe.is_refused) = (true, true);
    }
    follow_with(&bus, cider.1, async |own, players| {
        let _keyring = keyring(&bus.address, &safe).await;
        let (_connection, _) = bus.play("cider", PLAYING).await;
        until(players, |players| permission(players) == Some(false)).await;
        press(own, players, Press::Connect).await;
        assert_eq!((permission(&players.borrow()), liked(&players.borrow())), (None, Some(false)));
        assert_eq!((safe.lock().unwrap().asked, cider.asked(ASK)), (1, 1));
        assert_eq!(safe.lock().unwrap().kept.as_ref().unwrap().1, "a key");
    });
}

#[test]
fn cider_asks_the_user_for_permission() {
    let bus = Bus::start();
    let cider = Cider::start(PLAYING.title);
    cider.change(|cider| (cider.key, cider.asks) = (Some("a new key"), false));
    let safe = Kept::default();
    follow_with(&bus, cider.1, async |own, players| {
        let _keyring = keyring(&bus.address, &safe).await;
        let (_connection, _) = bus.play("cider", PLAYING).await;
        until(players, |players| permission(players) == Some(false)).await;
        assert_eq!(modes(&players.borrow()), (None, None, None));
        // One that is too old for that.
        assert!(!wants_key(&players.borrow()));
        press(own, players, Press::Connect).await;
        assert_eq!((permission(&players.borrow()), wants_key(&players.borrow())), (Some(false), true));

        cider.change(|cider| cider.asks = true);
        let command = players.borrow_mut().press(Press::Connect, Instant::now()).unwrap();
        assert_eq!(permission(&players.borrow()), Some(true));
        assert!(players.borrow_mut().press(Press::Connect, Instant::now()).is_none(), "it asks already");
        media::carry_out(own, command, |event| players.borrow_mut().hear(event, Instant::now())).await;
        assert_eq!((permission(&players.borrow()), liked(&players.borrow())), (None, Some(false)));
        let (attributes, key) = safe.lock().unwrap().kept.clone().unwrap();
        assert_eq!((&*attributes["app"], &*attributes["xdg:schema"]), ("cider", "dev.formalsnake.NowPlaying"));
        assert_eq!(key, "a new key");
    });
}

#[test]
fn a_key_that_the_user_has_made_opens_cider() {
    let bus = Bus::start();
    let cider = Cider::start(PLAYING.title);
    cider.change(|cider| (cider.key, cider.asks) = (Some("made by hand"), false));
    let safe = Kept::default();
    follow_with(&bus, cider.1, async |own, players| {
        let _keyring = keyring(&bus.address, &safe).await;
        let (_connection, _) = bus.play("cider", PLAYING).await;
        until(players, |players| permission(players) == Some(false)).await;
        press(own, players, Press::Connect).await;
        assert!(wants_key(&players.borrow()));
        let set = |asks: bool| {
            let mut safe = safe.lock().unwrap();
            (safe.asks_to_keep, safe.is_refused) = (asks, asks);
        };
        set(true);
        assert!(media::keep_cider_key(own, "made by hand").await.is_err(), "the user does not allow it");
        set(false);
        // It is Cider that was asked, whoever is on show by now.
        let asked = players.borrow().current().unwrap().bus_name().to_owned();
        let (_other, _) = bus.play("mock", PLAYING).await;
        players.borrow_mut().select(Some("org.mpris.MediaPlayer2.mock".into()));
        until(players, |players| players.current().is_some_and(|player| player.bus_name() != asked)).await;
        assert!(players.borrow().wants_key(&asked) && !wants_key(&players.borrow()));
        players.borrow_mut().select(Some(asked));
        media::keep_cider_key(own, "made by hand").await.unwrap();
        press(own, players, Press::Connect).await;
        assert_eq!((permission(&players.borrow()), wants_key(&players.borrow())), (None, false));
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
        let channels = Channels { runtime: Some(bus.folder.path().into()), cider: 1 };
        let mut follow = pin!(media::follow(&own, &channels, |event| {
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
