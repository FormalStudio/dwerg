//! Reads the catalogs in which a distribution and a Flatpak remote describe their apps, as AppStream has them in XML.

use std::{
    fs::File,
    io::{self, BufRead, BufReader},
    path::{Path, PathBuf},
};

use flate2::bufread::GzDecoder;
use quick_xml::{
    Reader, XmlVersion,
    events::{BytesStart, Event},
};
use url::Url;

use crate::{App, AppId, Block, Error, Icon, Image, Kind, Link, Release, Screenshot, archive::Bounded};

/// How deep an element can be in a component. Nothing that is read is deeper.
const DEEPEST: usize = 12;
/// The largest catalog there is, that of Flathub, has a tenth of this.
const LARGEST: u64 = 1 << 30;
/// It has four thousand components.
const MOST: usize = 100_000;
/// How many releases are kept.
const RELEASES: usize = 5;

/// An app of a catalog.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Component {
    /// It, without offers.
    pub app: App,
    /// The packages of the distribution that it is in.
    pub packages: Vec<String>,
    /// What Flatpak calls it: `app/org.gnome.Boxes/x86_64/stable`.
    pub bundle: Option<String>,
    /// Other ids that it goes by.
    pub aliases: Vec<String>,
    /// Whether Flathub knows that those who made it publish it.
    pub verified: bool,
}

/// Where the pictures are that a catalog names without a path.
#[derive(Clone, Debug)]
pub enum Icons {
    /// In a folder for each size: that of a Flatpak remote.
    Sizes(PathBuf),
    /// In one for each origin, and in those as above: that of a distribution.
    Origins(PathBuf),
}

/// Reads a catalog from a file, which can be compressed. Of the texts it takes those in the user's languages.
pub fn read(file: &Path, icons: &Icons, languages: &[String]) -> Result<Vec<Component>, Error> {
    let failed = |error: &dyn std::fmt::Display| Error::failed("AppStream", format!("{}: {error}", file.display()));
    let open = BufReader::with_capacity(1 << 16, File::open(file).map_err(|error| failed(&error))?);
    let is_packed = file.extension().is_some_and(|ending| ending == "gz");
    let components = if is_packed {
        parse(BufReader::with_capacity(1 << 16, Bounded::new(GzDecoder::new(open), LARGEST)), icons, languages)
    } else {
        parse(BufReader::with_capacity(1 << 16, Bounded::new(open, LARGEST)), icons, languages)
    };
    components.map_err(|error| failed(&error))
}

/// An element of a component with all that is in it.
#[derive(Debug, Default)]
struct Element {
    name: String,
    attributes: Vec<(String, String)>,
    parts: Vec<Part>,
}

#[derive(Debug)]
enum Part {
    Text(String),
    Element(Element),
}

impl Element {
    fn new(start: &BytesStart<'_>) -> Self {
        let text = |bytes: &[u8]| String::from_utf8_lossy(bytes).into_owned();
        let attributes = start.attributes().flatten().map(|attribute| {
            let value = attribute.normalized_value(XmlVersion::Implicit1_0);
            (text(attribute.key.as_ref()), value.map(|value| value.into_owned()).unwrap_or_default())
        });
        Self { name: text(start.name().as_ref()), attributes: attributes.collect(), parts: Vec::new() }
    }

    fn attribute(&self, name: &str) -> Option<&str> {
        self.attributes.iter().find(|(key, _)| key == name).map(|(_, value)| &**value)
    }

    fn number(&self, name: &str) -> Option<i64> {
        self.attribute(name)?.parse().ok()
    }

    fn elements(&self) -> impl Iterator<Item = &Self> {
        self.parts.iter().filter_map(|part| match part {
            Part::Element(element) => Some(element),
            Part::Text(_) => None,
        })
    }

    fn named<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a Self> {
        self.elements().filter(move |element| element.name == name)
    }

    /// All text in it, with one space for any number of them.
    fn text(&self) -> String {
        fn collect(element: &Element, text: &mut String) {
            for part in &element.parts {
                match part {
                    Part::Text(part) => text.push_str(part),
                    Part::Element(element) => collect(element, text),
                }
            }
        }
        let mut text = String::new();
        collect(self, &mut text);
        text.split_whitespace().collect::<Vec<_>>().join(" ")
    }

