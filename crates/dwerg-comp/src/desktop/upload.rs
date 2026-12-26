//! Pictures that the compositor made itself, on their way to a GPU.

use std::sync::Arc;

use dwerg_render::{DeviceId, Picture};
use dwerg_scene::ContentId;
use smithay::{
    backend::{
        allocator::Fourcc,
        renderer::{
            ImportMem, Offscreen,
            gles::{GlesError, GlesTexture},
        },
    },
    utils::{Rectangle, Transform},
};

use crate::State;

/// Pixels: red, green, blue and alpha, the upper row first, with the colours multiplied by the alpha.
pub(crate) struct Pixels {
    pub size: (u32, u32),
    pub data: Vec<u8>,
}

/// How much goes to a GPU before the rest of the compositor has its turn. A frame waits for no more than one of these.
const STRIP: usize = 1 << 20;

struct Upload {
    id: ContentId,
    pixels: Arc<Pixels>,
    opaque: bool,
    device: DeviceId,
    texture: Option<GlesTexture>,
    /// The first row that is not there yet.
    row: u32,
}

impl State {
    /// Has a small picture on each GPU that shows it, for as long as there is something with it: its pixels stay in memory.
    pub(crate) fn upload_kept(
        &mut self,
        device: DeviceId,
        pixels: Pixels,
        done: impl FnOnce(&mut Self, ContentId) + 'static,
    ) {
        let pixels = Arc::new(pixels);
        self.upload_picture(device, pixels.clone(), false, move |state, id| {
            state.surfaces.kept.insert(id, pixels);
            done(state, id);
        });
    }

    /// What is kept of a picture, on a GPU that has not had it yet.
    pub(crate) fn bring_kept(&mut self, device: DeviceId, id: ContentId) -> Option<Picture> {
        let pixels = self.surfaces.kept.get(&id)?.clone();
        let size = (pixels.size.0 as i32, pixels.size.1 as i32);
        let renderer = self.backend.renderer(device)?;
        let texture = renderer.gles().import_memory(&pixels.data, Fourcc::Abgr8888, size.into(), false);
        let texture = texture.inspect_err(|error| tracing::warn!(%error, ?device, "there is no room for a picture"));
        let context = renderer.context();
        self.note_sent(pixels.data.len());
        Some(Picture {
            texture: texture.ok()?,
            context,
            size: size.into(),
            transform: Transform::Normal,
            opaque: Vec::new(),
            blank: false,
            memory: None,
            buffer: None,
        })
    }

    /// Takes a picture to a GPU, a strip in each turn of the event loop, and does something when it is there.
    pub(crate) fn upload_picture(
        &mut self,
        device: DeviceId,
        pixels: Arc<Pixels>,
        opaque: bool,
        done: impl FnOnce(&mut Self, ContentId) + 'static,
    ) {
        let size = (pixels.size.0 as i32, pixels.size.1 as i32);
        let made = self
            .backend
            .renderer(device)
            .map(|renderer| Offscreen::<GlesTexture>::create_buffer(renderer.gles(), Fourcc::Abgr8888, size.into()));
        let texture = made.and_then(|made| {
            made.inspect_err(|error| tracing::warn!(%error, ?device, "there is no room for a picture")).ok()
        });
        let id = self.surfaces.new_content();
        self.upload_strip(Upload { id, pixels, opaque, device, texture, row: 0 }, done);
    }

    fn upload_strip(&mut self, mut upload: Upload, done: impl FnOnce(&mut Self, ContentId) + 'static) {
        let (width, height) = upload.pixels.size;
        let rows = (STRIP / (width as usize * 4).max(1)).max(1) as u32;
        let rows = rows.min(height - upload.row);
        let region = Rectangle::new((0, upload.row as i32).into(), (width as i32, rows as i32).into());
        if let Some((texture, renderer)) = upload.texture.as_ref().zip(self.backend.renderer(upload.device)) {
            let sent: Result<(), GlesError> = renderer.gles().update_memory(texture, &upload.pixels.data, region);
            if let Err(error) = sent {
                tracing::warn!(%error, device = ?upload.device, "a picture could not be sent");
            }
            self.note_sent(region.size.w as usize * region.size.h as usize * 4);
        }
        upload.row += rows;
        if upload.row < height {
            self.at(self.now(), move |state| state.upload_strip(upload, done));
            return;
        }
        let size = (width as i32, height as i32).into();
        let opaque =
            if upload.opaque { vec![Rectangle::from_size((width.into(), height.into()).into())] } else { vec![] };
        if let Some((texture, renderer)) = upload.texture.zip(self.backend.renderer(upload.device)) {
            let picture = Picture {
                texture,
                context: renderer.context(),
                size,
                transform: Transform::Normal,
                opaque,
                blank: false,
                memory: None,
                buffer: None,
            };
            renderer.set_picture(upload.id, picture);
        }
        done(self, upload.id);
    }
}
