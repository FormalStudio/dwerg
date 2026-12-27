//! One picture of the displays, of a piece of one, or of a single pixel: what `Screenshot` gives an app. The shell has the user
//! mark the piece, and the compositor says what it was.

use std::{fs::File, io, os::fd::AsFd, os::unix::fs::FileExt, time::Duration};

use dwerg_protocol::share::client::{
    dwerg_share_manager_v1::DwergShareManagerV1,
    dwerg_share_v1::{self, DwergShareV1, Purpose, Refusal},
};
use image::{RgbaImage, imageops};
use rustix::fs::{MemfdFlags, memfd_create};
use wayland_client::{
    Connection, Dispatch, EventQueue, QueueHandle, WEnum, delegate_noop,
    globals::{GlobalListContents, registry_queue_init},
    protocol::{
        wl_buffer::WlBuffer,
        wl_registry::{self, WlRegistry},
        wl_shm::{Format, WlShm},
        wl_shm_pool::WlShmPool,
    },
};
use wayland_protocols::ext::{
    image_capture_source::v1::client::ext_image_capture_source_v1::ExtImageCaptureSourceV1,
    image_copy_capture::v1::client::{
        ext_image_copy_capture_frame_v1::{self, ExtImageCopyCaptureFrameV1},
        ext_image_copy_capture_manager_v1::{ExtImageCopyCaptureManagerV1, Options},
        ext_image_copy_capture_session_v1::{self, ExtImageCopyCaptureSessionV1},
    },
};

type Failed = Box<dyn std::error::Error + Send + Sync>;

/// How often a picture is asked for again when there was none, and how long it is waited in between. A display that changes its
/// mode has none for a moment.
const TRIES: usize = 3;
const WAIT: Duration = Duration::from_millis(100);

/// What an app wants.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Want {
    /// All displays, side by side as they are. The user has been asked already.
    All,
    /// What the user marks.
    Area,
    /// The pixel that the user presses.
    Pixel,
}

/// A display that is in it.
struct Display {
    at: (i32, i32),
    size: (i32, i32),
}