    /// The texts of an element that is there once.
    fn text_of(&self, name: &str) -> Option<String> {
        self.named(name).next().map(Self::text).filter(|text| !text.is_empty())
    }

    /// How good its language is, where 0 is the best. The original is good only if there is nothing else.
    fn rank(&self, languages: &[String]) -> Option<usize> {
        match self.attribute("xml:lang") {
            None => Some(languages.len()),
            Some(language) => place_of(language, languages),
        }
    }

    /// The one of these elements in the best language.
    fn best<'a>(&'a self, name: &'a str, languages: &[String]) -> Option<&'a Self> {
        let ranked = self.named(name).filter_map(|element| Some((element.rank(languages)?, element)));
        ranked.min_by_key(|(rank, _)| *rank).map(|(_, element)| element)
    }
}

/// Where a language is among the user's. It is written with a `-` or a `_`.
fn place_of(language: &str, languages: &[String]) -> Option<usize> {
    languages.iter().position(|wanted| {
        wanted
            .chars()
            .map(|c| if c == '_' { '-' } else { c })
            .eq(language.chars().map(|c| if c == '_' { '-' } else { c }))
    })
}

/// It is an error unless it is there to its end.
fn parse(from: impl BufRead, icons: &Icons, languages: &[String]) -> Result<Vec<Component>, quick_xml::Error> {
    let mut reader = Reader::from_reader(from);
    let (mut buffer, mut skipped) = (Vec::new(), Vec::new());
    let mut components = Vec::new();
    let (mut origin, mut base) = (String::new(), None);
    // The elements that are open, from the component on.
    let mut open: Vec<Element> = Vec::new();
    let wrong = |what: io::Error| quick_xml::Error::from(what);
    // How many elements around the components are open, once there were any.
    let mut around: Option<usize> = None;
    loop {
        buffer.clear();
        let event = reader.read_event_into(&mut buffer)?;
        let (start, is_empty) = match event {
            Event::Start(start) => (start, false),
            Event::Empty(start) => (start, true),
            Event::End(_) => {
                let Some(closed) = open.pop() else {
                    around = around.map(|depth| depth.saturating_sub(1));
                    continue;
                };
                match open.last_mut() {
                    Some(parent) => parent.parts.push(Part::Element(closed)),
                    None if components.len() >= MOST => return Err(wrong(io::Error::other("it has too many apps"))),
                    None => components.extend(component(&closed, &origin, base.as_deref(), icons, languages)),
                }
                continue;
            }
            Event::Text(text) => {
                if let Some(element) = open.last_mut() {
                    element.parts.push(Part::Text(text.decode().map_err(quick_xml::Error::from)?.into_owned()));
                }
                continue;
            }
            Event::CData(text) => {
                if let Some(element) = open.last_mut() {
                    element.parts.push(Part::Text(text.decode().map_err(quick_xml::Error::from)?.into_owned()));
                }
                continue;
            }
            Event::GeneralRef(reference) => {
                if let Some(element) = open.last_mut() {
                    let known = match &*reference.decode().map_err(quick_xml::Error::from)? {
                        "amp" => Some('&'),
                        "lt" => Some('<'),
                        "gt" => Some('>'),
                        "quot" => Some('"'),
                        "apos" => Some('\''),
                        _ => reference.resolve_char_ref()?,
                    };
                    element.parts.extend(known.map(|c| Part::Text(c.into())));
                }
                continue;
            }
            Event::Eof if open.is_empty() && around == Some(0) => return Ok(components),
            Event::Eof => return Err(wrong(io::ErrorKind::UnexpectedEof.into())),
            _ => continue,
        };
        let element = Element::new(&start);
        if open.is_empty() && element.name != "component" {
            if element.name == "components" {
                origin = element.attribute("origin").unwrap_or_default().to_owned();
                base = element.attribute("media_baseurl").map(str::to_owned);
            }
            around = Some(around.unwrap_or(0) + usize::from(!is_empty));
            continue;
        }
        // Most of a catalog is text in languages that nobody here reads.
        let is_foreign = element.attribute("xml:lang").is_some_and(|it| place_of(it, languages).is_none());
        if is_foreign || open.len() >= DEEPEST {
            if !is_empty {
                skipped.clear();
                reader.read_to_end_into(start.name(), &mut skipped)?;
            }
        } else if is_empty {
            if let Some(parent) = open.last_mut() {
                parent.parts.push(Part::Element(element));
            }
        } else {
            open.push(element);
        }
    }
}

