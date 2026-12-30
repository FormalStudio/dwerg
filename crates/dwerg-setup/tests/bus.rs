//! The services beside a bus of its own, on which some of the test's answer, and the zones of a tzdata of its own.
#![allow(clippy::unwrap_used, reason = "a test ends at the first thing that is wrong")]

use std::{
    path::Path,
    sync::{Arc, Mutex},
    time::{Duration, UNIX_EPOCH},
};

use async_io::block_on;
use dwerg_settings::keys::KeyboardLayout;
use dwerg_setup::{
    Error, Host, HostService, KeyboardService, LocaleService, LocaleSettings, Place, TimeService, TimeSettings, Zones,
};
use futures_lite::StreamExt;
use zbus::{Connection, DBusError, fdo, interface, object_server::SignalEmitter};

mod daemon;

use self::daemon::Bus;

/// What polkit says to a request.
#[derive(Clone, Copy, Default)]
enum Polkit {
    #[default]
    Allows,
    Refuses,
    HasNobodyToAsk,
}

/// What a service was asked to do, and what it says to that.
#[derive(Clone, Default)]
struct Asked {
    calls: Arc<Mutex<Vec<String>>>,
    polkit: Arc<Mutex<Polkit>>,
}

impl Asked {
    fn ask(&self, call: String, interactive: bool) -> fdo::Result<()> {
        assert!(interactive, "polkit may ask the user");
        match *self.polkit.lock().unwrap() {
            Polkit::Allows => {
                self.calls.lock().unwrap().push(call);
                Ok(())
            }
            Polkit::Refuses => Err(fdo::Error::AccessDenied("Permission denied".into())),
            Polkit::HasNobodyToAsk => {
                Err(fdo::Error::InteractiveAuthorizationRequired("Interactive authentication required.".into()))
            }
        }
    }

    fn take(&self) -> Vec<String> {
        std::mem::take(&mut self.calls.lock().unwrap())
    }

    fn answer(&self, polkit: Polkit) {
        *self.polkit.lock().unwrap() = polkit;
    }
}

#[derive(Debug, DBusError)]
#[zbus(prefix = "org.freedesktop.timedate1")]
enum TimeError {
    #[zbus(error)]
    ZBus(zbus::Error),
    AutomaticTimeSyncEnabled(String),
    #[zbus(name = "NoNTPSupport")]
    NoNtpSupport(String),
}

struct Timedated {
    asked: Asked,
    zone: String,
    ntp: bool,
    can_ntp: bool,
}

#[interface(name = "org.freedesktop.timedate1")]
impl Timedated {
    async fn set_timezone(
        &mut self,
        zone: &str,
        interactive: bool,
        #[zbus(signal_emitter)] emitter: SignalEmitter<'_>,
    ) -> fdo::Result<()> {
        if zone == "Nowhere" {
            return Err(fdo::Error::InvalidArgs("Invalid or not installed time zone 'Nowhere'".into()));
        }
        self.asked.ask(format!("zone {zone}"), interactive)?;
        self.zone = zone.into();
        self.timezone_changed(&emitter).await?;
        Ok(())
    }

    #[zbus(name = "SetNTP")]
    fn set_ntp_to(&mut self, on: bool, interactive: bool) -> Result<(), TimeError> {
        if !self.can_ntp {
            return Err(TimeError::NoNtpSupport("NTP not supported".into()));
        }
        self.asked.ask(format!("ntp {on}"), interactive).map_err(zbus::Error::from)?;
        self.ntp = on;
        Ok(())
    }

    fn set_time(&mut self, time: i64, relative: bool, interactive: bool) -> Result<(), TimeError> {
        if self.ntp {
            return Err(TimeError::AutomaticTimeSyncEnabled("Automatic time synchronization is enabled".into()));
        }
        Ok(self.asked.ask(format!("time {time} {relative}"), interactive).map_err(zbus::Error::from)?)
    }

    #[zbus(property)]
    fn timezone(&self) -> &str {
        &self.zone
    }

    #[zbus(property, name = "NTP")]
    fn ntp(&self) -> bool {
        self.ntp
    }

