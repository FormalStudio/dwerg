//! An equirectangular time zone map. Its host supplies a native leaf for the GPUI drawing.

use std::{
    cell::Cell,
    rc::Rc,
    time::{Duration, Instant, SystemTime},
};

use dwerg_setup::{Place, Zone, Zones, map};
use nd::{native::Role, prelude::*};

/// Inside the inset the map is twice as wide as it is high.
pub fn height(width: f32) -> f32 {
    width / 2. + INSET
}

pub fn label(zone: &Zone) -> String {
    let place = if zone.note.starts_with(&zone.city) { &zone.note } else { &zone.city };
    match zone.countries.first() {
        Some(country) if country.name != *place => format!("{place}, {}", country.name),
        _ => place.clone(),
    }
}

#[derive(Clone, Debug, PartialEq, Action)]
#[action(namespace = setup, no_json)]
pub struct Move(pub i8, pub i8);

#[derive(Clone, Debug, PartialEq, Action)]
#[action(namespace = setup, no_json)]
pub struct Type(pub char);

pub(crate) fn bind_keys(cx: &mut App) {
    let context = Some("ZoneMap");
    cx.bind_keys([
        KeyBinding::new("space", nd::actions::Confirm, context),
        KeyBinding::new("left", Move(-1, 0), context),
        KeyBinding::new("right", Move(1, 0), context),
        KeyBinding::new("up", Move(0, -1), context),
        KeyBinding::new("down", Move(0, 1), context),
    ]);
    let letters = "abcdefghijklmnopqrstuvwxyz";
    cx.bind_keys(letters.char_indices().map(|(i, c)| KeyBinding::new(&letters[i..=i], Type(c), context)));
}

pub fn neighbour<'a>(zones: &'a Zones, from: Place, step: &Move) -> Option<&'a Zone> {
    let rank = |zone: &'a Zone| {
        let east = (zone.place.longitude - from.longitude + 180.).rem_euclid(360.) - 180.;
        let south = from.latitude - zone.place.latitude;
        let (x, y) = (f32::from(step.0), f32::from(step.1));
        let forward = east * x + south * y;
        let across = (east * y - south * x).abs();
        (forward > 0.).then_some((forward + 2. * across, zone))
    };
    zones.all().iter().filter_map(rank).min_by(|a, b| a.0.total_cmp(&b.0)).map(|(_, zone)| zone)
}

pub fn search(field: &Entity<TextFieldState>) -> TextField {
    search_field("city-search", field).label("Search cities and countries").placeholder("Search cities and countries")
}

pub fn results(
    zones: &Zones,
    query: &str,
    skip: &[String],
    selected: &str,
    pick: impl Fn(&SourceSelected, bool, &mut Window, &mut App) + 'static,
    cx: &App,
) -> AnyElement {
    let matches: Vec<_> = zones
        .search(query)
        .into_iter()
        .filter(|zone| !skip.contains(&zone.name))
        .map(|zone| source_node(zone.name.clone(), label(zone)))
        .collect();
    if matches.is_empty() {
        return text("No matching cities").text_color(cx.theme().text.secondary).into_any_element();
    }
    crate::results("cities", matches, Some(selected.to_owned().into()), pick)
}

