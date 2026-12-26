//! Buffers in the memory of the GPU that a display or a window is drawn on.

use std::{
    ffi::OsStr,
    fs::File,
    io,
    os::fd::OwnedFd,
    path::{Path, PathBuf},
};

use gbm::{BufferObject, BufferObjectFlags, Device, Format as Code, Modifier};
use rustix::fs::{SeekFrom, major, minor, seek};

/// What the compositor can draw into: the device, and how the pixels may lie in it for each kind of them.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Layouts {
    pub device: u64,
    /// Those with an alpha channel and those without, by their code.
    pub formats: Vec<(u32, Vec<u64>)>,
}

/// The code of the pixels that a cast has, in the words of the kernel.
pub(super) const fn code(alpha: bool) -> Code {
    if alpha { Code::Argb8888 } else { Code::Xrgb8888 }
}

/// A part of a buffer, which is all of it for most.
pub(super) struct Plane {
    pub memory: OwnedFd,
    pub offset: u32,
    pub stride: u32,
    /// The size of its pixels, and of the whole memory that they are in.
    pub bytes: u32,
    pub length: u32,
}

pub(super) struct Made {
    pub modifier: u64,
    pub planes: Vec<Plane>,
}

pub(super) struct Gpu {
    /// The node for drawing, and the one the compositor named. A GPU that draws nothing makes buffers with the second only.
    devices: Vec<Device<File>>,
    pub layouts: Layouts,
}

impl Gpu {
    /// None when there is no such device or the user may not open it.
    pub fn open(layouts: Layouts) -> Option<Self> {
        if layouts.formats.is_empty() {
            return None;
        }
        let files = nodes(layouts.device).into_iter().filter_map(|node| {
            let file = File::options().read(true).write(true).open(&node);
            let device = file.and_then(Device::new);
            device.inspect_err(|error| tracing::info!("no buffers from {}: {error}", node.display())).ok()
        });
        let devices: Vec<_> = files.collect();
        (!devices.is_empty()).then_some(Self { devices, layouts })
    }

    /// Makes one in the best of these layouts.
    pub fn make(&self, size: (u32, u32), alpha: bool, modifiers: &[u64]) -> io::Result<Made> {
        let mut last = io::ErrorKind::Unsupported.into();
        for device in &self.devices {
            match make(device, size, code(alpha), modifiers) {
                Ok(made) => return Ok(made),
                Err(error) => last = error,
            }
        }
        Err(last)
    }
}

/// The files of a device by its number.
fn nodes(device: u64) -> Vec<PathBuf> {
    let own = PathBuf::from(format!("/sys/dev/char/{}:{}", major(device), minor(device)));
    let named = std::fs::canonicalize(&own).ok().and_then(|own| own.file_name().map(OsStr::to_owned));
    let all = std::fs::read_dir(own.join("device/drm")).into_iter().flatten().flatten().map(|entry| entry.file_name());
    let draws = all.filter(|name| name.as_encoded_bytes().starts_with(b"renderD"));
    let mut nodes: Vec<_> = draws.chain(named).map(|name| Path::new("/dev/dri").join(name)).collect();
    nodes.dedup();
    nodes
}

fn make(device: &Device<File>, (width, height): (u32, u32), code: Code, modifiers: &[u64]) -> io::Result<Made> {
    let named = || modifiers.iter().copied().map(Modifier::from).filter(|modifier| *modifier != Modifier::Invalid);
    let draws = BufferObjectFlags::RENDERING;
    // Without a layout that has a name the driver takes its own, which the other side then takes for granted.
    let (buffer, modifier): (BufferObject<()>, _) = if named().next().is_some() {
        let buffer =
            device.create_buffer_object_with_modifiers2(width, height, code, named(), draws).or_else(|error| {
                // A driver that knows of no layouts has the plain one all the same.
                let is_plain = named().any(|modifier| modifier == Modifier::Linear);
                let plain = || device.create_buffer_object(width, height, code, draws | BufferObjectFlags::LINEAR);
                if is_plain { plain() } else { Err(error) }
            })?;
        let modifier = buffer.modifier();
        (buffer, if modifier == Modifier::Invalid { Modifier::Linear } else { modifier })
    } else {
        (device.create_buffer_object(width, height, code, draws)?, Modifier::Invalid)
    };
    let plane = |number: u32| {
        let at = number.cast_signed();
        let memory = buffer.fd_for_plane(at).map_err(io::Error::other)?;
        let stride = buffer.stride_for_plane(at);
        let length = u32::try_from(seek(&memory, SeekFrom::End(0))?).map_err(io::Error::other)?;
        Ok(Plane { offset: buffer.offset(at), stride, bytes: stride * height, memory, length })
    };
    let planes = (0..buffer.plane_count()).map(plane).collect::<io::Result<_>>()?;
    Ok(Made { modifier: modifier.into(), planes })
}