fn component(it: &Element, origin: &str, base: Option<&str>, icons: &Icons, languages: &[String]) -> Option<Component> {
    let kind = match it.attribute("type").unwrap_or("generic") {
        "desktop" | "desktop-application" | "web-application" => Kind::Desktop,
        "console-application" => Kind::Console,
        "addon" => Kind::Addon,
        "generic" | "font" | "icon-theme" | "inputmethod" | "input-method" | "codec" | "driver" | "firmware" => {
            Kind::Other
        }
        // Runtimes, translations, whole systems: nothing that somebody installs for itself.
        _ => return None,
    };
    let id = it.text_of("id")?;
    let best = |name| it.best(name, languages).map(Element::text).filter(|text| !text.is_empty());
    let words = |group: &str, name: &str| -> Vec<String> {
        let groups = it.named(group).flat_map(|group| group.named(name));
        groups.map(Element::text).filter(|word| !word.is_empty()).collect()
    };
    // Whoever shows a picture opens what stands here, and a path would be a file of the user. The base names a folder, with
    // or without a slash at its end.
    let folder = base.and_then(|base| Url::parse(&format!("{}/", base.trim().trim_end_matches('/'))).ok());
    let address = |text: String| {
        if text.is_empty() {
            return None;
        }
        let url = folder.as_ref().map_or_else(|| Url::parse(&text), |folder| folder.join(&text)).ok();
        let host = url.as_ref().and_then(Url::host_str);
        if let Some(url) = url.as_ref().filter(|url| matches!(url.scheme(), "https" | "http") && host.is_some()) {
            return Some(url.to_string());
        }
        tracing::trace!("a picture is left out: {}", host.unwrap_or("not a web address"));
        None
    };
    let developer = it.named("developer").next().and_then(|it| it.best("name", languages)).map(Element::text);
    let link = |url: &Element| {
        let is_web = |url: &String| url.starts_with("https://") || url.starts_with("http://");
        let kind = url.attribute("type").unwrap_or("homepage").to_owned();
        Some(Link { kind, url: Some(url.text()).filter(is_web)? })
    };
    let provides: Vec<_> = it.named("provides").collect();
    let flatpak = it.named("bundle").find(|bundle| bundle.attribute("type") == Some("flatpak"));
    let custom = it.named("custom").chain(it.named("metadata")).flat_map(|custom| custom.named("value"));
    let mut releases: Vec<_> = it
        .named("releases")
        .flat_map(|releases| releases.named("release"))
        .filter_map(|release| self::release(release, languages))
        .collect();
    releases.sort_by_key(|release| std::cmp::Reverse(release.date));
    releases.truncate(RELEASES);
    let mut screenshots: Vec<_> = it.named("screenshots").flat_map(|all| all.named("screenshot")).collect();
    // The one to show first says so, wherever it is.
    screenshots.sort_by_key(|screenshot| screenshot.attribute("type") != Some("default"));
    let screenshot = |screenshot: &Element| {
        let mut images: Vec<_> = screenshot
            .elements()
            .filter(|image| image.name == "image" && image.rank(languages).is_some())
            .filter_map(|image| {
                Some(Image {
                    url: address(image.text())?,
                    width: image.number("width").and_then(|width| width.try_into().ok()).unwrap_or(0),
                    height: image.number("height").and_then(|height| height.try_into().ok()).unwrap_or(0),
                })
            })
            .collect();
        images.sort_by_key(|image| if image.width == 0 { u32::MAX } else { image.width });
        let caption = screenshot.best("caption", languages).map(Element::text).filter(|text| !text.is_empty());
        (!images.is_empty()).then_some(Screenshot { caption, images })
    };
    Some(Component {
        app: App {
            name: best("name").unwrap_or_else(|| id.clone()),
            summary: best("summary").unwrap_or_default(),
            description: it.best("description", languages).map(|it| blocks(it, languages)).unwrap_or_default(),
            icon: icon(it, origin, icons, &address),
            screenshots: screenshots.into_iter().filter_map(screenshot).collect(),
            categories: words("categories", "category"),
            keywords: words("keywords", "keyword"),
            developer: developer.or_else(|| best("developer_name")).filter(|name| !name.is_empty()),
            license: it.text_of("project_license"),
            links: it.named("url").filter_map(link).collect(),
            releases,
            age: it.named("content_rating").next().map(age),
            offers: Vec::new(),
            id: AppId(id.strip_suffix(".desktop").unwrap_or(&id).to_owned()),
            kind,
        },
        packages: it.named("pkgname").map(Element::text).collect(),
        bundle: flatpak.map(Element::text),
        aliases: provides.iter().flat_map(|provides| provides.named("id")).map(Element::text).collect(),
        verified: custom
            .filter(|value| value.attribute("key") == Some("flathub::verification::verified"))
            .any(|value| value.text() == "true"),
    })
}