#[derive(Default)]
struct State {
    displays: Vec<Display>,
    area: Option<[i32; 4]>,
    answer: Option<Answer>,
    /// The size of the pictures of the session that is open, once it is said.
    size: Option<(u32, u32)>,
    is_told: bool,
    /// How the last picture went.
    came: Option<bool>,
    is_stopped: bool,
    /// The session that a picture is waited for from. One before it stops once it has given its own.
    session: Option<ExtImageCopyCaptureSessionV1>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Answer {
    Yes,
    No,
    Impossible,
}

/// Takes one, with the user asked. Nothing when the user said no. It waits for the answer, for as long as the connection is
/// there.
pub fn take(connection: &Connection, app_id: &str, want: Want) -> Result<Option<RgbaImage>, Failed> {
    let (globals, mut queue) = registry_queue_init::<State>(connection)?;
    let handle = queue.handle();
    let shares: DwergShareManagerV1 = globals.bind(&handle, 1..=1, ())?;
    let copies: ExtImageCopyCaptureManagerV1 = globals.bind(&handle, 1..=1, ())?;
    let shm: WlShm = globals.bind(&handle, 1..=1, ())?;
    let share = shares.create_share(&handle, ());
    share.set_app(app_id.to_owned());
    share.ask(match want {
        Want::All => Purpose::Picture,
        Want::Area => Purpose::Area,
        Want::Pixel => Purpose::Colour,
    });
    let mut state = State::default();
    let answer = loop {
        queue.blocking_dispatch(&mut state)?;
        if let Some(answer) = state.answer {
            break answer;
        }
    };
    match answer {
        Answer::Yes => {}
        Answer::No => return Ok(None),
        Answer::Impossible => return Err("there is no picture now".into()),
    }
    let mut pictures = Vec::new();
    for index in 0..state.displays.len() {
        let source = share.get_source(index as u32, &handle, ());
        let session = copies.create_session(&source, Options::empty(), &handle, ());
        source.destroy();
        pictures.push(shoot(&mut queue, &mut state, &session, &shm)?);
        session.destroy();
    }
    share.destroy();
    connection.flush()?;
    if let (Some([x, y, width, height]), Some(picture)) = (state.area, pictures.first()) {
        let [x, y, width, height] = [x, y, width, height].map(|at| at.max(0).cast_unsigned());
        return Ok(Some(imageops::crop_imm(picture, x, y, width, height).to_image()));
    }
    join(&state.displays, pictures).map(Some).ok_or_else(|| "there is no display".into())
}

/// The next picture of a session.
fn shoot(
    queue: &mut EventQueue<State>,
    state: &mut State,
    session: &ExtImageCopyCaptureSessionV1,
    shm: &WlShm,
) -> Result<RgbaImage, Failed> {
    (state.size, state.is_told, state.session) = (None, false, Some(session.clone()));
    for _ in 0..TRIES {
        while !state.is_told && !state.is_stopped {
            queue.blocking_dispatch(state)?;
        }
        let (width, height) = state.size.filter(|_| !state.is_stopped).ok_or("the display is gone")?;
        let bytes = width.checked_mul(height).and_then(|pixels| pixels.checked_mul(4)).ok_or("it is too large")?;
        let file = File::from(memfd_create("dwerg-picture", MemfdFlags::CLOEXEC)?);
        file.set_len(bytes.into())?;
        let handle = queue.handle();
        let pool = shm.create_pool(file.as_fd(), i32::try_from(bytes)?, &handle, ());
        let [wide, high, stride] = [width, height, width * 4].map(u32::cast_signed);
        let buffer = pool.create_buffer(0, wide, high, stride, Format::Xrgb8888, &handle, ());
        pool.destroy();
        let frame = session.create_frame(&handle, ());
        frame.attach_buffer(&buffer);
        frame.damage_buffer(0, 0, wide, high);
        frame.capture();
        state.came = None;
        while state.came.is_none() && !state.is_stopped {
            queue.blocking_dispatch(state)?;
        }
        // Its own stop can come in one go with the picture, and is none for the next display.
        state.is_stopped &= state.came != Some(true);
        frame.destroy();
        buffer.destroy();
        if state.came == Some(true) {
            return Ok(read(&file, width, height)?);
        }
        std::thread::sleep(WAIT);
        queue.roundtrip(state)?;
    }
    Err("the compositor made no picture".into())
}

/// The pixels, which come in the order blue, green, red and one that says nothing.
fn read(file: &File, width: u32, height: u32) -> io::Result<RgbaImage> {
    let mut pixels = vec![0; width as usize * height as usize * 4];
    file.read_exact_at(&mut pixels, 0)?;
    for pixel in pixels.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
        pixel[3] = u8::MAX;
    }
    RgbaImage::from_raw(width, height, pixels).ok_or_else(|| io::ErrorKind::InvalidData.into())
}

/// All of them in one, as they are on the desktop and as sharp as the sharpest. What is beside them stays empty.
fn join(displays: &[Display], mut pictures: Vec<RgbaImage>) -> Option<RgbaImage> {
    if pictures.len() == 1 {
        return pictures.pop();
    }
    let all = || displays.iter().zip(&pictures);
    let scale = all().map(|(display, picture)| f64::from(picture.width()) / f64::from(display.size.0.max(1)));
    let scale = scale.fold(0., f64::max);
    let (left, top) = (displays.iter().map(|of| of.at.0).min()?, displays.iter().map(|of| of.at.1).min()?);
    let right = displays.iter().map(|of| of.at.0 + of.size.0).max()?;
    let bottom = displays.iter().map(|of| of.at.1 + of.size.1).max()?;
    let scaled = |length: i32| (f64::from(length) * scale).round() as u32;
    let mut whole = RgbaImage::new(scaled(right - left), scaled(bottom - top));
    for (display, picture) in all() {
        let (width, height) = (scaled(display.size.0), scaled(display.size.1));
        let (x, y) = (scaled(display.at.0 - left).into(), scaled(display.at.1 - top).into());
        if picture.dimensions() == (width, height) {
            imageops::replace(&mut whole, picture, x, y);
        } else {
            let larger = imageops::resize(picture, width, height, imageops::FilterType::CatmullRom);
            imageops::replace(&mut whole, &larger, x, y);
        }
    }
    Some(whole)
}

