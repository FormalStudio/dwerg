//! What Appearance has that no other page has: pictures of the two styles, the accents as colours, the wallpaper as it looks,
//! and lists of what is installed.

use std::path::PathBuf;

use dwerg_settings::{Accent, Choice, Font, Kind, Record};
use nd::{
    components::media::ImageSource,
    native::Role,
    prelude::*,
    theme::{Palette, Preset, Scheme},
};
use toml::Value;

use crate::{
    Model, Put,
    control::{Now, Set, colour, hex, said},
    installed::{Family, Theme, weight},
    prefs::{self, faced},
};

/// The setting that a page shows as pictures.
pub const STYLE: &str = "appearance.style";
/// The setting with the wallpaper.
pub const WALLPAPER: &str = "appearance.wallpaper";
const DARK_WALLPAPER: &str = "appearance.wallpaper-dark";

/// Whether a setting is chosen on a page of its own, which its row opens.
pub fn has_page(record: &Record) -> bool {
    is_wallpaper(&record.key)
        || is_font(&record.key)
        || matches!(&*record.key, "appearance.icons" | "appearance.cursor")
}

/// Whether it is a wallpaper.
pub fn is_wallpaper(key: &str) -> bool {
    matches!(key, WALLPAPER | DARK_WALLPAPER)
}

/// Whether it is a font.
pub fn is_font(key: &str) -> bool {
    matches!(key, "fonts.interface" | "fonts.document" | "fonts.monospace")
}

/// The colour that an accent has, as the desktop shows it.
fn accent(value: Option<&Value>) -> Hsla {
    let name = value.and_then(Value::as_str).unwrap_or_default();
    let named = || value?.clone().try_into::<Accent>().ok();
    colour(name).unwrap_or_else(|| {
        let [red, green, blue] = named().unwrap_or(Accent::Blue).rgb();
        rgb(u32::from_be_bytes([0, red, green, blue])).into()
    })
}

impl Model {
    /// Read once when the app opens. The pictures themselves load beside the UI.
    pub(crate) fn load_wallpapers(&mut self, folder: &std::path::Path) {
        use dwerg_settings::Scheme::{Dark, Light};

        for (key, style) in [(WALLPAPER, Light), (DARK_WALLPAPER, Dark)] {
            if let Some(file) = style.wallpaper_in(folder) {
                self.wallpapers.insert(key, file);
            }
        }
    }
}

/// What is behind the windows in a style.
pub struct Backdrop {
    picture: Option<PathBuf>,
    ground: Hsla,
    is_whole: bool,
}

impl Backdrop {
    /// That of the wallpaper with a key. The dark one is the other while it has none itself.
    pub fn of(key: &str, model: &Model) -> Self {
        let own = model.now(key).filter(|_| key == DARK_WALLPAPER);
        let said = own.or_else(|| model.now(WALLPAPER)).and_then(Value::as_str).unwrap_or_default();
        let ground = || model.now("appearance.background-colour").and_then(Value::as_str).and_then(colour);
        Self {
            picture: match said {
                "" => model.wallpapers.get(key).cloned(),
                _ if said.starts_with('#') => None,
                file => Some(file.into()),
            },
            ground: colour(said).or_else(ground).unwrap_or_default(),
            is_whole: model.now("appearance.wallpaper-fit").and_then(Value::as_str) == Some("fit"),
        }
    }

    /// It, in a box with round corners that is as large as what it is in.
    pub fn draw(self, radius: Pixels, model: &Entity<Model>) -> Div {
        let picture = self.picture.map(|file| {
            let tell = |opens: bool| {
                let (model, file) = (model.clone(), file.clone());
                move |cx: &mut App| model.update(cx, |model, cx| model.sees(&file, opens, cx))
            };
            let (is_there, is_not) = (tell(true), tell(false));
            let picture = image(ImageSource::file(&file)).still().size_full().rounded(radius);
            let picture = if self.is_whole { picture.contain() } else { picture };
            picture.on_load(move |_, _, cx| is_there(cx)).on_error(move |_, _, cx| is_not(cx))
        });
        div().size_full().overflow_hidden().rounded(radius).bg(self.ground).children(picture)
    }
}