    #[zbus(property, name = "CanNTP")]
    fn can_ntp(&self) -> bool {
        self.can_ntp
    }

    #[zbus(property, name = "NTPSynchronized")]
    fn ntp_synchronized(&self) -> bool {
        true
    }
}

struct Localed {
    asked: Asked,
    locale: Vec<String>,
}

#[interface(name = "org.freedesktop.locale1")]
impl Localed {
    #[zbus(name = "SetLocale")]
    fn set_locale_to(&mut self, locale: Vec<String>, interactive: bool) -> fdo::Result<()> {
        self.asked.ask(locale.join(" "), interactive)?;
        self.locale = locale;
        Ok(())
    }

    #[zbus(name = "SetX11Keyboard")]
    fn set_keyboard(
        &self,
        layout: &str,
        model: &str,
        variant: &str,
        options: &str,
        convert: bool,
        interactive: bool,
    ) -> fdo::Result<()> {
        self.asked.ask(format!("{layout}|{model}|{variant}|{options}|{convert}"), interactive)
    }

    #[zbus(property)]
    fn locale(&self) -> Vec<String> {
        self.locale.clone()
    }

    #[zbus(property, name = "X11Layout")]
    fn layout(&self) -> &str {
        "es,us"
    }

    #[zbus(property, name = "X11Model")]
    fn model(&self) -> &str {
        "pc105"
    }

    #[zbus(property, name = "X11Variant")]
    fn variant(&self) -> &str {
        ",intl"
    }

    #[zbus(property, name = "X11Options")]
    fn options(&self) -> &str {
        "caps:escape"
    }
}

struct Hostnamed(Asked);

#[interface(name = "org.freedesktop.hostname1")]
impl Hostnamed {
    #[zbus(name = "SetPrettyHostname")]
    fn set_pretty(&self, name: &str, interactive: bool) -> fdo::Result<()> {
        self.0.ask(format!("pretty {name}"), interactive)
    }

    #[zbus(name = "SetStaticHostname")]
    fn set_static(&self, name: &str, interactive: bool) -> fdo::Result<()> {
        self.0.ask(format!("static {name}"), interactive)
    }

    #[zbus(property)]
    fn pretty_hostname(&self) -> &str {
        "Kyan's MacBook"
    }

    #[zbus(property)]
    fn static_hostname(&self) -> &str {
        "kyans-macbook"
    }

    #[zbus(property)]
    fn chassis(&self) -> &str {
        "laptop"
    }

    #[zbus(property)]
    fn hardware_model(&self) -> &str {
        "MacBook Pro"
    }
}

async fn timedated(bus: &Bus, asked: &Asked, ntp: bool, can_ntp: bool) -> Connection {
    let service = Timedated { asked: asked.clone(), zone: "Europe/Madrid".into(), ntp, can_ntp };
    let builder = bus.builder().serve_at("/org/freedesktop/timedate1", service).unwrap();
    builder.name("org.freedesktop.timedate1").unwrap().build().await.unwrap()
}

async fn localed(bus: &Bus, asked: &Asked, locale: &[&str]) -> Connection {
    let locale = locale.iter().map(ToString::to_string).collect();
    let service = Localed { asked: asked.clone(), locale };
    let builder = bus.builder().serve_at("/org/freedesktop/locale1", service).unwrap();
    builder.name("org.freedesktop.locale1").unwrap().build().await.unwrap()
}

