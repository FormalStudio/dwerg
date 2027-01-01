//! Pictures that the compositor made itself, on their way to a GPU.

use std::{sync::Arc, time::Duration};

use dwerg_anim::Time;
use dwerg_render::{DeviceId, Picture};
use dwerg_scene::ContentId;
use smithay::{
    backend::{
        allocator::Fourcc,
        renderer::{
            ContextId, ImportMem, Offscreen, Texture as _,
            gles::{GlesError, GlesTexture},
        },
    },
    utils::{Rectangle, Transform},
};

use crate::{State, TimerId};

/// Pixels: red, green, blue and alpha, the upper row first, with the colours multiplied by the alpha.
pub(crate) struct Pixels {
    pub size: (u32, u32),
    pub data: Vec<u8>,
}

/// How a picture is drawn, which says what texture it can be in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Room {
    /// Only at its own size, so it can be in a corner of a larger texture.
    Loose,
    /// Smaller or blurred as well, which takes in what is beside it in a larger one.
    Exact,
    /// The same, and it hides what is behind it.
    Opaque,
}

/// How much goes to a GPU before the rest of the compositor has its turn. A frame waits for no more than one of these.
///
/// Mesa's driver for Intel (26.3.3) copies each into a buffer of its own first, and one of 1 MiB it seldom uses again: they
/// pile up for seconds, to 6 GB for an effect on a large display. Those of 448 KiB it does use again.
const STRIP: usize = 448 << 10;

/// How long a texture that no picture has any more waits for the next one.
const SPARE: Duration = Duration::from_secs(1);

/// The sides of a texture that takes the place of another are multiples of this, so that a picture that grows a little on
/// every frame seldom needs a new one.
const STEP: i32 = 256;

struct Upload {
    id: ContentId,
    pixels: Arc<Pixels>,
    fit: Room,
    device: DeviceId,
    texture: Option<GlesTexture>,
    /// The first row that is not there yet.
    row: u32,
}

/// A texture that a picture was sent into.
#[derive(Debug)]
struct Own {
    device: DeviceId,
    context: ContextId<GlesTexture>,
    texture: GlesTexture,
    used: Time,
}

impl Own {
    /// Whether no picture and no upload has it.
    fn is_free(&mut self) -> bool {
        self.texture.is_unique_reference()
    }

    fn size(&self) -> (i32, i32) {
        self.texture.size().into()
    }
}

/// The textures of the pictures that were sent. The next picture gets one that is free: a driver keeps the memory of what is
/// deleted for a second or more, which is gigabytes for a picture that is replaced on every frame.
#[derive(Debug, Default)]
pub(crate) struct Sent {
    textures: Vec<Own>,
    timer: Option<TimerId>,
    #[cfg(feature = "test-control")]
    count: Count,
}

impl Sent {
    /// A GPU is closed.
    pub(super) fn forget(&mut self, device: DeviceId) {
        self.textures.retain(|own| own.device != device);
    }
}

#[cfg(feature = "test-control")]
#[derive(Debug, Default)]
struct Count {
    pictures: usize,
    made: usize,
    largest_strip: usize,
    /// The size of each that GL had at the last look, by its name there.
    held: std::collections::BTreeMap<(DeviceId, u32), (i32, i32)>,
}