/// A wallpaper as a small picture before its name.
pub fn thumbnail(key: &str, is_narrow: bool, model: &Entity<Model>, cx: &App) -> AnyElement {
    let (width, height) = if is_narrow { (64., 38.) } else { (78., 44.) };
    let backdrop = Backdrop::of(key, model.read(cx)).draw(px(6.), model);
    div().flex_none().w(px(width)).h(px(height)).child(backdrop).into_any_element()
}

/// The two styles as pictures beside each other.
pub fn styles(now: &Now<'_>, is_narrow: bool, set: &Set, model: &Entity<Model>, cx: &App) -> AnyElement {
    let Kind::Choice(choices) = &now.record.form.kind else { return div().into_any_element() };
    let state = model.read(cx);
    let theme = cx.theme();
    let accent = accent(state.now("appearance.accent"));
    let height = if is_narrow { 110. } else { 144. };
    let pictures = choices.iter().map(|choice| {
        let is_picked = now.value.and_then(Value::as_str) == Some(choice.value);
        let is_dark = choice.value == "dark";
        let (key, scheme) = if is_dark { (DARK_WALLPAPER, Scheme::Dark) } else { (WALLPAPER, Scheme::Light) };
        let (set, value) = (set.clone(), choice.value);
        let press = std::rc::Rc::new(move |cx: &mut App| set(Ok(Some(value.into())), cx));
        let tap = press.clone();
        let button = icon_button(format!("{}={}", now.key, choice.value), Icon::Circle)
            .tooltip(choice.label)
            .checked(is_picked)
            .disabled(now.disabled)
            .on_click(move |_: &ClickEvent, _, cx| press(cx));
        let ring = div().absolute().inset_0().rounded(px(14.)).border(px(3.)).border_color(theme.accent);
        let mark = div().absolute().right(px(10.)).bottom(px(8.)).child(check(theme.accent, theme.text.on_accent, 21.));
        let face = div()
            .relative()
            .size_full()
            .child(Backdrop::of(key, state).draw(px(9.), model))
            .child(miniature(scheme, accent, height / 144.))
            .children(is_picked.then_some(mark));
        let picture = div()
            .relative()
            .w_full()
            .h(px(height + 10.))
            .children(is_picked.then_some(ring))
            .child(div().absolute().inset(px(5.)).child(faced(button, face).size_full()));
        let column = v_flex().flex_1().min_w_0().gap(px(6.)).items_center().child(picture).child(text(choice.label));
        if now.disabled { column } else { column.on_tap(move |_, _, cx| tap(cx)) }
    });
    let id = now.key.to_owned();
    h_flex().id(id).role(Role::Group, now.name.clone()).w_full().gap(px(8.)).children(pictures).into_any_element()
}

/// A check on a round ground.
fn check(ground: Hsla, ink: Hsla, size: f32) -> Div {
    let check = icon(Icon::Check, size * 0.62).text_color(ink);
    h_flex().size(px(size)).justify_center().items_center().rounded_full().bg(ground).child(check)
}