#[test]
fn the_clock_is_read_and_set() {
    let (bus, asked) = (Bus::start(), Asked::default());
    block_on(async {
        let _service = timedated(&bus, &asked, true, true).await;
        let time = TimeService::new(&bus.connect().await);
        let now = TimeSettings { zone: "Europe/Madrid".into(), ntp: true, can_ntp: true, is_synchronized: true };
        assert_eq!(time.read().await.unwrap(), now);

        let mut changes = time.changes().await.unwrap();
        time.set_zone("Atlantic/Canary").await.unwrap();
        changes.next().await.unwrap();
        assert_eq!(time.read().await.unwrap().zone, "Atlantic/Canary");

        let noon = UNIX_EPOCH + Duration::from_secs(1_800_000_000);
        assert!(matches!(time.set_time(noon).await, Err(Error::SetByNetwork)));
        time.set_ntp(false).await.unwrap();
        time.set_time(noon).await.unwrap();
        assert_eq!(asked.take(), ["zone Atlantic/Canary", "ntp false", "time 1800000000000000 false"]);

        let before = time.set_time(UNIX_EPOCH - Duration::from_secs(1)).await;
        assert!(matches!(before, Err(Error::Invalid(_))), "{before:?}");
        let nowhere = time.set_zone("Nowhere").await;
        assert!(matches!(&nowhere, Err(Error::Invalid(why)) if why.contains("Nowhere")), "{nowhere:?}");
    });
}

#[test]
fn a_machine_without_network_time_says_so() {
    let (bus, asked) = (Bus::start(), Asked::default());
    block_on(async {
        let _service = timedated(&bus, &asked, false, false).await;
        let time = TimeService::new(&bus.connect().await);
        assert!(!time.read().await.unwrap().can_ntp);
        assert!(matches!(time.set_ntp(true).await, Err(Error::NoNetworkTime)));
    });
}

#[test]
fn what_the_user_refuses_is_told_from_what_nobody_can_ask() {
    let (bus, asked) = (Bus::start(), Asked::default());
    block_on(async {
        let _time = timedated(&bus, &asked, false, true).await;
        let _locale = localed(&bus, &asked, &["LANG=en_US.UTF-8"]).await;
        let here = bus.connect().await;
        let time = TimeService::new(&here);
        let keyboard = KeyboardService::new(&here);
        let us = [KeyboardLayout { layout: "us".into(), variant: String::new() }];

        asked.answer(Polkit::Refuses);
        assert!(matches!(time.set_zone("Atlantic/Canary").await, Err(Error::Refused)));
        assert!(matches!(keyboard.set(&us).await, Err(Error::Refused)));
        asked.answer(Polkit::HasNobodyToAsk);
        assert!(matches!(time.set_zone("Atlantic/Canary").await, Err(Error::NobodyAsks)));
        assert_eq!(time.read().await.unwrap().zone, "Europe/Madrid");
        assert!(asked.take().is_empty());

        let host = HostService::new(&here).read().await;
        assert!(matches!(host, Err(Error::Missing("org.freedesktop.hostname1"))), "{host:?}");
    });
}

#[test]
fn the_language_and_the_formats_are_read_and_set() {
    let (bus, asked) = (Bus::start(), Asked::default());
    block_on(async {
        let numbers = "LC_NUMERIC=nl_NL.UTF-8";
        let before = ["LANG=en_US.utf8", "LANGUAGE=en", "LC_COLLATE=C.UTF-8", numbers, "LC_TIME=en_GB.UTF-8"];
        let _service = localed(&bus, &asked, &before).await;
        let locale = LocaleService::new(&bus.connect().await);
        let of = |language: &str, formats: &str| LocaleSettings { language: language.into(), formats: formats.into() };
        assert_eq!(locale.read().await.unwrap(), of("en_US.UTF-8", "en_GB.UTF-8"));

        // Each of the formats is somebody's own, and none of them is the language.
        locale.set_language("en_US.UTF-8").await.unwrap();
        let others = format!("LC_COLLATE=C.UTF-8 {numbers} LC_TIME=en_GB.UTF-8");
        assert_eq!(asked.take(), [format!("LANG=en_US.UTF-8 LANGUAGE=en {others}")]);
        locale.set_language("es_ES.UTF-8").await.unwrap();
        assert_eq!(asked.take(), [format!("LANG=es_ES.UTF-8 {others}")]);
        assert_eq!(locale.read().await.unwrap(), of("es_ES.UTF-8", "en_GB.UTF-8"));

        let formats =
            |of: &str| format!("LC_MEASUREMENT={of} LC_MONETARY={of} LC_NUMERIC={of} LC_PAPER={of} LC_TIME={of}");
        locale.set_formats("nl_NL.UTF-8").await.unwrap();
        let expected = format!("LANG=es_ES.UTF-8 LC_COLLATE=C.UTF-8 {}", formats("nl_NL.UTF-8"));
        assert_eq!(asked.take(), [expected]);
        assert_eq!(locale.read().await.unwrap(), of("es_ES.UTF-8", "nl_NL.UTF-8"));

        locale.set_formats("es_ES.UTF-8").await.unwrap();
        assert_eq!(asked.take(), ["LANG=es_ES.UTF-8 LC_COLLATE=C.UTF-8"]);
        locale.set_language("ca_ES.UTF-8").await.unwrap();
        assert_eq!(locale.read().await.unwrap(), of("ca_ES.UTF-8", "ca_ES.UTF-8"));
    });
}