/// What the compositor's own pictures cost so far.
#[cfg(feature = "test-control")]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Uploads {
    /// How many were sent.
    pub pictures: usize,
    /// How many textures were made for them.
    pub made: usize,
    /// Bytes in the largest single write of rows.
    pub largest_strip: usize,
    /// How many of those GL still has, whether anything shows them or not, and their bytes.
    pub held: (usize, u64),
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
        self.upload_picture(device, pixels.clone(), Room::Exact, move |state, id| {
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

    /// Takes a picture to a GPU, a strip in each turn of the event loop, and does something when it is there. It is in the
    /// upper left corner of what the content has, which can be larger, so what shows it names its size as the source.
    pub(crate) fn upload_picture(
        &mut self,
        device: DeviceId,
        pixels: Arc<Pixels>,
        fit: Room,
        done: impl FnOnce(&mut Self, ContentId) + 'static,
    ) {
        let texture = self.texture_for(device, (pixels.size.0 as i32, pixels.size.1 as i32), fit);
        let id = self.surfaces.new_content();
        self.upload_strip(Upload { id, pixels, fit, device, texture, row: 0 }, done);
    }

    /// A free texture for a picture of this size, or a new one.
    fn texture_for(&mut self, device: DeviceId, size: (i32, i32), fit: Room) -> Option<GlesTexture> {
        let used = self.now();
        let renderer = self.backend.renderer(device)?;
        let context = renderer.context();
        let Sent { textures, .. } = &mut self.desktop.sent;
        let mut free: Vec<Own> = textures.extract_if(.., |own| own.device == device && own.is_free()).collect();
        // The GPU was closed and opened again.
        free.retain(|own| own.context == context);
        let has_room = fit == Room::Loose;
        let fits = |own: (i32, i32)| own == size || has_room && own.0 >= size.0 && own.1 >= size.1;
        let found = (0..free.len()).filter(|i| fits(free[*i].size())).min_by_key(|i| {
            let (width, height) = free[*i].size();
            i64::from(width) * i64::from(height)
        });
        let texture = if let Some(i) = found {
            let own = free.swap_remove(i);
            textures.append(&mut free);
            own.texture
        } else {
            let room = if !has_room || free.is_empty() {
                size
            } else {
                let sizes = free.iter().map(Own::size);
                let most = sizes.fold(size, |most, own| (most.0.max(own.0), most.1.max(own.1)));
                let whole = |side: i32| side.unsigned_abs().next_multiple_of(STEP as u32) as i32;
                (whole(most.0), whole(most.1))
            };
            drop(free);
            // Smithay deletes what was dropped at the end of a frame, and there may be none for hours.
            if let Err(error) = renderer.forget_buffers() {
                tracing::warn!(%error, ?device, "old pictures stay in memory");
            }
            let made: Result<GlesTexture, _> = renderer.gles().create_buffer(Fourcc::Abgr8888, room.into());
            let made = made.inspect_err(|error| tracing::warn!(%error, ?device, "there is no room for a picture"));
            let texture = made.ok()?;
            #[cfg(feature = "test-control")]
            {
                let count = &mut self.desktop.sent.count;
                count.made += 1;
                count.held.insert((device, texture.tex_id()), room);
            }
            texture
        };
        #[cfg(feature = "test-control")]
        {
            self.desktop.sent.count.pictures += 1;
        }
        self.desktop.sent.textures.push(Own { device, context, texture: texture.clone(), used });
        Some(texture)
    }

    /// A picture is gone, and its texture is freed unless another one takes it soon.
    pub(crate) fn free_textures_later(&mut self) {
        let sent = &mut self.desktop.sent;
        // While another session has the displays there is no frame that deletes what clients let go of either.
        if sent.timer.is_none() && (self.backend.is_away() || sent.textures.iter_mut().any(Own::is_free)) {
            self.desktop.sent.timer = Some(self.after(SPARE, Self::free_textures));
        }
    }

    fn free_textures(&mut self) {
        let now = self.now();
        self.desktop.sent.timer = None;
        self.desktop.sent.textures.retain_mut(|own| !own.is_free() || now < own.used + SPARE);
        for device in self.backend.devices() {
            if let Some(Err(error)) = self.backend.renderer(device).map(|renderer| renderer.forget_buffers()) {
                tracing::warn!(%error, ?device, "old pictures stay in memory");
            }
        }
        if self.desktop.sent.textures.iter_mut().any(Own::is_free) {
            self.free_textures_later();
        }
    }

    /// Asks GL itself, since a texture that was let go of is not deleted yet. GL gives the name of a deleted one to the next
    /// that anybody makes, so the size has to be the same as well.
    #[cfg(feature = "test-control")]
    pub(crate) fn uploads(&mut self) -> Uploads {
        use smithay::backend::renderer::gles::ffi;
        let Count { pictures, made, largest_strip, held } = &mut self.desktop.sent.count;
        held.retain(|(device, name), size| {
            let there = self.backend.renderer(*device).map(|renderer| {
                // SAFETY: the context is current, any number may be asked for, and only a texture that is there is bound.
                renderer.gles().with_context(|gl| unsafe {
                    if gl.IsTexture(*name) == 0 {
                        return false;
                    }
                    let mut now = (0, 0);
                    gl.BindTexture(ffi::TEXTURE_2D, *name);
                    gl.GetTexLevelParameteriv(ffi::TEXTURE_2D, 0, ffi::TEXTURE_WIDTH, &mut now.0);
                    gl.GetTexLevelParameteriv(ffi::TEXTURE_2D, 0, ffi::TEXTURE_HEIGHT, &mut now.1);
                    gl.BindTexture(ffi::TEXTURE_2D, 0);
                    now == *size
                })
            });
            matches!(there, Some(Ok(true)))
        });
        let bytes = held.values().map(|(width, height)| 4 * *width as u64 * *height as u64).sum();
        Uploads { pictures: *pictures, made: *made, largest_strip: *largest_strip, held: (held.len(), bytes) }
    }

    fn upload_strip(&mut self, mut upload: Upload, done: impl FnOnce(&mut Self, ContentId) + 'static) {
        let (width, height) = upload.pixels.size;
        let rows = (STRIP / (width as usize * 4).max(1)).max(1) as u32;
        let rows = rows.min(height - upload.row);
        if let Some((texture, renderer)) = upload.texture.as_ref().zip(self.backend.renderer(upload.device)) {
            let (from, to) = (upload.row as i32, (upload.row + rows) as i32);
            let sent: Result<(), GlesError> = renderer.write_rows(texture, &upload.pixels.data, width as i32, from..to);
            if let Err(error) = sent {
                tracing::warn!(%error, device = ?upload.device, "a picture could not be sent");
            }
            let bytes = width as usize * rows as usize * 4;
            #[cfg(feature = "test-control")]
            {
                let largest = &mut self.desktop.sent.count.largest_strip;
                *largest = (*largest).max(bytes);
            }
            self.note_sent(bytes);
        }
        upload.row += rows;
        if upload.row < height {
            self.at(self.now(), move |state| state.upload_strip(upload, done));
            return;
        }
        let whole = Rectangle::from_size((width.into(), height.into()).into());
        let opaque = if upload.fit == Room::Opaque { vec![whole] } else { vec![] };
        if let Some((texture, renderer)) = upload.texture.zip(self.backend.renderer(upload.device)) {
            // What the driver copied the strips into is kept until they are sent, and there may be no frame that does it.
            // SAFETY: the call takes nothing.
            if let Err(error) = renderer.gles().with_context(|gl| unsafe { gl.Flush() }) {
                tracing::warn!(%error, device = ?upload.device, "a picture may come later");
            }
            let size: (i32, i32) = texture.size().into();
            let picture = Picture {
                texture,
                context: renderer.context(),
                size: size.into(),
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