/// A window of an app in a style, drawn small. Its measures are for a picture 144 pixels high.
fn miniature(scheme: Scheme, accent: Hsla, scale: f32) -> Div {
    let of = Palette::baked_for(Preset::Adwaita, scheme);
    let at = move |x: f32, y: f32, width: f32, height: f32| {
        div().absolute().left(px(x * scale)).top(px(y * scale)).w(px(width * scale)).h(px(height * scale))
    };
    let line = |x, y, width| at(x, y, width, 4.).rounded_full().bg(of.text_primary.opacity(0.35));
    let switch = |y: f32, is_on: bool| {
        let (ground, knob) = if is_on { (accent, 10.) } else { (of.text_primary.opacity(0.25), 1.5) };
        let knob = at(knob, 1.5, 10., 10.).rounded_full().bg(gpui::white());
        at(67., y, 21.5, 13.).rounded_full().bg(ground).child(knob)
    };
    let card = at(60., 30., 94., 54.)
        .rounded(px(5. * scale))
        .bg(of.surface_raised)
        .child(line(7., 12., 41.))
        .child(switch(7.5, true))
        .child(at(0., 27., 94., 1.).bg(of.separator))
        .child(line(7., 38., 30.))
        .child(switch(33.5, false));
    let sidebar = at(0., 0., 51., 99.)
        .rounded_l(px(6. * scale))
        .bg(of.surface_sidebar)
        .child(at(4., 27., 43., 12.).rounded(px(4. * scale)).bg(of.text_primary.opacity(0.1)))
        .children([(10., 18.), (31., 34.), (45., 25.), (59., 30.), (73., 23.)].map(|(y, width)| line(6., y, width)));
    let shadow = BoxShadow {
        color: gpui::black().opacity(0.3),
        offset: point(px(0.), px(2. * scale)),
        blur_radius: px(8. * scale),
        spread_radius: px(0.),
        inset: false,
    };
    at(46., 23., 163., 99.)
        .rounded(px(6. * scale))
        .bg(of.surface)
        .shadow(vec![shadow])
        .child(sidebar)
        .child(line(92., 10., 31.))
        .child(at(147., 7., 10., 10.).rounded_full().bg(of.text_primary.opacity(0.12)))
        .child(card)
}

/// The accents as discs, and what else there is in a menu behind them.
pub fn accents(now: &Now<'_>, set: &Set, cx: &App) -> AnyElement {
    let Kind::Either(kinds) = &now.record.form.kind else { return div().into_any_element() };
    let Some(Kind::Choice(choices)) = kinds.first() else { return div().into_any_element() };
    let value = now.value.and_then(Value::as_str).unwrap_or_default();
    let own = value.starts_with('#');
    let cell = |ring: Option<Hsla>, inside: AnyElement| {
        let ring = ring.map(|ring| div().absolute().inset(px(1.)).rounded_full().border(px(2.)).border_color(ring));
        div().relative().flex_none().size(px(38.)).p(px(5.)).children(ring).child(inside)
    };
    let disc = |button: Button, colour: Hsla, is_picked: bool| {
        let ink = if colour.l > 0.72 { gpui::black() } else { gpui::white() };
        let face = div().size_full().rounded_full().bg(colour);
        let face = if is_picked { check(colour, ink, 28.) } else { face };
        let button = button.checked(is_picked).disabled(now.disabled).rounded_full();
        cell(is_picked.then_some(colour), faced(button, face).size(px(28.)).into_any_element())
    };
    let (named, others): (Vec<&Choice>, Vec<&Choice>) =
        choices.iter().partition(|choice| !matches!(choice.value, "wallpaper" | "theme"));
    let discs = named.into_iter().map(|choice| {
        let (set, to) = (set.clone(), choice.value);
        let button = icon_button(format!("{}={}", now.key, choice.value), Icon::Circle)
            .tooltip(choice.label)
            .on_click(move |_: &ClickEvent, _, cx| set(Ok(Some(to.into())), cx));
        disc(button, accent(Some(&choice.value.into())), value == choice.value)
    });
    let well = own.then(|| {
        let set = set.clone();
        let well = color_well(format!("{}-own", now.key), accent(now.value))
            .label(format!("{}, own color", now.name))
            .disabled(now.disabled)
            .on_change(move |to: &ColorChanged, _, cx| set(Ok(Some(hex(to.color).into())), cx));
        h_flex().h(px(38.)).items_center().child(well)
    });
    let source = others.iter().find(|choice| choice.value == value).map(|choice| choice.label);
    let mut items: Vec<_> = others.iter().map(|choice| (choice.label, choice.value.to_owned())).collect();
    items.push(("Choose Color…", hex(accent(now.value))));
    let key = SharedString::from(now.key.to_owned());
    let more = menu_button(format!("{}-more", now.key), Icon::Ellipsis, move |menu, _, _| {
        items.iter().fold(menu, |menu, (label, value)| menu.item(*label, Put(key.clone(), value.clone().into())))
    });
    let more = more.tooltip(source.unwrap_or("More Colors"));
    let more = match source {
        Some(_) => disc(more, accent(now.value), true),
        None => {
            let ink = cx.theme().text.primary;
            let face = h_flex().size_full().justify_center().items_center().rounded_full().bg(ink.opacity(0.08));
            let more = more.disabled(now.disabled).rounded_full();
            let more = faced(more, face.child(icon(Icon::Ellipsis, 16.).text_color(ink)));
            cell(None, more.size(px(28.)).into_any_element())
        }
    };
    let id = now.key.to_owned();
    let row = h_flex().id(id).role(Role::Group, now.name.clone()).flex_wrap().justify_end();
    row.children(discs).children(well).child(more).into_any_element()
}

