//! A track's cover, and the colour that is taken from it.

use std::{
    fs::File,
    io::{self, BufRead, Cursor, Read},
    net::{IpAddr, Ipv4Addr, Ipv6Addr},
    path::Path,
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};

use image::{
    DynamicImage, ImageDecoder, ImageReader, Limits, RgbaImage,
    imageops::{self, FilterType},
};
use ureq::{
    config::Config,
    http::Uri,
    unversioned::{
        resolver::{DefaultResolver, ResolvedSocketAddrs, Resolver},
        transport::{DefaultConnector, NextTimeout},
    },
};
use url::Url;

/// The largest that is shown, at each side.
const LARGEST: u32 = 640;

// The player may name anything there, a web page's choice too.
const MOST_BYTES: u64 = 20 * 1024 * 1024;
const MOST_PIXELS: u64 = 40_000_000;

const PATIENCE: Duration = Duration::from_secs(20);

/// A colour, red first.
pub type Rgb = [u8; 3];

/// What is taken without a cover, or from one without a colour.
pub const WHITE: Rgb = [255; 3];

/// The middle of a cover, as a square.
#[derive(Clone, Debug)]
pub struct Cover {
    /// Its pixels, at most 640 at each side.
    pub picture: RgbaImage,
    /// Its most colourful tone, light enough to read on black.
    pub accent: Rgb,
}