#[test]
fn the_keyboard_of_the_system_is_read_and_set() {
    let (bus, asked) = (Bus::start(), Asked::default());
    block_on(async {
        let _service = localed(&bus, &asked, &[]).await;
        let keyboard = KeyboardService::new(&bus.connect().await);
        let now = keyboard.read().await.unwrap();
        assert_eq!(now.layouts, [("es".into(), String::new()), ("us".into(), "intl".into())]);
        assert_eq!(now.options.as_deref(), Some("caps:escape"));

        let layout = |name: &str| KeyboardLayout::try_from(name.to_owned()).unwrap();
        keyboard.set(&[layout("us(intl)"), layout("es")]).await.unwrap();
        keyboard.set(&[layout("es"), layout("be")]).await.unwrap();
        assert_eq!(asked.take(), ["us,es|pc105|intl,|caps:escape|true", "es,be|pc105||caps:escape|true"]);
        for wrong in [vec![], vec![layout("es"); 5]] {
            assert!(matches!(keyboard.set(&wrong).await, Err(Error::Invalid(_))));
        }
    });
}

#[test]
fn the_names_of_the_machine_are_read_and_set() {
    let (bus, asked) = (Bus::start(), Asked::default());
    block_on(async {
        let builder = bus.builder().serve_at("/org/freedesktop/hostname1", Hostnamed(asked.clone())).unwrap();
        let _service = builder.name("org.freedesktop.hostname1").unwrap().build().await.unwrap();
        let host = HostService::new(&bus.connect().await);
        let now = Host {
            pretty: "Kyan's MacBook".into(),
            name: "kyans-macbook".into(),
            chassis: "laptop".into(),
            // This one is older and does not have it.
            vendor: String::new(),
            model: "MacBook Pro".into(),
        };
        assert_eq!(host.read().await.unwrap(), now);
        host.set_pretty("El portátil").await.unwrap();
        host.set_name("el-portatil").await.unwrap();
        assert_eq!(asked.take(), ["pretty El portátil", "static el-portatil"]);
        asked.answer(Polkit::Refuses);
        assert!(matches!(host.set_name("other").await, Err(Error::Refused)));
    });
}

/// A file of tzdata whose clocks follow a rule of POSIX's. Its table has only what counts before that, which is `first`.
fn tzif(first: (i32, bool, &str), rule: &str) -> Vec<u8> {
    let head = |types: u32, letters: u32| {
        let mut head = b"TZif2".to_vec();
        head.extend([0; 15]);
        // UT and standard marks, leap seconds, changes, types and the letters of their names.
        head.extend([0, 0, 0, 0, types, letters].into_iter().flat_map(u32::to_be_bytes));
        head
    };
    let (seconds, is_dst, name) = first;
    let mut file = Vec::new();
    // Once for readers of the first version, and once for all others.
    for _ in 0..2 {
        file.extend(head(1, name.len() as u32 + 1));
        file.extend(seconds.to_be_bytes());
        file.extend([is_dst.into(), 0]);
        file.extend(name.bytes().chain([0]));
    }
    file.extend(format!("\n{rule}\n").bytes());
    file
}

