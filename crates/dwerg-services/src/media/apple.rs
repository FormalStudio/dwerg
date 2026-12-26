//! The moving cover of an album, from what the web player of Apple Music asks for. None of it is documented.

use std::{
    collections::HashSet,
    fs, io,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, SystemTime},
};

use serde_json::Value;
use url::Url;

use super::AppleAlbum;

const SITE: &str = "https://music.apple.com";

/// The widest that is taken, and the most bytes of an answer.
const WIDEST: u32 = 768;
const MOST_BYTES: u64 = 64 * 1024 * 1024;

const PATIENCE: Duration = Duration::from_secs(20);

/// How long a file is kept.
const KEPT: Duration = Duration::from_secs(30 * 24 * 60 * 60);

/// An album to look for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Album {
    /// Who made it.
    pub artist: String,
    /// Its name.
    pub name: String,
    /// The same at Apple Music, if the player knows it. Else it is searched for by name.
    pub known: Option<AppleAlbum>,
}

/// Why it is not known whether there is one.
#[derive(Debug, thiserror::Error)]
pub enum NoAnswer {
    /// The web did not answer, or refused.
    #[error("{0}")]
    Web(#[from] ureq::Error),
    /// The answer is not what it was when this was written.
    #[error("Apple Music answers in another way: {0}")]
    Other(&'static str),
    /// It could not be written down.
    #[error("{0}")]
    File(#[from] io::Error),
    /// The user has turned it off meanwhile.
    #[error("moving covers are off")]
    Off,
}

/// Gets an address, with a token where one is needed.
type Get = Box<dyn Fn(&str, Option<&str>) -> Result<Vec<u8>, ureq::Error> + Send>;

/// Looks for moving covers, and keeps those it has found in a folder.
pub struct Apple {
    folder: PathBuf,
    /// The albums that have none.
    misses: HashSet<String>,
    token: Option<String>,
    get: Get,
    is_on: Arc<AtomicBool>,
}

impl Apple {
    /// What it finds goes into this folder, from which it takes what is old. It asks for nothing more as soon as `is_on` is
    /// false, in the middle of a search as well.
    pub fn new(folder: PathBuf, is_on: Arc<AtomicBool>) -> Self {
        match prune(&folder) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => tracing::warn!("old moving covers stay: {error}"),
            _ => {}
        }
        let agent = ureq::Agent::config_builder().timeout_global(Some(PATIENCE)).user_agent("Mozilla/5.0").build();
        let agent = agent.new_agent();
        let get = move |address: &str, token: Option<&str>| {
            let mut asks = agent.get(address);
            if let Some(token) = token {
                asks = asks.header("Authorization", format!("Bearer {token}")).header("Origin", SITE);
            }
            asks.call()?.into_body().into_with_config().limit(MOST_BYTES).read_to_vec()
        };
        Self { folder, misses: HashSet::new(), token: None, get: Box::new(get), is_on }
    }

    /// The file with the moving cover of an album, or none when it has none. It blocks, for a minute or more where the web
    /// is slow.
    pub fn find(&mut self, album: &Album) -> Result<Option<PathBuf>, NoAnswer> {
        let key = key(&album.artist, &album.name);
        let file = self.folder.join(format!("{key}.mp4"));
        if file.exists() {
            return Ok(Some(file));
        }
        let miss = format!("{key} {}", album.known.as_ref().map_or("", |known| &known.id));
        if self.misses.contains(&miss) {
            return Ok(None);
        }
        let Some(video) = self.look_up(album)? else {
            self.misses.insert(miss);
            return Ok(None);
        };
        let bytes = self.ask(&video, None)?;
        write(&file, &bytes)?;
        Ok(Some(file))
    }

    fn look_up(&mut self, album: &Album) -> Result<Option<String>, NoAnswer> {
        let mut master = match &album.known {
            Some(known) => self.video_of(known)?,
            None => None,
        };
        if master.is_none()
            && let Some(id) = self.search(album)?
            && album.known.as_ref().is_none_or(|known| known.id != id)
        {
            master = self.video_of(&AppleAlbum { id, storefront: "us".into() })?;
        }
        let Some(master) = master else { return Ok(None) };
        let Some(playlist) = variant(&self.text(&master)?).and_then(|variant| resolve(&variant, &master)) else {
            return Ok(None);
        };
        // The playlist is of parts of one file, which this names.
        let parts = self.text(&playlist)?;
        let file = parts.split_once("#EXT-X-MAP:URI=\"").and_then(|(_, rest)| rest.split_once('"'));
        Ok(file.and_then(|(file, _)| resolve(file, &playlist)))
    }

    /// The number of an album by the name of who made it and its own.
    fn search(&self, album: &Album) -> Result<Option<String>, NoAnswer> {
        let limits = "media=music&entity=musicArtist&limit=5";
        let artist: String = url::form_urlencoded::byte_serialize(album.artist.as_bytes()).collect();
        let found = self.json(&format!("https://itunes.apple.com/search?{limits}&term={artist}"), None)?;
        let wanted = plain(&album.artist);
        let mut artists = found["results"].as_array().into_iter().flatten();
        let artist = artists.find(|artist| artist["artistName"].as_str().is_some_and(|name| plain(name) == wanted));
        let Some(id) = artist.and_then(|artist| artist["artistId"].as_u64()) else { return Ok(None) };

        let found = self.json(&format!("https://itunes.apple.com/lookup?id={id}&entity=album&limit=200"), None)?;
        let albums = found["results"].as_array().into_iter().flatten();
        let albums = albums.filter(|found| found["wrapperType"] == "collection");
        let mut named = albums.filter_map(|found| Some((found["collectionName"].as_str()?, found)));
        let wanted = plain(&album.name);
        let same = named
            .clone()
            .find(|(name, _)| *name == album.name)
            .or_else(|| named.find(|(name, _)| plain(name) == wanted));
        Ok(same.and_then(|(_, found)| found["collectionId"].as_u64()).map(|id| id.to_string()))
    }

    /// Where the list of an album's videos is.
    fn video_of(&mut self, album: &AppleAlbum) -> Result<Option<String>, NoAnswer> {
        let AppleAlbum { id, storefront } = album;
        let token = match self.token.take() {
            Some(token) => token,
            None => self.new_token(album)?,
        };
        let address =
            format!("https://amp-api.music.apple.com/v1/catalog/{storefront}/albums/{id}?extend=editorialVideo");
        let answer = self.json(&address, Some(&token));
        if !matches!(answer, Err(NoAnswer::Web(ureq::Error::StatusCode(401)))) {
            self.token = Some(token);
        }
        let answer = match answer {
            Err(NoAnswer::Web(ureq::Error::StatusCode(404))) => return Ok(None),
            answer => answer?,
        };
        let videos = &answer["data"][0]["attributes"]["editorialVideo"];
        let video = |kind: &str| videos[kind]["video"].as_str().map(ToOwned::to_owned);
        Ok(video("motionDetailSquare").or_else(|| video("motionSquareVideo1x1")))
    }

    /// The token of the web player, which is nobody's. It is in the script that the page of each album loads.
    fn new_token(&self, album: &AppleAlbum) -> Result<String, NoAnswer> {
        let is_name = |letter: char| letter.is_ascii_alphanumeric();
        let page = self.text(&format!("{SITE}/{}/album/{}", album.storefront, album.id))?;
        let script = page.split("/assets/index~").skip(1).find_map(|rest| {
            let (name, _) = rest.split_once(".js")?;
            (!name.is_empty() && name.chars().all(is_name)).then_some(name)
        });
        let script = script.ok_or(NoAnswer::Other("the page of an album names no script"))?;
        let script = self.text(&format!("{SITE}/assets/index~{script}.js"))?;
        let is_token = |text: &&str| {
            text.starts_with("eyJ") && text.chars().all(|letter| is_name(letter) || matches!(letter, '.' | '_' | '-'))
        };
        let token = script.split('"').find(is_token).ok_or(NoAnswer::Other("the script has no token"))?;
        Ok(token.to_owned())
    }

    fn ask(&self, address: &str, token: Option<&str>) -> Result<Vec<u8>, NoAnswer> {
        if !self.is_on.load(Ordering::Relaxed) {
            return Err(NoAnswer::Off);
        }
        Ok((self.get)(address, token)?)
    }

    fn text(&self, address: &str) -> Result<String, NoAnswer> {
        Ok(String::from_utf8_lossy(&self.ask(address, None)?).into_owned())
    }

    fn json(&self, address: &str, token: Option<&str>) -> Result<Value, NoAnswer> {
        serde_json::from_slice(&self.ask(address, token)?).map_err(|_| NoAnswer::Other("it is no JSON"))
    }
}

/// Looks for the moving cover of an album without blocking. It goes on to its end when nobody waits for it any more, so that
/// the file is there the next time.
pub async fn find(apple: Arc<Mutex<Apple>>, album: Album) -> Result<Option<PathBuf>, NoAnswer> {
    blocking::unblock(move || apple.lock().unwrap_or_else(PoisonError::into_inner).find(&album)).await
}

/// The name of an album's files, the same as the Now Playing extension for GNOME gives them.
fn key(artist: &str, album: &str) -> String {
    sha1_smol::Sha1::from(format!("{artist}\n{album}").to_lowercase()).digest().to_string()
}

/// Puts a file in its place in one go.
pub(super) fn write(file: &Path, bytes: &[u8]) -> io::Result<()> {
    let part = file.with_extension("part");
    if let Some(folder) = file.parent() {
        fs::create_dir_all(folder)?;
    }
    fs::write(&part, bytes)?;
    fs::rename(part, file)
}

fn prune(folder: &Path) -> io::Result<()> {
    let now = SystemTime::now();
    for file in fs::read_dir(folder)? {
        let file = file?;
        let written = file.metadata()?.modified()?;
        if now.duration_since(written).is_ok_and(|age| age > KEPT) {
            fs::remove_file(file.path())?;
        }
    }
    Ok(())
}

/// A name without what the shops do not agree on: case, marks, and endings like "(Deluxe)" and "- Single".
fn plain(name: &str) -> String {
    let mut text = name.trim();
    while let Some(shorter) = without_brackets(text).or_else(|| without_kind(text)) {
        text = shorter.trim_end();
    }
    let text = text.to_lowercase().replace(|letter: char| !letter.is_alphanumeric(), " ");
    let words: Vec<_> = text.split_whitespace().collect();
    if words.is_empty() { name.to_owned() } else { words.join(" ") }
}

fn without_brackets(text: &str) -> Option<&str> {
    let inside = text.strip_suffix([')', ']'])?;
    let last = inside.rfind(['(', ')', '[', ']'])?;
    inside[last..].starts_with(['(', '[']).then(|| &text[..last])
}

fn without_kind(text: &str) -> Option<&str> {
    let kind = ["single", "ep"].into_iter().find_map(|kind| {
        let from = text.len().checked_sub(kind.len())?;
        text.get(from..)?.eq_ignore_ascii_case(kind).then_some(from)
    });
    text[..kind?].trim_end().strip_suffix('-')
}

/// The best H.264 version that is not too wide.
fn variant(master: &str) -> Option<String> {
    let mut lines = master.lines().map(str::trim).filter(|line| !line.is_empty());
    let mut best = None;
    while let Some(line) = lines.next() {
        let Some(about) = line.strip_prefix("#EXT-X-STREAM-INF:").filter(|about| about.contains("avc1")) else {
            continue;
        };
        let number = |name: &str| {
            let (_, rest) = about.split_once(name)?;
            rest[..rest.find(|letter: char| !letter.is_ascii_digit()).unwrap_or(rest.len())].parse::<u32>().ok()
        };
        let rate = number("AVERAGE-BANDWIDTH=").unwrap_or_default();
        let is_better = best.as_ref().is_none_or(|(most, _)| rate > *most);
        if number("RESOLUTION=").is_none_or(|width| width > WIDEST) || !is_better {
            continue;
        }
        if let Some(address) = lines.clone().find(|line| !line.starts_with('#')) {
            best = Some((rate, address.to_owned()));
        }
    }
    best.map(|(_, address)| address)
}

fn resolve(address: &str, from: &str) -> Option<String> {
    Some(Url::parse(from).ok()?.join(address).ok()?.into())
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;

    const MASTER: &str = "#EXTM3U
#EXT-X-STREAM-INF:AVERAGE-BANDWIDTH=9000000,CODECS=\"hvc1.2.4.L123\",RESOLUTION=768x768
hevc.m3u8
#EXT-X-STREAM-INF:AVERAGE-BANDWIDTH=2000000,CODECS=\"avc1.64001f\",RESOLUTION=486x486
small.m3u8

#EXT-X-STREAM-INF:BANDWIDTH=9,AVERAGE-BANDWIDTH=5000000,CODECS=\"avc1.64001f\",RESOLUTION=768x768
#EXT-X-NOTE
https://video.example/hi/768.m3u8
#EXT-X-STREAM-INF:AVERAGE-BANDWIDTH=8000000,CODECS=\"avc1.640028\",RESOLUTION=1080x1080
large.m3u8";

    /// What the web says, and what it was asked, with the token.
    #[derive(Clone, Default)]
    struct Web(Arc<Mutex<Said>>);

    type Said = (BTreeMap<String, String>, Vec<String>);

    impl Web {
        fn new() -> Self {
            let web = Self::default();
            let page = "<script src=\"/assets/index~.js\"></script><script src=\"/assets/index~a1B2.js\"></script>";
            let artists = r#"{"results": [{"artistName": "Marisol", "artistId": 1}, {"artistName": "MARISOL VEGA", "artistId": 7}]}"#;
            let albums = r#"{"results": [
                {"wrapperType": "artist", "artistName": "Marisol Vega"},
                {"wrapperType": "collection", "collectionName": "Harbour Lights (Deluxe)", "collectionId": 70},
                {"wrapperType": "collection", "collectionName": "Harbour Lights", "collectionId": 71}
            ]}"#;
            for (address, answer) in [
                ("https://music.apple.com/es/album/5", page),
                ("https://music.apple.com/us/album/71", page),
                ("https://music.apple.com/us/album/70", page),
                ("https://music.apple.com/assets/index~a1B2.js", "x=\"eyJ no\";t=\"eyJhb-G_c.i\";"),
                ("https://itunes.apple.com/search?media=music&entity=musicArtist&limit=5&term=Marisol+Vega", artists),
                ("https://itunes.apple.com/lookup?id=7&entity=album&limit=200", albums),
                ("https://video.example/of/master.m3u8", MASTER),
                (
                    "https://video.example/hi/768.m3u8",
                    "#EXTM3U\n#EXT-X-MAP:URI=\"768.mp4\",BYTERANGE=\"800@0\"\n768.mp4",
                ),
                ("https://video.example/hi/768.mp4", "the video"),
            ] {
                web.says(address, answer);
            }
            web
        }

        fn says(&self, address: &str, answer: &str) {
            self.0.lock().unwrap().0.insert(address.into(), answer.into());
        }

        fn has_video(&self, storefront: &str, id: u32, kind: &str) {
            let answer = format!(
                r#"{{"data": [{{"attributes": {{"editorialVideo": {{"{kind}": {{"video": "https://video.example/of/master.m3u8"}}}}}}}}]}}"#
            );
            self.says(&api(storefront, id), &answer);
        }

        fn apple(&self, folder: &Path) -> Apple {
            let web = self.clone();
            let get = move |address: &str, token: Option<&str>| {
                let (answers, asked) = &mut *web.0.lock().unwrap();
                asked.push(address.to_owned());
                assert_eq!(token.is_some(), address.contains("amp-api"), "{address}");
                match answers.get(address).map(String::as_str) {
                    Some("refuses") => Err(ureq::Error::StatusCode(401)),
                    Some(answer) => Ok(answer.into()),
                    None => Err(ureq::Error::StatusCode(404)),
                }
            };
            Apple { get: Box::new(get), ..Apple::new(folder.join("motion"), Arc::new(true.into())) }
        }

        fn asked(&self) -> Vec<String> {
            std::mem::take(&mut self.0.lock().unwrap().1)
        }
    }