pub fn detail(zones: &Zones, name: &str, now: SystemTime, hours_24: bool, cx: &App) -> AnyElement {
    let city = zones.named(name).map(label).unwrap_or_else(|| name.to_owned());
    let offset = zones.offset(name, now).ok();
    let time = offset.as_ref().map(|offset| offset.time(now, hours_24)).unwrap_or_default();
    let info =
        offset.map(|offset| format!("{} · UTC{}", offset.abbreviation, offset.difference(0))).unwrap_or_default();
    let words = v_flex()
        .flex_1()
        .min_w_0()
        .gap(px(3.))
        .child(text(city.clone()).font_weight(FontWeight::BOLD))
        .child(text(info.clone()).text_size(px(13.)).text_color(cx.theme().text.secondary));
    h_flex()
        .w_full()
        .gap(px(12.))
        .items_center()
        .min_h(px(54.))
        .px(px(4.))
        .role(Role::Status, format!("{city}, {info}, {time}"))
        .child(words)
        .child(text(time).text_size(px(22.)).font_weight(FontWeight::SEMIBOLD))
        .into_any_element()
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Event {
    Hover(Option<Place>),
    Pick(Place),
}

/// Fractions of the drawing, with a small inset so a pin at the date line stays whole.
fn project(place: Place) -> [f32; 2] {
    [(place.longitude + 180.) / 360., (90. - place.latitude) / 180.]
}

fn unproject([x, y]: [f32; 2]) -> Place {
    Place { longitude: 360. * x.clamp(0., 1.) - 180., latitude: 90. - 180. * y.clamp(0., 1.) }
}

const TRAVEL: Duration = Duration::from_millis(190);
const INSET: f32 = 12.;

#[derive(Clone, Copy, Debug, PartialEq)]
struct Band {
    place: Place,
    standard: i32,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Map {
    target: Option<Band>,
    start: Place,
    previous: Vec<(Band, f32)>,
    since: Option<Instant>,
}

impl Map {
    pub fn new(zone: &Zone, standard: i32) -> Self {
        Self {
            target: Some(Band { place: zone.place, standard }),
            start: zone.place,
            previous: Vec::new(),
            since: None,
        }
    }

    pub fn select(&mut self, zone: &Zone, standard: i32, reduced: bool) {
        let now = Instant::now();
        let target = Band { place: zone.place, standard };
        if reduced || self.target.is_none() {
            *self = Self::new(zone, standard);
        } else if self.target != Some(target) {
            (self.start, self.previous) = self.frame(now);
            self.target = Some(target);
            self.since = Some(now);
        }
    }

    fn frame(&self, now: Instant) -> (Place, Vec<(Band, f32)>) {
        let Some(target) = self.target else { return (Place::default(), Vec::new()) };
        let elapsed = self.since.map_or(TRAVEL, |start| now.saturating_duration_since(start));
        if elapsed >= TRAVEL {
            return (target.place, vec![(target, 1.)]);
        }
        let t = elapsed.as_secs_f32() / TRAVEL.as_secs_f32();
        // Critically damped, taking the short route across the date line.
        let left = (1. + 9. * t) * (-9. * t).exp();
        let end = target.place;
        let distance = (self.start.longitude - end.longitude + 180.).rem_euclid(360.) - 180.;
        let longitude = (end.longitude + distance * left + 180.).rem_euclid(360.) - 180.;
        let latitude = end.latitude + (self.start.latitude - end.latitude) * left;
        let mut bands = vec![(target, t)];
        for &(band, opacity) in &self.previous {
            if let Some((_, value)) = bands.iter_mut().find(|(old, _)| *old == band) {
                *value += opacity * (1. - t);
            } else if opacity * (1. - t) > 0.005 {
                bands.push((band, opacity * (1. - t)));
            }
        }
        (Place { latitude, longitude }, bands)
    }

    /// The GPUI part of a native widget. Use the actual painted bounds for both pointer paths.
    pub fn draw(
        &self,
        surface: Hsla,
        ink: Hsla,
        accent: Hsla,
        emit: impl Fn(Event, &mut gpui::App) + 'static,
    ) -> gpui::AnyElement {
        use gpui::{InteractiveElement as _, IntoElement as _, ParentElement as _, StatefulInteractiveElement as _};
        let area = Rc::new(Cell::new(Bounds::<Pixels>::default()));
        let painted = area.clone();
        let position = move |p: Point<Pixels>| {
            let b = area.get();
            let x = (p.x - b.left()).as_f32();
            let y = (p.y - b.top()).as_f32();
            unproject([
                (x - INSET) / (b.size.width.as_f32() - 2. * INSET),
                (y - INSET) / (b.size.height.as_f32() - 2. * INSET),
            ])
        };
        let (hover, click) = (position.clone(), position);
        let emit = Rc::new(emit);
        let (over, leave) = (emit.clone(), emit.clone());
        let this = self.clone();
        let image = gpui::canvas(
            |_, _, _| {},
            move |bounds, (), window, _| {
                painted.set(bounds);
                this.paint(bounds, surface, ink, accent, window);
            },
        )
        .size_full();
        gpui::div()
            .id("map-surface")
            .size_full()
            .on_mouse_move(move |event, _, cx| over(Event::Hover(Some(hover(event.position))), cx))
            .on_hover(move |inside, _, cx| {
                if !inside {
                    leave(Event::Hover(None), cx)
                }
            })
            .on_click(move |event, _, cx| emit(Event::Pick(click(event.position())), cx))
            .child(image)
            .into_any_element()
    }

    fn paint(&self, b: Bounds<Pixels>, surface: Hsla, ink: Hsla, accent: Hsla, window: &mut gpui::Window) {
        let now = Instant::now();
        let (pin, bands) = self.frame(now);
        if self.since.is_some_and(|start| now.duration_since(start) < TRAVEL) {
            window.request_animation_frame();
        }
        let sea = surface.blend(accent.opacity(0.10));
        let land = sea.blend(ink.opacity(0.23));
        window.paint_quad(gpui::fill(b, sea).corner_radii(px(12.)));
        let position = |place| {
            let [u, v] = project(place);
            let xy = |start: Pixels, length: Pixels, t: f32| start + px(INSET) + (length - px(2. * INSET)) * t;
            point(xy(b.left(), b.size.width, u), xy(b.top(), b.size.height, v))
        };
        let mut shape = |shape: &map::Shape, color| {
            let mut path = gpui::PathBuilder::fill();
            for ring in &shape.rings {
                if let Some((first, rest)) = ring.split_first() {
                    path.move_to(position(*first));
                    for place in rest {
                        path.line_to(position(*place));
                    }
                    path.close();
                }
            }
            if let Ok(path) = path.build() {
                window.paint_path(path, color);
            }
        };
        for coast in map::land() {
            shape(coast, land);
        }
        if bands.is_empty() {
            return;
        }
        for (band, amount) in bands {
            for part in map::band(band.place, band.standard) {
                shape(part, accent.opacity(0.54 * amount));
            }
        }
        let centre = position(pin);
        let mut dot = |r: f32, color| {
            let bounds = Bounds::new(centre - point(px(r), px(r)), size(px(2. * r), px(2. * r)));
            window.paint_quad(gpui::fill(bounds, color).corner_radii(px(r)));
        };
        dot(11., accent.opacity(0.27));
        dot(7., gpui::white());
        dot(7. - nd_adwaita::button::STROKE.as_f32(), accent);
        dot(1.75, gpui::white());
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, reason = "a failed assumption ends the test")]
    use super::*;

    #[test]
    fn points_on_either_side_of_the_date_line_and_an_island() {
        let zones = Zones::read().unwrap();
        for name in ["Pacific/Apia", "Pacific/Fiji", "Atlantic/Canary", "Asia/Kathmandu"] {
            let zone = zones.named(name).unwrap();
            assert_eq!(zones.at(unproject(project(zone.place))), Some(zone));
        }
    }

    #[test]
    fn travel_ends_and_reduced_motion_never_starts_it() {
        let zones = Zones::read().unwrap();
        let a = zones.named("Pacific/Apia").unwrap();
        let b = zones.named("Pacific/Fiji").unwrap();
        let mut map = Map::new(a, 0);
        map.select(b, 1, false);
        let start = map.since.unwrap();
        let (pin, bands) = map.frame(start + TRAVEL / 2);
        assert!(pin.longitude.abs() > 160.);
        assert_eq!(bands.len(), 2);
        assert_eq!(map.frame(start + TRAVEL).0, b.place);
        map.select(a, 0, true);
        assert_eq!(map, Map::new(a, 0));
    }
}