delegate_noop!(State: ignore DwergShareManagerV1);
delegate_noop!(State: ExtImageCaptureSourceV1);
delegate_noop!(State: ExtImageCopyCaptureManagerV1);
delegate_noop!(State: WlShmPool);
delegate_noop!(State: ignore WlBuffer);
delegate_noop!(State: ignore WlShm);

impl Dispatch<WlRegistry, GlobalListContents> for State {
    fn event(
        _: &mut Self,
        _: &WlRegistry,
        _: wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<DwergShareV1, ()> for State {
    fn event(
        state: &mut Self,
        _: &DwergShareV1,
        event: dwerg_share_v1::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        use dwerg_share_v1::Event::{Area, Display as Shown, Ended, Gone, Granted, Refused};
        match event {
            Shown { x, y, width, height, .. } => {
                state.displays.push(Display { at: (x, y), size: (width, height) });
            }
            Area { x, y, width, height } => state.area = Some([x, y, width, height]),
            Granted { .. } => state.answer = Some(Answer::Yes),
            Refused { why: WEnum::Value(Refusal::User) } => state.answer = Some(Answer::No),
            Refused { .. } => state.answer = Some(Answer::Impossible),
            Gone { .. } | Ended => state.is_stopped = true,
            _ => {}
        }
    }
}

impl Dispatch<ExtImageCopyCaptureSessionV1, ()> for State {
    fn event(
        state: &mut Self,
        session: &ExtImageCopyCaptureSessionV1,
        event: ext_image_copy_capture_session_v1::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        use ext_image_copy_capture_session_v1::Event::{BufferSize, Done, Stopped};
        match event {
            BufferSize { width, height } => state.size = Some((width, height)),
            Done => state.is_told = true,
            Stopped => state.is_stopped |= state.session.as_ref() == Some(session),
            _ => {}
        }
    }
}

impl Dispatch<ExtImageCopyCaptureFrameV1, ()> for State {
    fn event(
        state: &mut Self,
        _: &ExtImageCopyCaptureFrameV1,
        event: ext_image_copy_capture_frame_v1::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            ext_image_copy_capture_frame_v1::Event::Ready => state.came = Some(true),
            ext_image_copy_capture_frame_v1::Event::Failed { .. } => state.came = Some(false),
            _ => {}
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "a test ends at the first thing that is wrong")]
mod tests {
    use image::Rgba;

    use super::*;

    #[test]
    fn displays_of_two_scales_are_side_by_side_in_the_sharper_one() {
        let plain = |side, color| RgbaImage::from_pixel(side, side, Rgba(color));
        let displays = [Display { at: (-10, 0), size: (10, 10) }, Display { at: (0, 5), size: (10, 10) }];
        let whole = join(&displays, vec![plain(10, [255, 0, 0, 255]), plain(20, [0, 255, 0, 255])]).unwrap();
        assert_eq!(whole.dimensions(), (40, 30));
        assert_eq!(whole.get_pixel(0, 0).0, [255, 0, 0, 255]);
        assert_eq!(whole.get_pixel(19, 19).0, [255, 0, 0, 255]);
        assert_eq!(whole.get_pixel(20, 10).0, [0, 255, 0, 255]);
        assert_eq!(whole.get_pixel(20, 9).0, [0; 4]);
    }
}