/// The largest picture that is on the disk, else one of the web, else the name in the theme.
fn icon(it: &Element, origin: &str, icons: &Icons, address: &impl Fn(String) -> Option<String>) -> Option<Icon> {
    let of_type = |kind: &'static str| it.named("icon").filter(move |icon| icon.attribute("type") == Some(kind));
    let folder = match icons {
        Icons::Sizes(folder) => folder.clone(),
        Icons::Origins(folder) => folder.join(origin),
    };
    let mut cached: Vec<_> = of_type("cached").collect();
    cached.sort_by_key(|icon| std::cmp::Reverse(icon.number("width")));
    let file = cached.into_iter().find_map(|icon| {
        let size = icon.number("width").unwrap_or(64);
        let scale = icon.number("scale").filter(|scale| *scale > 1).map(|scale| format!("@{scale}"));
        let name = icon.text();
        // It is the name of a file and nothing else.
        let name = Path::new(&name).file_name()?.to_owned();
        let file = folder.join(format!("{size}x{size}{}", scale.unwrap_or_default())).join(name);
        file.is_file().then_some(Icon::File(file))
    });
    let web = || {
        let icons = of_type("remote").filter_map(|icon| Some((icon.number("width"), address(icon.text())?)));
        icons.max_by_key(|(width, _)| *width).map(|(_, url)| Icon::Web(url))
    };
    // Who looks a name up in the theme takes one with a slash for a file.
    let named = || of_type("stock").map(Element::text).find(|name| !name.is_empty() && !name.contains('/'));
    file.or_else(web).or_else(|| named().map(Icon::Named))
}

fn release(it: &Element, languages: &[String]) -> Option<Release> {
    Some(Release {
        version: it.attribute("version")?.to_owned(),
        date: it.number("timestamp").or_else(|| it.attribute("date").and_then(day)),
        notes: it.best("description", languages).map(|it| blocks(it, languages)).unwrap_or_default(),
    })
}

/// The seconds from 1970 to a day that is written as `2026-12-29`, with or without a time behind it.
fn day(date: &str) -> Option<i64> {
    let mut parts = date.get(..10)?.splitn(3, '-').map(|part| part.parse::<i64>().ok());
    let (year, month, day) = (parts.next()??, parts.next()??, parts.next()??);
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    // Years that begin in March have their leap day at the end.
    let (year, month) = if month > 2 { (year, month - 3) } else { (year - 1, month + 9) };
    let days = 365 * year + year.div_euclid(4) - year.div_euclid(100) + year.div_euclid(400);
    Some((days + (153 * month + 2) / 5 + day - 1 - 719_468) * 86_400)
}

/// A longer text. Its paragraphs have languages of their own in some catalogs.
fn blocks(it: &Element, languages: &[String]) -> Vec<Block> {
    // One that is not translated is not lost among those that are.
    let ranks: Vec<_> = it.elements().filter_map(|part| part.rank(languages)).collect();
    let best = ranks.into_iter().min();
    let items = |list: &Element| -> Vec<String> {
        let all: Vec<_> = list.named("li").collect();
        let best = all.iter().filter_map(|item| item.rank(languages)).min();
        let items = all.into_iter().filter(|item| item.rank(languages) == best).map(Element::text);
        items.filter(|item| !item.is_empty()).collect()
    };
    let mut blocks = Vec::new();
    for part in it.elements() {
        let block = match &*part.name {
            "p" if part.rank(languages) == best => Block::Paragraph(part.text()),
            "ul" | "ol" => Block::List { ordered: part.name == "ol", items: items(part) },
            _ => continue,
        };
        let is_empty = match &block {
            Block::Paragraph(text) => text.is_empty(),
            Block::List { items, .. } => items.is_empty(),
        };
        if !is_empty {
            blocks.push(block);
        }
    }
    if blocks.is_empty() {
        blocks.extend(Some(it.text()).filter(|text| !text.is_empty()).map(Block::Paragraph));
    }
    blocks
}