/// The page of a wallpaper: how it looks, and what it is.
pub fn wallpaper_page(
    now: &Now<'_>,
    row: AnyElement,
    is_narrow: bool,
    model: &Entity<Model>,
    cx: &App,
) -> Vec<AnyElement> {
    let (width, height) = if is_narrow { (320., 180.) } else { (448., 252.) };
    let preview = Backdrop::of(now.key, model.read(cx)).draw(px(12.), model);
    let preview = h_flex().w_full().justify_center().child(div().w(px(width)).h(px(height)).child(preview));
    vec![preview.into_any_element(), prefs::group(None).rows([row]).build(cx)]
}

/// The list of the themes there are. Nothing is one of them where the setting can do without.
pub fn themes_page(now: &Now<'_>, themes: &[Theme], set: &Set, cx: &App) -> Vec<AnyElement> {
    let value = now.value.and_then(Value::as_str);
    let mut all = Vec::new();
    if now.record.default.is_none() {
        all.push((None, said(now.record, None), &[][..], None));
    }
    if let Some(value) = value.filter(|value| themes.iter().all(|theme| theme.id != *value)) {
        let help = (!themes.is_empty()).then(|| "Not installed.".to_owned());
        all.push((Some(value), value.to_owned(), &[][..], help));
    }
    all.extend(themes.iter().map(|theme| (Some(&*theme.id), theme.name.clone(), &theme.samples[..], None)));
    let surface = &cx.theme().surface;
    let card = surface.base.blend(surface.raised);
    let rows = all.into_iter().map(|(id, name, samples, help)| {
        let is_picked = id == value;
        let to = id.map(Value::from);
        let set = set.clone();
        let pick = std::rc::Rc::new(move |cx: &mut App| set(Ok(to.clone()), cx));
        let press = pick.clone();
        let button = icon_button(format!("{}={}", now.key, id.unwrap_or_default()), Icon::Check)
            .tooltip(name.clone())
            .checked(is_picked)
            .disabled(now.disabled)
            .on_click(move |_: &ClickEvent, _, cx| press(cx));
        let button = if is_picked {
            button.text_size(px(16.)).into_any_element()
        } else {
            let cover = div().size(px(3.)).bg(card);
            let face = h_flex().size_full().justify_center().items_center().child(cover);
            faced(button, face).size(px(34.)).into_any_element()
        };
        let samples = samples.iter().map(|sample| image(sample.clone()).contain().size(px(32.)));
        let row = prefs::row(format!("{}={}-row", now.key, id.unwrap_or_default()), name).help(help);
        let row = row.control(h_flex().gap(px(12.)).items_center().children(samples).child(button));
        if now.disabled { row.build(cx) } else { row.on_press(move |_, cx| pick(cx)).build(cx) }
    });
    vec![prefs::group(None).rows(rows.collect::<Vec<_>>()).build(cx)]
}