    fn api(storefront: &str, id: u32) -> String {
        format!("https://amp-api.music.apple.com/v1/catalog/{storefront}/albums/{id}?extend=editorialVideo")
    }

    fn album(known: Option<(&str, u32)>) -> Album {
        let known = known.map(|(storefront, id)| AppleAlbum { id: id.to_string(), storefront: storefront.into() });
        Album { artist: "Marisol Vega".into(), name: "Harbour Lights".into(), known }
    }

    #[test]
    fn what_the_player_knows_is_asked_first_and_the_file_is_kept() {
        let (folder, web) = (tempfile::tempdir().unwrap(), Web::new());
        web.has_video("es", 5, "motionSquareVideo1x1");
        let mut apple = web.apple(folder.path());
        let file = apple.find(&album(Some(("es", 5)))).unwrap().unwrap();
        assert_eq!(fs::read(&file).unwrap(), b"the video");
        assert_eq!(file.file_name().unwrap(), "693ac0baa988c449bca520a9898c179b2b6eaf66.mp4");
        assert!(!web.asked().iter().any(|address| address.contains("itunes")));
        assert_eq!(apple.find(&album(None)).unwrap(), Some(file));
        assert!(web.asked().is_empty());
    }

    #[test]
    fn it_is_searched_for_by_name_and_a_miss_is_remembered() {
        let (folder, web) = (tempfile::tempdir().unwrap(), Web::new());
        let mut apple = web.apple(folder.path());
        assert_eq!(apple.find(&album(Some(("es", 5)))).unwrap(), None);
        assert!(web.asked().contains(&api("us", 71)), "the one of exactly this name");
        assert_eq!(apple.find(&album(Some(("es", 5)))).unwrap(), None);
        assert!(web.asked().is_empty(), "it is known to have none");
        web.has_video("us", 71, "motionDetailSquare");
        assert!(apple.find(&album(None)).unwrap().is_some());
    }

