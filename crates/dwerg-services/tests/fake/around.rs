//! What the machine is in: GeoClue, the clock's service, the light sensor and colord. The names are taken when a test asks
//! for them, since a service that is not there is one of the things to test.

use super::*;

pub const GEOCLUE: &str = "org.freedesktop.GeoClue2";
pub const CLOCK: &str = "org.freedesktop.timedate1";
pub const SENSOR: &str = "net.hadess.SensorProxy";
pub const COLORD: &str = "org.freedesktop.ColorManager";

const CLIENT: &str = "/org/freedesktop/GeoClue2/Client/1";
const LOCATION: &str = "/org/freedesktop/GeoClue2/Location/1";
const DEVICE: &str = "org.freedesktop.ColorManager.Device";
const NOTHING: &str = "/";

/// Where a device of colord's is, by its id.
fn device(id: &str) -> String {
    let safe = |letter: char| if letter.is_ascii_alphanumeric() { letter } else { '_' };
    format!("/org/freedesktop/ColorManager/devices/{}", id.chars().map(safe).collect::<String>())
}

impl Fake {
    /// Has a service there under this name.
    pub fn owns(&self, name: &str) {
        block_on(self.bus.request_name(name)).unwrap();
    }

    /// Ends the service of this name.
    pub fn loses(&self, name: &str) {
        assert!(block_on(self.bus.release_name(name)).unwrap(), "{name} was not there");
    }

    /// Is somewhere, which GeoClue tells whoever has asked.
    pub fn is_at(&self, latitude: f64, longitude: f64) {
        let place = props([("Latitude", value(latitude)), ("Longitude", value(longitude))]);
        self.put(LOCATION, "org.freedesktop.GeoClue2.Location", place);
        block_on(moved(&self.bus));
    }

    /// Has a clock in this zone.
    pub fn zone(&self, name: &str) {
        self.put("/org/freedesktop/timedate1", CLOCK, props([("Timezone", value(name))]));
    }

    /// The zone of that clock now.
    pub fn is_in(&self) -> String {
        let state = self.state.lock().unwrap();
        let zone = &state.table["/org/freedesktop/timedate1"][CLOCK]["Timezone"];
        <&str>::try_from(zone).unwrap().to_owned()
    }

    /// Has a sensor in this much light of this colour, or of none that it sees.
    pub fn room(&self, lux: f64, kelvin: f64) {
        let light = [
            ("HasAmbientLight", value(true)),
            ("LightLevelUnit", value("lux")),
            ("LightLevel", value(lux)),
            ("ColorTemperature", value(kelvin)),
        ];
        self.put("/net/hadess/SensorProxy", SENSOR, props(light));
    }

    /// The user gives a display this profile in another program.
    pub fn gives_profile(&self, id: &str, file: &str) {
        let profile = format!("/org/freedesktop/ColorManager/profiles/{}", self.number());
        self.put(&profile, "org.freedesktop.ColorManager.Profile", props([("Filename", value(file))]));
        self.put(&device(id), DEVICE, props([("Profiles", value(vec![path(&profile)]))]));
        block_on(tell(&self.bus, &device(id), DEVICE, "Changed", &()));
    }
}

async fn moved(bus: &Connection) {
    tell(bus, CLIENT, "org.freedesktop.GeoClue2.Client", "LocationUpdated", &(path(NOTHING), path(LOCATION))).await;
}

/// Answers what is for one of these. Says whether it was.
pub(super) async fn answer(
    bus: &Connection,
    state: &Mutex<State>,
    message: &Message,
    interface: &str,
    member: &str,
) -> bool {
    let (header, body) = (message.header(), message.body());
    let ask = |what: String| state.lock().unwrap().asked.send(what).unwrap_or_default();
    macro_rules! reply {
        ($body:expr) => {
            bus.reply(&header, $body).await.unwrap()
        };
    }
    match (interface, member) {
        ("org.freedesktop.GeoClue2.Manager", "CreateClient") => reply!(&path(CLIENT)),
        ("org.freedesktop.GeoClue2.Manager", "DeleteClient") => {
            ask("leaves GeoClue".into());
            reply!(&());
        }
        ("org.freedesktop.GeoClue2.Client", "Start") => {
            reply!(&());
            let is_known = state.lock().unwrap().table.contains_key(LOCATION);
            if is_known {
                moved(bus).await;
            }
        }
        (CLOCK, "SetTimezone") => {
            let (zone, asks): (String, bool) = body.deserialize().unwrap();
            put(bus, state, "/org/freedesktop/timedate1", CLOCK, props([("Timezone", value(&*zone))])).await;
            ask(format!("zone {zone}{}", if asks { ", with a question" } else { "" }));
            reply!(&());
        }
        (SENSOR, "ClaimLight" | "ReleaseLight") => {
            ask(member.into());
            reply!(&());
        }
        ("org.freedesktop.UPower.PowerProfiles", "HoldProfile") => {
            let (profile, _, id): (String, String, String) = body.deserialize().unwrap();
            ask(format!("{id} holds {profile}"));
            reply!(&7_u32);
        }
        ("org.freedesktop.UPower.PowerProfiles", "ReleaseProfile") => {
            ask(format!("lets go of {}", body.deserialize::<u32>().unwrap()));
            reply!(&());
        }
        (COLORD, "FindDeviceById") => {
            let at = device(&body.deserialize::<String>().unwrap());
            let is_known = state.lock().unwrap().table.contains_key(&at);
            if !is_known {
                let error = "org.freedesktop.ColorManager.NotFound";
                bus.reply_error(&header, error, &"no such device").await.unwrap();
                return true;
            }
            reply!(&path(&at));
        }
        (COLORD, "CreateDevice") => {
            let (id, scope, _): (String, String, HashMap<String, String>) = body.deserialize().unwrap();
            put(bus, state, &device(&id), DEVICE, props([("Profiles", value(Vec::<OwnedObjectPath>::new()))])).await;
            ask(format!("{scope} {id}"));
            reply!(&path(&device(&id)));
        }
        _ => return false,
    }
    true
}