/// From what age on an app is for somebody, by what it says of itself in the Open Age Ratings Service. For each of these
/// there are the ages for `mild`, `moderate` and `intense`.
const AGES: [(&str, [u8; 3]); 27] = [
    ("violence-cartoon", [3, 4, 6]),
    ("violence-fantasy", [3, 7, 8]),
    ("violence-realistic", [4, 9, 14]),
    ("violence-bloodshed", [9, 11, 18]),
    ("violence-sexual", [18, 18, 18]),
    ("violence-worship", [13, 15, 18]),
    ("violence-desecration", [13, 15, 18]),
    ("violence-slavery", [13, 15, 18]),
    ("drugs-alcohol", [11, 13, 16]),
    ("drugs-narcotics", [12, 14, 17]),
    ("drugs-tobacco", [10, 13, 13]),
    ("sex-nudity", [12, 14, 14]),
    ("sex-themes", [13, 14, 15]),
    ("sex-prostitution", [12, 14, 18]),
    ("sex-adultery", [8, 10, 18]),
    ("sex-appearance", [10, 10, 15]),
    ("language-profanity", [8, 11, 14]),
    ("language-humor", [3, 8, 14]),
    ("language-discrimination", [9, 10, 11]),
    ("money-advertising", [7, 8, 10]),
    ("money-gambling", [7, 10, 18]),
    ("money-purchasing", [12, 14, 15]),
    ("social-chat", [4, 10, 13]),
    ("social-audio", [15, 15, 15]),
    ("social-contacts", [12, 12, 12]),
    ("social-info", [0, 13, 13]),
    ("social-location", [13, 13, 13]),
];

fn age(rating: &Element) -> u8 {
    let ages = rating.named("content_attribute").filter_map(|attribute| {
        let (_, ages) = AGES.iter().find(|(id, _)| attribute.attribute("id") == Some(id))?;
        match &*attribute.text() {
            "mild" => Some(ages[0]),
            "moderate" => Some(ages[1]),
            "intense" => Some(ages[2]),
            _ => None,
        }
    });
    ages.max().unwrap_or(0)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, reason = "a test ends at the first thing that is wrong")]

    use super::*;

    fn read_as(text: &str, languages: &[&str]) -> Vec<Component> {
        let languages: Vec<_> = languages.iter().map(|&it| it.to_owned()).collect();
        parse(text.as_bytes(), &Icons::Sizes("/nowhere".into()), &languages).unwrap()
    }

    const NOTES: &str = r#"<?xml version="1.0"?>
<components version="0.8" origin="flatpak" media_baseurl="https://media.example.org/x">
  <component type="runtime"><id>org.example.Platform</id><name>Platform</name></component>
  <component type="desktop-application" priority="1">
    <id>org.example.Notes.desktop</id>
    <name>Notes</name><name xml:lang="es">Notas</name><name xml:lang="pt-BR">Anotações</name>
    <summary>Write &amp; keep &#x201C;notes&#8221;</summary>
    <developer id="org.example"><name>Example</name></developer>
    <description><p>First <em>one</em>
      line.</p><p xml:lang="es">La primera línea.</p>
      <ul><li>Fast</li><li xml:lang="es">Rápida</li></ul></description>
    <icon type="cached" width="64" height="64">notes.png</icon>
    <icon type="remote" width="64" height="64">icons/notes.png</icon>
    <icon type="stock">org.example.Notes</icon>
    <categories><category>Office</category></categories>
    <keywords><keyword>memo</keyword><keyword xml:lang="de">Zettel</keyword></keywords>
    <url type="homepage">https://example.org</url><url type="help">javascript:alert(1)</url>
    <project_license>MIT</project_license>
    <provides><id>notes.desktop</id><binary>notes</binary></provides>
    <screenshots>
      <screenshot><image type="source" width="800" height="600">two.png</image></screenshot>
      <screenshot type="default"><caption>All notes</caption>
        <image type="source" width="1600" height="900">one.png</image>
        <image type="thumbnail" width="752" height="423">https://example.org/one-752.png</image></screenshot>
    </screenshots>
    <releases><release version="1.0" date="2024-02-29"/>
      <release version="1.1" timestamp="1797000000"><description><p>Fixes.</p></description></release></releases>
    <content_rating type="oars-1.1">
      <content_attribute id="social-chat">intense</content_attribute>
      <content_attribute id="drugs-alcohol">none</content_attribute></content_rating>
    <bundle type="flatpak" runtime="r" sdk="s">app/org.example.Notes/x86_64/stable</bundle>
    <custom><value key="flathub::verification::verified">true</value></custom>
  </component>