    #[test]
    fn a_failure_is_no_miss_and_a_refused_token_is_not_kept() {
        let (folder, web) = (tempfile::tempdir().unwrap(), Web::new());
        let mut apple = web.apple(folder.path());
        web.says(&api("us", 71), "refuses");
        assert!(matches!(apple.find(&album(None)), Err(NoAnswer::Web(_))));
        web.has_video("us", 71, "motionDetailSquare");
        web.asked();
        assert!(apple.find(&album(None)).unwrap().is_some());
        assert!(web.asked().iter().any(|address| address.ends_with(".js")), "the token is a new one");
        web.says("https://itunes.apple.com/lookup?id=7&entity=album&limit=200", "<html>");
        let other = Album { name: "Night Ferry".into(), ..album(None) };
        assert!(matches!(apple.find(&other), Err(NoAnswer::Other(_))));
    }

    #[test]
    fn turned_off_it_asks_for_nothing_more_and_that_is_no_miss() {
        let (folder, web) = (tempfile::tempdir().unwrap(), Web::new());
        web.has_video("us", 71, "motionDetailSquare");
        let mut apple = web.apple(folder.path());
        let is_on = apple.is_on.clone();
        is_on.store(false, Ordering::Relaxed);
        assert!(matches!(apple.find(&album(None)), Err(NoAnswer::Off)));
        assert!(web.asked().is_empty());

        // In the middle of a search, the request that is on its way is the last.
        is_on.store(true, Ordering::Relaxed);
        let get = std::mem::replace(&mut apple.get, Box::new(|_, _| unreachable!()));
        let goes_off = is_on.clone();
        apple.get = Box::new(move |address, token| {
            goes_off.store(false, Ordering::Relaxed);
            get(address, token)
        });
        assert!(matches!(apple.find(&album(None)), Err(NoAnswer::Off)));
        assert_eq!(web.asked().len(), 1);
        apple = web.apple(folder.path());
        assert!(apple.find(&album(None)).unwrap().is_some());
    }

