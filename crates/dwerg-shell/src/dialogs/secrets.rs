//! A connection is identified by its profile, and the signal by its SSID.

use dwerg_services::{
    agents::{About, Kind, Question},
    machine::Known,
};
use nd_adwaita::Glyph;
use nd_icons::Icon;

use crate::quick::tiles::signal_icon;

pub fn network(question: &mut Question, known: &Known) -> Glyph {
    let vpn = question.kind == Kind::Vpn;
    let fallback = if vpn {
        Glyph::symbolic(Icon::Lock, "network-vpn-symbolic")
    } else {
        Glyph::symbolic(Icon::Globe, "network-wired-symbolic")
    };
    let Some(About::Network { name, ssid, identity, enterprise, retry, .. }) = &question.about else {
        return fallback;
    };
    let wireless = ssid.as_deref().filter(|name| !name.is_empty());
    let signal = known
        .network
        .iter()
        .flat_map(|network| &network.networks)
        .filter(|one| one.visible && Some(one.ssid.as_str()) == wireless)
        .map(|one| one.signal.to_percent().as_percent())
        .reduce(f64::max);
    let name = wireless.unwrap_or(name);
    question.title = format!("Connect to “{name}”");
    let kind = match (vpn, enterprise, wireless) {
        (true, _, _) => "VPN",
        (_, true, _) => "802.1X",
        (_, _, Some(_)) => "Wi-Fi",
        _ => "Network",
    };
    let mut details = vec![kind.to_owned()];
    details.extend(identity.iter().cloned());
    details.extend(signal.map(|percent| format!("{percent:.0}% signal")));
    question.message = details.join("  ·  ");
    if *retry && question.note.is_none() {
        question.note = Some("Check the password and try again".into());
    }
    match wireless {
        Some(_) => signal.map_or(Glyph::symbolic(Icon::Globe, "network-wireless-symbolic"), signal_icon),
        None => fallback,
    }
}