/// Why there is none.
#[derive(Debug, thiserror::Error)]
pub enum NoCover {
    /// It is neither a file nor on the web.
    #[error("its address is not a file or a web page")]
    Address,
    /// It has more bytes or pixels than any cover.
    #[error("it is too large")]
    TooLarge,
    /// It could not be read.
    #[error("{0}")]
    Read(#[from] io::Error),
    /// The web did not give it.
    #[error("{0}")]
    Web(#[from] ureq::Error),
    /// It is no picture, or none that is known here.
    #[error("{0}")]
    Picture(#[from] image::ImageError),
}

/// Fetches a cover from where the player says it is. It blocks, for 20 seconds at most when it comes from the web.
pub fn load(address: &str) -> Result<Cover, NoCover> {
    let address = Url::parse(address).map_err(|_| NoCover::Address)?;
    let bytes = match address.scheme() {
        "file" => {
            return of_file(&address.to_file_path().map_err(|()| NoCover::Address)?);
        }
        // Private addresses are let through on purpose, for the covers of a music server at home. A player must learn nothing
        // of the answer: whether there was one is said in the shell's own log only.
        "http" | "https" => fetch(address.as_str(), is_near)?,
        _ => return Err(NoCover::Address),
    };
    Cover::read(Cursor::new(bytes))
}

/// Reads one from a file.
pub fn of_file(path: &Path) -> Result<Cover, NoCover> {
    // To open a pipe would wait for somebody who writes.
    if !path.metadata()?.is_file() {
        return Err(NoCover::Address);
    }
    Cover::read(Cursor::new(all_of(File::open(path)?)?))
}

/// Reads one from what a file of it has in it.
pub fn of_bytes(bytes: &[u8]) -> Result<Cover, NoCover> {
    Cover::read(Cursor::new(bytes))
}

/// Makes one of red, green, blue and how opaque, 8 bits each, row by row.
pub fn of_pixels(width: u32, height: u32, rgba: &[u8]) -> Result<Cover, NoCover> {
    let picture = RgbaImage::from_raw(width, height, rgba.to_vec()).filter(|_| width > 0 && height > 0);
    Ok(Cover::of(&picture.ok_or(NoCover::Address)?.into()))
}

/// Gets it from the web, which can send it on, but not from there to what `is_near`.
fn fetch(address: &str, is_near: fn(IpAddr) -> bool) -> Result<Vec<u8>, NoCover> {
    let proxy = ureq::Proxy::try_from_env();
    // A proxy looks the names up itself, so where one leads is not known here.
    let hops = if proxy.is_some() { 0 } else { 10 };
    let config = ureq::Agent::config_builder()
        .proxy(proxy)
        .max_redirects(hops)
        .timeout_global(Some(PATIENCE))
        .user_agent("Mozilla/5.0")
        .build();
    let hops = Hops { is_near, was_far: AtomicBool::new(false), names: DefaultResolver::default() };
    let agent = ureq::Agent::with_parts(config, DefaultConnector::default(), hops);
    all_of(agent.get(address).call()?.into_body().into_reader())
}

/// Looks up the name of each hop. What it returns is what is connected to, so a name can not lead elsewhere afterwards.
struct Hops {
    is_near: fn(IpAddr) -> bool,
    /// Whether one was out on the web.
    was_far: AtomicBool,
    names: DefaultResolver,
}

impl std::fmt::Debug for Hops {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Hops").finish_non_exhaustive()
    }
}

impl Resolver for Hops {
    fn resolve(&self, uri: &Uri, config: &Config, timeout: NextTimeout) -> Result<ResolvedSocketAddrs, ureq::Error> {
        let found = self.names.resolve(uri, config, timeout)?;
        let mut near = found.iter().map(|address| (self.is_near)(address.ip()));
        if self.was_far.load(Ordering::Relaxed) && near.clone().any(|near| near) {
            return Err(ureq::Error::Other("the web sends it on to a private address".into()));
        }
        if near.any(|near| !near) {
            self.was_far.store(true, Ordering::Relaxed);
        }
        Ok(found)
    }
}

/// Whether an address is this computer's own or one of its network.
fn is_near(address: IpAddr) -> bool {
    let is_near_v4 = |address: Ipv4Addr| {
        let [first, second, ..] = address.octets();
        // Those of a provider's own network, 100.64.0.0/10, are a VPN's as well.
        let is_shared = first == 100 && second & 0xc0 == 64;
        first == 0 || address.is_loopback() || address.is_private() || address.is_link_local() || is_shared
    };
    match address {
        IpAddr::V4(address) => is_near_v4(address),
        IpAddr::V6(address) => {
            let is_own = address.is_loopback() || address.is_unique_local() || address.is_unicast_link_local();
            is_own || v4_in(address).is_some_and(is_near_v4)
        }
    }
}

/// The address of version 4 that one of version 6 stands for: mapped, compatible, of NAT64 or of 6to4.
fn v4_in(address: Ipv6Addr) -> Option<Ipv4Addr> {
    let of = |high: u16, low: u16| Ipv4Addr::from(u32::from(high) << 16 | u32::from(low));
    match address.segments() {
        [0, 0, 0, 0, 0, 0 | 0xffff, high, low] | [0x64, 0xff9b, 0, 0, 0, 0, high, low] => Some(of(high, low)),
        [0x2002, high, low, ..] => Some(of(high, low)),
        _ => None,
    }
}

fn all_of(source: impl Read) -> Result<Vec<u8>, NoCover> {
    let mut bytes = Vec::new();
    source.take(MOST_BYTES + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MOST_BYTES { Err(NoCover::TooLarge) } else { Ok(bytes) }
}

/// Reads any picture, unless it has more pixels than there is a use for. It blocks.
pub fn picture(bytes: impl BufRead + io::Seek) -> Result<DynamicImage, NoCover> {
    let mut decoder = ImageReader::new(bytes).with_guessed_format()?.into_decoder()?;
    let (width, height) = decoder.dimensions();
    if u64::from(width) * u64::from(height) > MOST_PIXELS {
        return Err(NoCover::TooLarge);
    }
    decoder.set_limits(Limits::default())?;
    let turned = decoder.orientation()?;
    let mut whole = DynamicImage::from_decoder(decoder)?;
    whole.apply_orientation(turned);
    Ok(whole)
}

impl Cover {
    fn read(bytes: impl BufRead + io::Seek) -> Result<Self, NoCover> {
        Ok(Self::of(&picture(bytes)?))
    }

    fn of(whole: &DynamicImage) -> Self {
        let side = whole.width().min(whole.height());
        let (x, y) = ((whole.width() - side) / 2, (whole.height() - side) / 2);
        let square = whole.crop_imm(x, y, side, side);
        let size = side.min(LARGEST);
        let picture = if size == side { square } else { square.resize_exact(size, size, FilterType::Triangle) };
        let picture = picture.into_rgba8();
        let accent = accent(&picture);
        Self { picture, accent }
    }

    /// The same at another size, for where it is shown small.
    pub fn at(&self, size: u32) -> RgbaImage {
        imageops::resize(&self.picture, size, size, FilterType::Triangle)
    }
}

/// The colour of the hue that has the most of it, as bright as a colour of the bar has to be.
fn accent(picture: &RgbaImage) -> Rgb {
    #[derive(Clone, Copy, Default)]
    struct Hue {
        weight: f64,
        sum: [f64; 3],
    }
    let mut hues = [Hue::default(); 12];
    for pixel in imageops::resize(picture, 24, 24, FilterType::Triangle).pixels() {
        let [r, g, b] = [0, 1, 2].map(|channel| f64::from(pixel[channel]));
        let most = r.max(g).max(b);
        let chroma = most - r.min(g).min(b);
        if chroma < 28. {
            continue;
        }
        let hue = if most == r {
            ((g - b) / chroma).rem_euclid(6.)
        } else if most == g {
            (b - r) / chroma + 2.
        } else {
            (r - g) / chroma + 4.
        };
        let hue = &mut hues[(hue * 2.) as usize % 12];
        let weight = chroma * chroma;
        hue.weight += weight;
        for (sum, value) in hue.sum.iter_mut().zip([r, g, b]) {
            *sum += value * weight;
        }
    }
    let best = hues.into_iter().reduce(|best, hue| if hue.weight > best.weight { hue } else { best });
    let Some(best) = best.filter(|best| best.weight >= 60_000.) else { return WHITE };
    let brightest = best.sum.into_iter().fold(0., f64::max);
    let [r, g, b] = best.sum.map(|sum| sum / brightest * 235.);
    let light = (0.2126 * r + 0.7152 * g + 0.0722 * b) / 255.;
    let lift = ((0.5 - light) / (1. - light)).max(0.);
    [r, g, b].map(|value| (value + (255. - value) * lift).round() as u8)
}

#[cfg(test)]
mod tests {
    use std::{io::Write, net::TcpListener, path::Path, thread};

    use image::Rgba;

    use super::*;

    /// The cover in the reference pictures (`dev/gnome-shots.d/session.py`).
    fn lanterns() -> RgbaImage {
        let [night, moon, water, light] =
            [[0x16, 0x32, 0x4f], [0xf2, 0x68, 0x3c], [0x0d, 0x20, 0x36], [0xf7, 0xc0, 0x8a]];
        let lights = [(560..=720, 700..=720), (520..=760, 770..=790), (590..=690, 840..=860)];
        RgbaImage::from_fn(1000, 1000, |x, y| {
            let far = f64::from(x) - 640.;
            let is_moon = far.hypot(f64::from(y) - 400.) <= 250.;
            let is_light = lights.iter().any(|(across, down)| across.contains(&x) && down.contains(&y));
            let [r, g, b] = match () {
                () if is_light => light,
                () if y >= 650 => water,
                () if is_moon => moon,
                () => night,
            };
            Rgba([r, g, b, 255])
        })
    }

    fn plain(colour: Rgb) -> DynamicImage {
        let [r, g, b] = colour;
        RgbaImage::from_pixel(30, 30, Rgba([r, g, b, 255])).into()
    }

    #[test]
    fn the_accent_is_the_extensions() {
        assert_eq!(Cover::of(&lanterns().into()).accent, [0xeb, 0x66, 0x3c]);
        assert_eq!(Cover::of(&plain([90, 100, 110])).accent, WHITE, "it has no colour");
        let blue = Cover::of(&plain([10, 20, 120])).accent;
        let light = 0.2126 * f64::from(blue[0]) + 0.7152 * f64::from(blue[1]) + 0.0722 * f64::from(blue[2]);
        assert!((light / 255. - 0.5).abs() < 0.01 && blue[2] > blue[0], "{blue:?}");
    }

    #[test]
    fn a_wide_picture_gives_its_middle() {
        let wide = RgbaImage::from_fn(3000, 1000, |x, _| {
            Rgba(if (1000..2000).contains(&x) { [255, 0, 0, 255] } else { [0, 0, 255, 255] })
        });
        let cover = Cover::of(&wide.into());
        assert_eq!(cover.picture.dimensions(), (640, 640));
        assert!(cover.picture.pixels().all(|pixel| *pixel == Rgba([255, 0, 0, 255])));
        assert_eq!(cover.at(20).dimensions(), (20, 20));
        assert_eq!(Cover::of(&plain([1, 2, 3])).picture.dimensions(), (30, 30), "a small one is not made larger");
    }

    fn file(path: &Path) -> String {
        Url::from_file_path(path).unwrap().into()
    }

    #[test]
    fn a_file_with_any_name_is_read_and_anything_else_is_refused() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("a cover #1 é.png");
        lanterns().save(&path).unwrap();
        assert_eq!(load(&file(&path)).unwrap().picture.dimensions(), (640, 640));
        assert!(matches!(load(&file(folder.path())), Err(NoCover::Address)));
        assert!(matches!(load(&file(&folder.path().join("none"))), Err(NoCover::Read(_))));
        for address in ["", "cover.png", "data:image/png;base64,AAAA", "ftp://example.org/a.png"] {
            assert!(matches!(load(address), Err(NoCover::Address)), "{address}");
        }
        std::fs::write(&path, "no picture").unwrap();
        assert!(matches!(load(&file(&path)), Err(NoCover::Picture(_))));
        File::create(&path).unwrap().set_len(MOST_BYTES + 1).unwrap();
        assert!(matches!(load(&file(&path)), Err(NoCover::TooLarge)));
    }

    #[test]
    fn a_picture_with_too_many_pixels_is_refused_before_it_is_unpacked() {
        let mut png = Vec::new();
        RgbaImage::new(1, 1).write_to(&mut Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
        // Its header says how large it is, with a checksum after it.
        png[16..24].copy_from_slice(&[0, 0, 0x80, 0, 0, 0, 0x80, 0]);
        let check = png[12..29].iter().fold(!0_u32, |check, byte| {
            (0..8).fold(check ^ u32::from(*byte), |check, _| (check >> 1) ^ (0xedb8_8320 * (check & 1)))
        });
        png[29..33].copy_from_slice(&(!check).to_be_bytes());
        assert!(matches!(Cover::read(Cursor::new(png)), Err(NoCover::TooLarge)));
    }

    #[test]
    fn a_cover_comes_from_the_web() {
        let mut png = Vec::new();
        plain([200, 30, 30]).write_to(&mut Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
        let web = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!("http://{}/cover", web.local_addr().unwrap());
        thread::spawn(move || {
            for answer in ["200 OK", "404 Not Found"] {
                let (mut stream, _) = web.accept().unwrap();
                let mut asked = [0; 4096];
                let _ = stream.read(&mut asked).unwrap();
                write!(stream, "HTTP/1.1 {answer}\r\nConnection: close\r\nContent-Length: {}\r\n\r\n", png.len())
                    .unwrap();
                stream.write_all(&png).unwrap();
            }
        });
        assert_eq!(load(&address).unwrap().picture.dimensions(), (30, 30));
        assert!(matches!(load(&address), Err(NoCover::Web(_))));
    }

    #[test]
    fn an_address_is_near_in_every_way_to_write_it() {
        for near in [
            "127.0.0.1",
            "127.9.9.9",
            "0.0.0.0",
            "10.1.2.3",
            "172.16.0.1",
            "172.31.255.255",
            "192.168.1.1",
            "169.254.169.254",
            "100.64.0.1",
            "::",
            "::1",
            "fe80::1",
            "fd00::1",
            "::ffff:127.0.0.1",
            "::ffff:192.168.1.1",
            "::10.0.0.1",
            "64:ff9b::a9fe:a9fe",
            "2002:c0a8:101::1",
        ] {
            assert!(is_near(near.parse().unwrap()), "{near}");
        }
        for far in ["1.1.1.1", "172.32.0.1", "100.128.0.1", "2606:4700::1111", "::ffff:1.1.1.1", "2002:101:101::1"] {
            assert!(!is_near(far.parse().unwrap()), "{far}");
        }
    }

    /// A server at each of two addresses, of which the first sends everything on to the second.
    #[test]
    fn the_web_does_not_lead_to_what_is_near() {
        let serve = |at: &str, answer: String| {
            let web = TcpListener::bind((at, 0)).unwrap();
            let address = format!("http://{}/", web.local_addr().unwrap());
            thread::spawn(move || {
                for stream in web.incoming() {
                    let mut stream = stream.unwrap();
                    let _ = stream.read(&mut [0; 4096]).unwrap();
                    stream.write_all(answer.as_bytes()).unwrap();
                }
            });
            address
        };
        let second =
            serve("127.0.0.2", "HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: 5\r\n\r\ncover".into());
        let to = format!("HTTP/1.1 302 Found\r\nConnection: close\r\nContent-Length: 0\r\nLocation: {second}\r\n\r\n");
        let first = serve("127.0.0.1", to);
        assert_eq!(fetch(&first, is_near).unwrap(), b"cover", "a server at home can send it on at home");
        assert_eq!(fetch(&first, |_| false).unwrap(), b"cover");
        let second_is_near = |address: IpAddr| address.to_string() == "127.0.0.2";
        assert_eq!(fetch(&second, second_is_near).unwrap(), b"cover", "the player names it itself");
        assert!(matches!(fetch(&first, second_is_near), Err(NoCover::Web(_))));
    }
}