const COUNTRIES: &str = "# ISO 3166\n\
    BE\tBelgium\nBR\tBrazil\nCA\tCanada\nES\tSpain\nFR\tFrance\nIE\tIreland\nMA\tMorocco\nMX\tMexico\nNL\tNetherlands\n\
    PT\tPortugal\nRE\tRéunion\nUS\tUnited States\n";

const TABLE: &str = "#codes\tcoordinates\tTZ\tcomments\n\
    BE\t+5050+00420\tEurope/Brussels\n\
    BR\t-2332-04637\tAmerica/Sao_Paulo\tBrazil (southeast)\n\
    CA\t+4339-07923\tAmerica/Toronto\tEastern - ON & QC (most areas)\n\
    ES\t+4024-00341\tEurope/Madrid\tSpain (mainland)\n\
    ES\t+3553-00519\tAfrica/Ceuta\tCeuta, Melilla\n\
    ES\t+2806-01524\tAtlantic/Canary\tCanary Islands\n\
    FR\t+4852+00220\tEurope/Paris\n\
    IE\t+5320-00615\tEurope/Dublin\n\
    MA\t+3339-00735\tAfrica/Casablanca\n\
    MX\t+3144-10629\tAmerica/Ciudad_Juarez\tMountain Time US - Chihuahua (US border)\n\
    MX\t+1924-09909\tAmerica/Mexico_City\tCentral Mexico\n\
    NL\t+5222+00454\tEurope/Amsterdam\n\
    PT\t+3843-00908\tEurope/Lisbon\tPortugal (mainland)\n\
    PT\t+3238-01654\tAtlantic/Madeira\tMadeira Islands\n\
    PT\t+3744-02540\tAtlantic/Azores\tAzores\n\
    RE\t-2052+05528\tIndian/Reunion\n\
    US\t+404251-0740023\tAmerica/New_York\tEastern (most areas)\n\
    US\t+394421-1045903\tAmerica/Denver\tMountain (most areas)\n\
    US\t+332654-1120424\tAmerica/Phoenix\tMST - AZ (except Navajo)\n\
    US\t+340308-1181434\tAmerica/Los_Angeles\tPacific\n";

fn tzdata(folder: &Path, table: &str) -> Zones {
    let write = |name: &str, bytes: &[u8]| {
        let file = folder.join(name);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, bytes).unwrap();
    };
    write("iso3166.tab", COUNTRIES.as_bytes());
    write(table, TABLE.as_bytes());
    write(
        "tzdata.zi",
        b"# version test\nR x 1 o - O 1 0 1 S\nL America/Los_Angeles US/Pacific\nL Europe/Dublin Eire\n",
    );
    write("Europe/Madrid", &tzif((3600, false, "CET"), "CET-1CEST,M3.5.0,M10.5.0/3"));
    for name in ["Europe/Dublin", "Eire"] {
        write(name, &tzif((0, true, "GMT"), "IST-1GMT0,M10.5.0,M3.5.0/1"));
    }
    write("Africa/Casablanca", &tzif((3600, false, "+01"), "<+01>-1<+00>0,M2.3.0/3,M3.3.0/2"));
    write("UTC", &tzif((0, false, "UTC"), "UTC0"));
    write("broken", b"nothing");
    Zones::read_from(folder).unwrap()
}

#[test]
fn the_table_of_the_zones_is_read() {
    let folder = tempfile::tempdir().unwrap();
    assert!(Zones::read_from(folder.path()).is_err());
    // A system has the one table or the other.
    for table in ["zone1970.tab", "zone.tab"] {
        let zones = tzdata(folder.path(), table);
        assert_eq!(zones.all().len(), 20);
        let canary = zones.named("Atlantic/Canary").unwrap();
        assert_eq!((&*canary.city, &*canary.note), ("Canary", "Canary Islands"));
        assert_eq!((&*canary.countries[0].code, &*canary.countries[0].name), ("ES", "Spain"));
        assert!((canary.place.latitude - 28.1).abs() < 1e-3 && (canary.place.longitude + 15.4).abs() < 1e-3);
        assert_eq!(zones.named("US/Pacific").unwrap().city, "Los Angeles");
        assert_eq!(zones.named("UTC"), None);
    }
}