/// What a font looks like, with its style and its size to change.
pub fn font_page(now: &Now<'_>, font: &Font, families: &[Family], to: &ToFont, cx: &App) -> Vec<AnyElement> {
    let theme = cx.theme();
    let size = font.size.unwrap_or(11.);
    let is_slanted = font.style.contains("Italic") || font.style.contains("Oblique");
    let sample = text("The quick brown fox jumps over the lazy dog.")
        .font_family(font.family().to_owned())
        .font_weight(FontWeight(f32::from(weight(&font.style))))
        .text_size(px((size * 4. / 3.) as f32));
    let sample = if is_slanted { sample.italic() } else { sample };
    let sample = h_flex()
        .w_full()
        .min_h(px(72.))
        .p(px(16.))
        .justify_center()
        .items_center()
        .rounded(px(12.))
        .bg(theme.surface.raised)
        .child(sample);
    let mut styles =
        families.iter().find(|family| family.name == font.family()).map_or(Vec::new(), |family| family.styles.clone());
    // A file may have a word for the style that has none.
    let is_plain = |style: &str| ["", "regular", "normal"].contains(&&*style.to_lowercase());
    let is_it = |style: &String| *style == font.style || is_plain(style) && is_plain(&font.style);
    let at = styles.iter().position(is_it).unwrap_or_else(|| {
        styles.insert(0, font.style.clone());
        0
    });
    let labels: Vec<_> =
        styles.iter().map(|style| if style.is_empty() { "Regular" } else { style }.to_owned()).collect();
    let (of_style, of_size, before, other) = (to.clone(), to.clone(), font.clone(), font.clone());
    let style =
        select(format!("{}-style", now.key), labels).selected(at).label("Style").disabled(now.disabled).on_change(
            move |to: &SelectChanged, _, cx| {
                if let Some(style) = styles.get(to.index) {
                    of_style(Font { style: style.clone(), ..before.clone() }, cx);
                }
            },
        );
    let size = stepper(format!("{}-size", now.key), size)
        .range(4. ..=96.)
        .step(1.)
        .with_field(1)
        .label("Size")
        .disabled(now.disabled)
        .on_change(move |to: &StepperChanged, _, cx| of_size(Font { size: Some(to.value), ..other.clone() }, cx));
    let rows = [
        prefs::row(format!("{}-style-row", now.key), "Style").control(style).build(cx),
        prefs::row(format!("{}-size-row", now.key), "Size").control(size).build(cx),
    ];
    vec![sample.into_any_element(), prefs::group(None).rows(rows).build(cx)]
}

/// Takes the font that is looked at.
pub type ToFont = std::rc::Rc<dyn Fn(Font, &mut App)>;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_styles_show_their_own_picture_until_one_is_chosen() {
        let home = tempfile::tempdir().unwrap();
        let file = home.path().join("settings.toml");
        let light = home.path().join("loom-light.webp");
        let dark = home.path().join("loom-dark.webp");
        std::fs::write(&light, []).unwrap();
        std::fs::write(&dark, []).unwrap();
        let pictures = |settings: &str| {
            std::fs::write(&file, settings).unwrap();
            let (mut model, _news) = Model::open(&file, None);
            model.load_wallpapers(home.path());
            let pictures = [WALLPAPER, DARK_WALLPAPER].map(|key| Backdrop::of(key, &model).picture);
            model.writer().finish();
            pictures
        };
        assert_eq!(pictures(""), [Some(light), Some(dark)]);
        assert_eq!(pictures("appearance.wallpaper = '/day'"), [Some("/day".into()), Some("/day".into())]);
        assert_eq!(pictures("appearance.wallpaper = '#abcdee'"), [None, None]);
        assert_eq!(
            pictures("appearance.wallpaper = '#abcdee'\nappearance.wallpaper-dark = '/night'"),
            [None, Some("/night".into())]
        );
    }
}