</components>"#;

    #[test]
    fn a_component_has_all_that_it_says_of_itself() {
        let found = read_as(NOTES, &[]);
        assert_eq!(found.len(), 1, "a runtime is no app");
        let Component { app, packages, bundle, aliases, verified } = &found[0];
        assert_eq!((app.id.0.as_str(), app.kind, app.name.as_str()), ("org.example.Notes", Kind::Desktop, "Notes"));
        assert_eq!(app.summary, "Write & keep \u{201c}notes\u{201d}");
        assert_eq!(
            app.description,
            [Block::Paragraph("First one line.".into()), Block::List { ordered: false, items: vec!["Fast".into()] }]
        );
        assert_eq!(app.icon, Some(Icon::Web("https://media.example.org/x/icons/notes.png".into())));
        assert_eq!(app.keywords, ["memo"]);
        assert_eq!(app.links, [Link { kind: "homepage".into(), url: "https://example.org".into() }]);
        assert_eq!(
            (app.developer.as_deref(), app.license.as_deref(), app.age),
            (Some("Example"), Some("MIT"), Some(13))
        );
        assert_eq!(app.screenshots[0].caption.as_deref(), Some("All notes"));
        assert_eq!(app.screenshots[0].at_least(700).unwrap().url, "https://example.org/one-752.png");
        assert_eq!(app.screenshots[0].at_least(1000).unwrap().url, "https://media.example.org/x/one.png");
        let releases: Vec<_> = app.releases.iter().map(|it| (it.version.as_str(), it.date)).collect();
        assert_eq!(releases, [("1.1", Some(1_797_000_000)), ("1.0", Some(1_709_164_800))]);
        assert_eq!((packages.len(), aliases.as_slice(), *verified), (0, &["notes.desktop".to_owned()][..], true));
        assert_eq!(bundle.as_deref(), Some("app/org.example.Notes/x86_64/stable"));
    }

    #[test]
    fn a_picture_is_on_the_web_or_is_not_there() {
        let shown = |base: &str, address: &str| {
            let text = format!(
                r#"<components{base}><component type="desktop"><id>a</id><name>A</name>
                <icon type="remote" width="64">{address}</icon><icon type="stock">a</icon>
                <screenshots><screenshot><image>{address}</image></screenshot></screenshots></component></components>"#
            );
            let app = read_as(&text, &[]).remove(0).app;
            let urls: Vec<_> = app.screenshots.into_iter().flat_map(|it| it.images).map(|it| it.url).collect();
            (app.icon, urls)
        };
        let left_out = (Some(Icon::Named("a".into())), Vec::new());
        let local =
            ["/dev/zero", "file:///etc/hostname", "data:image/png;base64,iVBORw0KGgo=", "../x.png", "x.png", ""];
        for address in local.into_iter().chain(["ftp://example.org/x.png", "file:/etc/hostname", "https://"]) {
            assert_eq!(shown("", address), left_out, "{address:?}");
        }
        for base in ["/dev", "file:///etc", "data:image/png", ""] {
            assert_eq!(shown(&format!(r#" media_baseurl="{base}""#), "zero"), left_out, "{base}");
        }
        let base = r#" media_baseurl="https://media.example.org/x/""#;
        for address in ["file:///etc/hostname", "file:/etc/hostname", "data:image/png;base64,iVBORw0KGgo=", "", "  "] {
            assert_eq!(shown(base, address), left_out, "{address:?} is not of the base");
        }
        for (base, address, url) in [
            (base, "a/1.png", "https://media.example.org/x/a/1.png"),
            (base, "../one.png", "https://media.example.org/one.png"),
            (base, " a b.png ", "https://media.example.org/x/a%20b.png"),
            (base, "HTTP://example.org/1.png", "http://example.org/1.png"),
            (r#" media_baseurl=" HTTPS://media.example.org/x ""#, "1.png", "https://media.example.org/x/1.png"),
            ("", "HTTPS://example.org/1.png", "https://example.org/1.png"),
            ("", "https://example.org/1.png", "https://example.org/1.png"),
            ("", "http://example.org/1.png", "http://example.org/1.png"),
        ] {
            assert_eq!(shown(base, address), (Some(Icon::Web(url.into())), vec![url.to_owned()]));
        }
    }

    #[test]
    fn the_sizes_of_a_picture_that_are_on_the_web_stay_without_the_others() {
        let text = r#"<components><component type="desktop"><id>a</id>
            <icon type="remote" width="128">/dev/zero</icon>
            <icon type="remote" width="64">https://example.org/64.png</icon>
            <screenshots><screenshot type="default"><image width="9">/dev/zero</image></screenshot>
            <screenshot><image width="1600">file:///etc/hostname</image>
            <image width="752">https://example.org/752.png</image><image width="100">x.png</image></screenshot>
            </screenshots></component></components>"#;
        let app = read_as(text, &[]).remove(0).app;
        assert_eq!(app.icon, Some(Icon::Web("https://example.org/64.png".into())));
        let [shot] = &app.screenshots[..] else { unreachable!("one has nothing to show: {:?}", app.screenshots) };
        let url = "https://example.org/752.png".to_owned();
        assert_eq!(shot.images, [Image { url, width: 752, height: 0 }]);
    }

    #[test]
    fn a_name_in_the_theme_is_no_path() {
        let icon = |names: &[&str]| {
            let icons: String = names.iter().map(|name| format!(r#"<icon type="stock">{name}</icon>"#)).collect();
            let text = format!(r#"<components><component type="desktop"><id>a</id>{icons}</component></components>"#);
            read_as(&text, &[]).remove(0).app.icon
        };
        assert_eq!(icon(&["/etc/logo.png"]), None);
        assert_eq!(icon(&["../../logo"]), None);
        assert_eq!(icon(&["/etc/logo.png", "org.example.Notes"]), Some(Icon::Named("org.example.Notes".into())));
    }

    #[test]
    fn texts_are_in_the_language_of_the_user_where_there_are_any() {
        let app = &read_as(NOTES, &["es_ES", "es"])[0].app;
        assert_eq!((app.name.as_str(), app.summary.starts_with("Write")), ("Notas", true));
        assert_eq!(app.description[0], Block::Paragraph("La primera línea.".into()));
        assert_eq!(app.description[1], Block::List { ordered: false, items: vec!["Rápida".into()] });
        assert_eq!(read_as(NOTES, &["pt_BR", "pt"])[0].app.name, "Anotações");
    }

    #[test]
    fn a_catalog_that_is_cut_off_anywhere_is_an_error() {
        let icons = Icons::Sizes("/nowhere".into());
        let of = |text: &[u8]| parse(text, &icons, &[]);
        assert!(of(b"<components><component type='desktop'><id>a</b>").is_err());
        assert_eq!(of(b"<components/>").unwrap(), []);
        for cut in 0..NOTES.len() {
            assert!(of(&NOTES.as_bytes()[..cut]).is_err(), "{cut}");
        }
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.xml.gz");
        let packed = crate::archive::tests::gzip(NOTES.as_bytes());
        std::fs::write(&file, &packed).unwrap();
        assert_eq!(read(&file, &icons, &[]).unwrap().len(), 1);
        for cut in [packed.len() / 2, packed.len() - 8, packed.len() - 1] {
            std::fs::write(&file, &packed[..cut]).unwrap();
            assert!(read(&file, &icons, &[]).is_err(), "{cut}");
        }
    }

    #[test]
    fn a_catalog_has_no_more_apps_than_there_can_be() {
        let icons = Icons::Sizes("/nowhere".into());
        let all = format!("<components>{}</components>", "<component><id>a</id></component>".repeat(MOST + 1));
        assert!(parse(all.as_bytes(), &icons, &[]).is_err());
    }
}