#[test]
fn a_zone_is_so_far_from_utc() {
    let folder = tempfile::tempdir().unwrap();
    let zones = tzdata(folder.path(), "zone.tab");
    let day = |days: u64| UNIX_EPOCH + Duration::from_secs(days * 24 * 3600);
    // The 15th of January, of March and of July 2026.
    let (january, march, july) = (day(20_468), day(20_527), day(20_649));
    let offset = |name: &str, at| {
        let offset = zones.offset(name, at).unwrap();
        (offset.seconds, offset.standard, offset.is_dst, offset.abbreviation)
    };
    assert_eq!(offset("Europe/Madrid", january), (3600, 3600, false, "CET".into()));
    assert_eq!(offset("Europe/Madrid", july), (7200, 3600, true, "CEST".into()));
    for dublin in ["Europe/Dublin", "Eire"] {
        assert_eq!(offset(dublin, january), (0, 0, false, "GMT".into()));
        assert_eq!(offset(dublin, july), (3600, 0, true, "IST".into()));
    }
    assert_eq!(offset("Africa/Casablanca", july), (3600, 3600, false, "+01".into()));
    assert_eq!(offset("Africa/Casablanca", day(20_510)), (0, 3600, false, "+00".into()));
    assert_eq!(offset("UTC", march), (0, 0, false, "UTC".into()));
    for wrong in ["", "../secret", "/etc/passwd", "Europe/Nowhere", "broken"] {
        assert!(zones.offset(wrong, july).is_err(), "{wrong}");
    }
}

#[test]
fn a_search_finds_cities_and_countries() {
    let folder = tempfile::tempdir().unwrap();
    let zones = tzdata(folder.path(), "zone.tab");
    let search = |wanted: &str| zones.search(wanted).into_iter().map(|zone| &*zone.city).collect::<Vec<_>>();
    assert_eq!(search("São p"), ["Sao Paulo"]);
    assert_eq!(search("reunion"), search("RÉUNION"));
    assert_eq!(search("spain"), ["Canary", "Ceuta", "Madrid"]);
    assert_eq!(search("spain canary"), ["Canary"]);
    assert_eq!(search("new york"), ["New York"]);
    // The city first, then the country that has it at the start of a word.
    assert_eq!(search("mexico"), ["Mexico City", "Ciudad Juarez"]);
    assert_eq!(search("adrid"), ["Madrid"]);
    assert_eq!(search("nothing like it"), [""; 0]);
    assert_eq!(search(" ").len(), 20);
}

#[test]
fn a_point_has_the_zone_of_its_country() {
    let folder = tempfile::tempdir().unwrap();
    let zones = tzdata(folder.path(), "zone.tab");
    for (place, latitude, longitude, expected) in [
        // Lisbon is nearer to Vigo than Madrid.
        ("Vigo", 42.2406, -8.7207, "Europe/Madrid"),
        ("Lisbon", 38.7223, -9.1393, "Europe/Lisbon"),
        ("Las Palmas", 28.1235, -15.4363, "Atlantic/Canary"),
        ("Amsterdam", 52.37, 4.9, "Europe/Amsterdam"),
        // Ciudad Juarez is across the river, and Phoenix nearer than Denver.
        ("El Paso", 31.7619, -106.485, "America/Denver"),
        ("Ciudad Juarez", 31.6904, -106.4245, "America/Ciudad_Juarez"),
        ("Tucson", 32.2226, -110.9747, "America/Phoenix"),
        // Ceuta is nearer to both than Madrid.
        ("Málaga", 36.7213, -4.4214, "Europe/Madrid"),
        ("Algeciras", 36.1408, -5.4562, "Europe/Madrid"),
        ("the sea west of the Canaries", 28., -22., "Atlantic/Canary"),
        ("the sea south of the Azores", 34., -28., "Atlantic/Azores"),
    ] {
        let zone = zones.at(Place { latitude, longitude }).unwrap();
        assert_eq!(zone.name, expected, "{place}");
    }
}