    #[test]
    fn names_are_compared_without_what_shops_write_differently() {
        for (name, is) in [
            ("Harbour  Lights (Deluxe) - Single", "harbour lights"),
            ("Harbour Lights - EP [2024 Remaster]", "harbour lights"),
            ("Tyler, The Creator", "tyler the creator"),
            ("Sigur Rós", "sigur rós"),
            ("宇多田ヒカル", "宇多田ヒカル"),
            ("Step", "step"),
            ("a)b)", "a b"),
            ("(What's the Story) Morning Glory?", "what s the story morning glory"),
            ("( )", "( )"),
            ("É-ep", "é"),
        ] {
            assert_eq!(plain(name), is, "{name}");
        }
    }

    #[test]
    fn old_files_go() {
        let folder = tempfile::tempdir().unwrap();
        for (name, days) in [("old.mp4", 31), ("new.mp4", 29)] {
            let file = fs::File::create(folder.path().join(name)).unwrap();
            file.set_modified(SystemTime::now() - Duration::from_secs(days * 24 * 60 * 60)).unwrap();
        }
        Apple::new(folder.path().into(), Arc::default());
        let left: Vec<_> = fs::read_dir(folder.path()).unwrap().map(|file| file.unwrap().file_name()).collect();
        assert_eq!(left, ["new.mp4"]);
    }
}
