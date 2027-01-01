//! Copies on a GPU by Vulkan, for a driver whose GLES draws into no buffer with its rows one after the other. The library is
//! loaded when the first picture has no other way, so a machine without it only lacks this one.

use std::{
    ffi::CStr,
    os::fd::{AsFd as _, AsRawFd as _, FromRawFd as _, IntoRawFd as _, OwnedFd},
};

use ash::{ext, khr, vk};
use smithay::{
    backend::{
        allocator::{
            Buffer as _, Fourcc, Modifier,
            dmabuf::{Dmabuf, WeakDmabuf},
        },
        egl::{EGLDevice, EGLDisplay},
    },
    utils::{Buffer as Pixels, Rectangle, Size},
};

use super::upload::Piece;

type Failure = Box<dyn std::error::Error>;

const DMABUF: vk::ExternalMemoryHandleTypeFlags = vk::ExternalMemoryHandleTypeFlags::DMA_BUF_EXT;
const SYNC_FILE: vk::ExternalSemaphoreHandleTypeFlags = vk::ExternalSemaphoreHandleTypeFlags::SYNC_FD;
const NEEDS: [&CStr; 2] = [khr::external_memory_fd::NAME, ext::external_memory_dma_buf::NAME];
const NOTHING_ELSE: vk::QueueFlags = vk::QueueFlags::from_raw(
    vk::QueueFlags::GRAPHICS.as_raw()
        | vk::QueueFlags::COMPUTE.as_raw()
        | vk::QueueFlags::VIDEO_DECODE_KHR.as_raw()
        | vk::QueueFlags::VIDEO_ENCODE_KHR.as_raw()
        | vk::QueueFlags::OPTICAL_FLOW_NV.as_raw(),
);
const COLOUR: vk::ImageSubresourceLayers = vk::ImageSubresourceLayers {
    aspect_mask: vk::ImageAspectFlags::COLOR,
    mip_level: 0,
    base_array_layer: 0,
    layer_count: 1,
};

/// A GPU and one queue of it.
pub(super) struct Vulkan {
    gpu: Gpu,
    /// It does nothing but copy, so it goes on beside what a game draws.
    pub(super) copies_only: bool,
    queue: vk::Queue,
    family: u32,
    /// What a part of a picture is a multiple of in this queue, or nothing if only whole ones go.
    step: Option<(i32, i32)>,
    /// Who has a buffer when this queue does not.
    others: u32,
    pool: vk::CommandPool,
    commands: vk::CommandBuffer,
    fence: vk::Fence,
    /// The last copy has not been waited for.
    is_busy: bool,
    /// None if the driver gives nobody else a fence.
    semaphore: Option<vk::Semaphore>,
    /// Buffers it has seen, until whoever has them lets go.
    seen: Vec<(WeakDmabuf, Seen)>,
}

/// What everything else is made with, and goes after it.
struct Gpu {
    /// The functions are in it.
    _library: ash::Entry,
    instance: ash::Instance,
    physical: vk::PhysicalDevice,
    device: ash::Device,
    memory: khr::external_memory_fd::Device,
    semaphores: khr::external_semaphore_fd::Device,
    has_modifiers: bool,
}

/// The memory of a buffer, and what it is copied from or into.
#[derive(Clone, Copy, Default)]
struct Seen {
    memory: vk::DeviceMemory,
    buffer: vk::Buffer,
    /// In place of the buffer for what has a layout of its own.
    image: vk::Image,
}

/// Goes unless it is told to stay.
struct Instance(Option<ash::Instance>);

impl Drop for Instance {
    fn drop(&mut self) {
        if let Some(instance) = &self.0 {
            // SAFETY: nothing was made with it.
            unsafe { instance.destroy_instance(None) };
        }
    }
}

impl Vulkan {
    /// Of the GPU that this display of EGL is on.
    pub(super) fn open(display: &EGLDisplay) -> Result<Self, Failure> {
        let egl = EGLDevice::device_for_display(display)?;
        let node = if egl.is_software() {
            None
        } else {
            let node = egl.try_get_render_node()?.ok_or("the GPU has no node")?;
            Some((i64::from(node.major()), i64::from(node.minor())))
        };
        // SAFETY: the library is a Vulkan loader by its name, and all that is made here is passed on only as the handles that
        // it gave, to the instance or the device they are of.
        unsafe {
            let library = ash::Entry::load()?;
            if library.try_enumerate_instance_version()?.unwrap_or(0) < vk::API_VERSION_1_1 {
                return Err("the loader of Vulkan is too old".into());
            }
            let app = vk::ApplicationInfo::default().api_version(vk::API_VERSION_1_2);
            let info = vk::InstanceCreateInfo::default().application_info(&app);
            let mut instance = Instance(Some(library.create_instance(&info, None)?));
            let vulkan = instance.0.as_ref().ok_or("no instance")?;
            let physical = find(vulkan, node)?.ok_or("Vulkan has no driver for the GPU")?;
            let extensions = extensions(vulkan, physical)?;
            let has = |name: &CStr| extensions.iter().any(|it| it == name);
            if let Some(name) = NEEDS.into_iter().find(|name| !has(name)) {
                return Err(format!("the driver has no {name:?}").into());
            }
            let has_modifiers = has(ext::image_drm_format_modifier::NAME);
            let has_semaphores = has(khr::external_semaphore_fd::NAME) && gives_sync_files(vulkan, physical);
            let has_foreign = has(ext::queue_family_foreign::NAME);
            let (family, properties) = queue(vulkan, physical).ok_or("the GPU has no queue that copies")?;

            let mut names: Vec<_> = NEEDS.iter().map(|name| name.as_ptr()).collect();
            names.extend(has_modifiers.then(|| ext::image_drm_format_modifier::NAME.as_ptr()));
            // From 1.2 on it is in Vulkan itself, and a driver need not name it.
            names.extend(has(khr::image_format_list::NAME).then(|| khr::image_format_list::NAME.as_ptr()));
            names.extend(has_semaphores.then(|| khr::external_semaphore_fd::NAME.as_ptr()));
            names.extend(has_foreign.then(|| ext::queue_family_foreign::NAME.as_ptr()));
            let queues = [vk::DeviceQueueCreateInfo::default().queue_family_index(family).queue_priorities(&[1.])];
            let info = vk::DeviceCreateInfo::default().queue_create_infos(&queues).enabled_extension_names(&names);
            let device = vulkan.create_device(physical, &info, None)?;
            let gpu = Gpu {
                memory: khr::external_memory_fd::Device::new(vulkan, &device),
                semaphores: khr::external_semaphore_fd::Device::new(vulkan, &device),
                instance: instance.0.take().ok_or("no instance")?,
                _library: library,
                physical,
                device,
                has_modifiers,
            };

            let step = properties.min_image_transfer_granularity;
            let mut opened = Self {
                copies_only: !properties.queue_flags.intersects(NOTHING_ELSE),
                queue: gpu.device.get_device_queue(family, 0),
                family,
                step: (step.width > 0 && step.height > 0).then_some((step.width as i32, step.height as i32)),
                others: if has_foreign { vk::QUEUE_FAMILY_FOREIGN_EXT } else { vk::QUEUE_FAMILY_EXTERNAL },
                gpu,
                pool: vk::CommandPool::null(),
                commands: vk::CommandBuffer::null(),
                fence: vk::Fence::null(),
                is_busy: false,
                semaphore: None,
                seen: Vec::new(),
            };
            // What is made from here on goes with it when the next one fails.
            let device = &opened.gpu.device;
            let info = vk::CommandPoolCreateInfo::default()
                .queue_family_index(family)
                .flags(vk::CommandPoolCreateFlags::RESET_COMMAND_BUFFER);
            opened.pool = device.create_command_pool(&info, None)?;
            let info = vk::CommandBufferAllocateInfo::default().command_pool(opened.pool).command_buffer_count(1);
            opened.commands = device.allocate_command_buffers(&info)?.pop().ok_or("no commands")?;
            opened.fence = device.create_fence(&vk::FenceCreateInfo::default(), None)?;
            if has_semaphores {
                let mut export = vk::ExportSemaphoreCreateInfo::default().handle_types(SYNC_FILE);
                let info = vk::SemaphoreCreateInfo::default().push_next(&mut export);
                opened.semaphore = Some(device.create_semaphore(&info, None)?);
            }
            Ok(opened)
        }
    }

    /// The layouts that it copies a format from. A driver can read more of them by EGL: NVIDIA's gives its windows a compressed
    /// one that its Vulkan does not list.
    pub(super) fn layouts(&self, code: Fourcc) -> Vec<Modifier> {
        let Some(format) = named(code).ok().filter(|_| self.gpu.has_modifiers) else { return vec![Modifier::Linear] };
        let (instance, physical) = (&self.gpu.instance, self.gpu.physical);
        let mut count = vk::DrmFormatModifierPropertiesListEXT::default();
        let mut asked = vk::FormatProperties2::default().push_next(&mut count);
        // SAFETY: the GPU is of this instance, and the second time there is room for as many as it said the first time.
        unsafe { instance.get_physical_device_format_properties2(physical, format, &mut asked) };
        let mut all = vec![vk::DrmFormatModifierPropertiesEXT::default(); count.drm_format_modifier_count as usize];
        let mut list = vk::DrmFormatModifierPropertiesListEXT::default().drm_format_modifier_properties(&mut all);
        let mut asked = vk::FormatProperties2::default().push_next(&mut list);
        unsafe { instance.get_physical_device_format_properties2(physical, format, &mut asked) };
        let is_read = |it: &&vk::DrmFormatModifierPropertiesEXT| {
            it.drm_format_modifier_plane_count == 1
                && it.drm_format_modifier_tiling_features.contains(vk::FormatFeatureFlags::TRANSFER_SRC)
        };
        all.iter().filter(is_read).map(|it| it.drm_format_modifier.into()).collect()
    }

    /// Begins to copy pieces of one buffer to the same place in another one, whose rows are one after the other, and gives the
    /// fence that ends with it. Without one [`wait`](Self::wait) says when it is done. Nobody may be drawing into the first.
    pub(super) fn copy(&mut self, from: &Dmabuf, pieces: &[Piece], into: &Dmabuf) -> Result<Option<OwnedFd>, Failure> {
        self.wait()?;
        self.forget_gone();
        let size = from.size();
        let (source, target) = (self.see(from, false)?, self.see(into, true)?);
        let (at, row) = first_plane(into)?;
        let pieces = pieces.iter().filter_map(|piece| self.whole_steps(source, *piece, size));
        let pieces: Vec<_> = pieces.filter(|piece| Rectangle::from_size(into.size()).contains_rect(*piece)).collect();
        if pieces.is_empty() {
            return Ok(None);
        }
        let all =
            vk::ImageSubresourceRange::default().aspect_mask(vk::ImageAspectFlags::COLOR).level_count(1).layer_count(1);
        let (reads, writes) = (vk::AccessFlags::TRANSFER_READ, vk::AccessFlags::TRANSFER_WRITE);
        let buffer = |buffer, access, takes: bool| {
            let (before, after) =
                if takes { (vk::AccessFlags::empty(), access) } else { (access, vk::AccessFlags::empty()) };
            let (had, has) = if takes { (self.others, self.family) } else { (self.family, self.others) };
            vk::BufferMemoryBarrier::default()
                .buffer(buffer)
                .size(vk::WHOLE_SIZE)
                .src_access_mask(before)
                .dst_access_mask(after)
                .src_queue_family_index(had)
                .dst_queue_family_index(has)
        };
        let image = |takes: bool| {
            let (general, ours) = (vk::ImageLayout::GENERAL, vk::ImageLayout::TRANSFER_SRC_OPTIMAL);
            let barrier = vk::ImageMemoryBarrier::default().image(source.image).subresource_range(all);
            if takes {
                barrier.old_layout(general).new_layout(ours).dst_access_mask(reads)
            } else {
                barrier.old_layout(ours).new_layout(general).src_access_mask(reads)
            }
            .src_queue_family_index(if takes { self.others } else { self.family })
            .dst_queue_family_index(if takes { self.family } else { self.others })
        };
        let is_image = source.image != vk::Image::null();
        let barriers = |takes: bool| {
            let mut buffers = vec![buffer(target.buffer, writes, takes)];
            buffers.extend((!is_image).then(|| buffer(source.buffer, reads, takes)));
            (buffers, is_image.then(|| image(takes)))
        };

        let (device, commands) = (&self.gpu.device, self.commands);
        let (top, copy, end) = (
            vk::PipelineStageFlags::TOP_OF_PIPE,
            vk::PipelineStageFlags::TRANSFER,
            vk::PipelineStageFlags::BOTTOM_OF_PIPE,
        );
        let none = vk::DependencyFlags::empty();
        // SAFETY: the last copy was waited for, so nothing else has the commands, the fence or the semaphore. The pieces are
        // inside of both pictures, and `see` has looked that those are inside of their memory.
        unsafe {
            let once = vk::CommandBufferBeginInfo::default().flags(vk::CommandBufferUsageFlags::ONE_TIME_SUBMIT);
            device.begin_command_buffer(commands, &once)?;
            let (buffers, images) = barriers(true);
            device.cmd_pipeline_barrier(commands, top, copy, none, &[], &buffers, images.as_slice());
            if is_image {
                let regions: Vec<_> = pieces.iter().map(|piece| of_image(piece, at, row)).collect();
                let layout = vk::ImageLayout::TRANSFER_SRC_OPTIMAL;
                device.cmd_copy_image_to_buffer(commands, source.image, layout, target.buffer, &regions);
            } else {
                let plane = first_plane(from)?;
                let regions: Vec<_> = pieces.iter().flat_map(|piece| of_rows(piece, plane, (at, row))).collect();
                device.cmd_copy_buffer(commands, source.buffer, target.buffer, &regions);
            }
            let (buffers, images) = barriers(false);
            device.cmd_pipeline_barrier(commands, copy, end, none, &[], &buffers, images.as_slice());
            device.end_command_buffer(commands)?;

            let commands = [commands];
            let submit =
                vk::SubmitInfo::default().command_buffers(&commands).signal_semaphores(self.semaphore.as_slice());
            device.queue_submit(self.queue, &[submit], self.fence)?;
        }
        self.is_busy = true;
        let Some(semaphore) = self.semaphore else { return Ok(None) };
        let info = vk::SemaphoreGetFdInfoKHR::default().semaphore(semaphore).handle_type(SYNC_FILE);
        // SAFETY: the copy that signals it was handed over. What comes back is ours, and -1 says that it is done already.
        match unsafe { self.gpu.semaphores.get_semaphore_fd(&info) } {
            Ok(file) => Ok((file >= 0).then(|| unsafe { OwnedFd::from_raw_fd(file) })),
            // It stays signalled when nobody takes that away, and may not be signalled again.
            Err(error) => {
                tracing::warn!(%error, "copies by Vulkan are waited for here from now on");
                self.wait()?;
                self.semaphore = None;
                // SAFETY: the copy that signalled it is done.
                unsafe { self.gpu.device.destroy_semaphore(semaphore, None) };
                Ok(None)
            }
        }
    }

    /// Until the last copy is done. What it had can be used again.
    pub(super) fn wait(&mut self) -> Result<(), Failure> {
        if self.is_busy {
            self.finish()?;
            // SAFETY: the fence is this device's, and the queue has done with it.
            unsafe { self.gpu.device.reset_fences(&[self.fence])? };
            self.is_busy = false;
        }
        Ok(())
    }

    /// The same as another GPU does it by the fence of a copy, of which this one is not told.
    pub(super) fn finish(&self) -> Result<(), Failure> {
        if self.is_busy {
            // SAFETY: the fence is this device's, and was handed over with the copy.
            unsafe { self.gpu.device.wait_for_fences(&[self.fence], true, u64::MAX)? };
        }
        Ok(())
    }

    pub(super) fn is_busy(&self) -> bool {
        self.is_busy
    }

    /// Lets go of buffers that nobody else has any more.
    pub(super) fn forget_gone(&mut self) {
        if !self.is_busy {
            for (_, seen) in self.seen.extract_if(.., |(buffer, _)| buffer.is_gone()) {
                self.gpu.forget(seen);
            }
        }
    }

    pub(super) fn buffers(&self) -> usize {
        self.seen.len()
    }

    /// The piece as large as the queue wants it.
    fn whole_steps(&self, source: Seen, piece: Piece, size: Size<i32, Pixels>) -> Option<Piece> {
        let all = Rectangle::from_size(size);
        let piece = piece.intersection(all).filter(|piece| !piece.is_empty())?;
        if source.image == vk::Image::null() {
            return Some(piece);
        }
        let Some((width, height)) = self.step else { return Some(all) };
        let (left, top) = (piece.loc.x / width * width, piece.loc.y / height * height);
        let right = (piece.loc.x + piece.size.w + width - 1) / width * width;
        let bottom = (piece.loc.y + piece.size.h + height - 1) / height * height;
        Rectangle::new((left, top).into(), (right - left, bottom - top).into()).intersection(all)
    }

    fn see(&mut self, dmabuf: &Dmabuf, is_target: bool) -> Result<Seen, Failure> {
        let weak = dmabuf.weak();
        if let Some((_, seen)) = self.seen.iter().find(|(buffer, _)| *buffer == weak) {
            return Ok(*seen);
        }
        let mut seen = Seen::default();
        // How much memory a picture needs is told without where it begins, so one that begins later goes as bytes, which only
        // rows one after the other can.
        let begins = first_plane(dmabuf)?.0 == 0;
        // SAFETY: what is made on the way goes again if a later step fails, and nothing was done with it by then.
        let done = unsafe {
            if self.gpu.has_modifiers && !is_target && begins {
                self.gpu.see_image(dmabuf, &mut seen)
            } else {
                self.gpu.see_buffer(dmabuf, &mut seen)
            }
        };
        if let Err(error) = done {
            self.gpu.forget(seen);
            return Err(error);
        }
        self.seen.push((weak, seen));
        Ok(seen)
    }
}

impl Drop for Vulkan {
    fn drop(&mut self) {
        let device = &self.gpu.device;
        // SAFETY: after the wait the GPU has done with all of it, also when it was lost.
        unsafe {
            let _ = device.device_wait_idle();
            self.seen.drain(..).for_each(|(_, seen)| self.gpu.forget(seen));
            self.semaphore.into_iter().for_each(|semaphore| device.destroy_semaphore(semaphore, None));
            device.destroy_fence(self.fence, None);
            device.destroy_command_pool(self.pool, None);
        }
    }
}

impl Drop for Gpu {
    fn drop(&mut self) {
        // SAFETY: all that was made with it is gone by now.
        unsafe {
            self.device.destroy_device(None);
            self.instance.destroy_instance(None);
        }
    }
}

impl Gpu {
    /// The GPU has to have done with it.
    fn forget(&self, seen: Seen) {
        // SAFETY: nothing else has the handles, and one that was never made may be given back as well.
        unsafe {
            self.device.destroy_image(seen.image, None);
            self.device.destroy_buffer(seen.buffer, None);
            self.device.free_memory(seen.memory, None);
        }
    }

    /// As bytes, whose rows are where the buffer says.
    unsafe fn see_buffer(&self, dmabuf: &Dmabuf, seen: &mut Seen) -> Result<(), Failure> {
        if dmabuf.format().modifier != Modifier::Linear {
            return Err("its rows are not one after the other".into());
        }
        let bytes = bytes(dmabuf)?;
        let mut external = vk::ExternalMemoryBufferCreateInfo::default().handle_types(DMABUF);
        let usage = vk::BufferUsageFlags::TRANSFER_SRC | vk::BufferUsageFlags::TRANSFER_DST;
        let info = vk::BufferCreateInfo::default().size(bytes).usage(usage).push_next(&mut external);
        // SAFETY: the caller's.
        unsafe {
            seen.buffer = self.device.create_buffer(&info, None)?;
            let needs = self.device.get_buffer_memory_requirements(seen.buffer);
            seen.memory = self.take_memory(dmabuf, needs.memory_type_bits, bytes, None)?;
            self.device.bind_buffer_memory(seen.buffer, seen.memory, 0)?;
        }
        Ok(())
    }

    /// As a picture, in the layout that its modifier names.
    unsafe fn see_image(&self, dmabuf: &Dmabuf, seen: &mut Seen) -> Result<(), Failure> {
        let ((at, row), bytes) = (first_plane(dmabuf)?, bytes(dmabuf)?);
        let format = named(dmabuf.format().code)?;
        let modifier = u64::from(dmabuf.format().modifier);
        let (tiling, usage) = (vk::ImageTiling::DRM_FORMAT_MODIFIER_EXT, vk::ImageUsageFlags::TRANSFER_SRC);

        let mut of_modifier = vk::PhysicalDeviceImageDrmFormatModifierInfoEXT::default().drm_format_modifier(modifier);
        let mut of_memory = vk::PhysicalDeviceExternalImageFormatInfo::default().handle_type(DMABUF);
        let asked = vk::PhysicalDeviceImageFormatInfo2::default()
            .format(format)
            .ty(vk::ImageType::TYPE_2D)
            .tiling(tiling)
            .usage(usage)
            .push_next(&mut of_modifier)
            .push_next(&mut of_memory);
        let mut limits = vk::ImageFormatProperties2::default();

        let rows = [vk::SubresourceLayout { offset: at, row_pitch: row, ..Default::default() }];
        let mut layout = vk::ImageDrmFormatModifierExplicitCreateInfoEXT::default()
            .drm_format_modifier(modifier)
            .plane_layouts(&rows);
        let mut external = vk::ExternalMemoryImageCreateInfo::default().handle_types(DMABUF);
        let info = vk::ImageCreateInfo::default()
            .image_type(vk::ImageType::TYPE_2D)
            .format(format)
            .extent(vk::Extent3D { width: dmabuf.width(), height: dmabuf.height(), depth: 1 })
            .mip_levels(1)
            .array_layers(1)
            .samples(vk::SampleCountFlags::TYPE_1)
            .tiling(tiling)
            .usage(usage)
            .push_next(&mut layout)
            .push_next(&mut external);
        // SAFETY: the caller's.
        unsafe {
            self.instance.get_physical_device_image_format_properties2(self.physical, &asked, &mut limits)?;
            let most = limits.image_format_properties.max_extent;
            if dmabuf.width() > most.width || dmabuf.height() > most.height {
                return Err("it is larger than the GPU takes".into());
            }
            seen.image = self.device.create_image(&info, None)?;
            let needs = self.device.get_image_memory_requirements(seen.image);
            if needs.size > bytes {
                return Err(format!("it has {bytes} bytes and needs {}", needs.size).into());
            }
            seen.memory = self.take_memory(dmabuf, needs.memory_type_bits, needs.size, Some(seen.image))?;
            self.device.bind_image_memory(seen.image, seen.memory, 0)?;
        }
        Ok(())
    }

    unsafe fn take_memory(
        &self,
        dmabuf: &Dmabuf,
        kinds: u32,
        bytes: u64,
        image: Option<vk::Image>,
    ) -> Result<vk::DeviceMemory, Failure> {
        let file = dmabuf.handles().next().ok_or("it has no memory")?.as_fd().try_clone_to_owned()?;
        let mut takes = vk::MemoryFdPropertiesKHR::default();
        // SAFETY: the caller's. A copy of the file is the driver's from when it has taken the memory.
        unsafe {
            self.memory.get_memory_fd_properties(DMABUF, file.as_raw_fd(), &mut takes)?;
            let kinds = kinds & takes.memory_type_bits;
            if kinds == 0 {
                return Err("the GPU has no kind of memory for it".into());
            }
            let mut import = vk::ImportMemoryFdInfoKHR::default().handle_type(DMABUF).fd(file.as_raw_fd());
            let mut alone = vk::MemoryDedicatedAllocateInfo::default().image(image.unwrap_or_default());
            let mut info = vk::MemoryAllocateInfo::default()
                .allocation_size(bytes)
                .memory_type_index(kinds.trailing_zeros())
                .push_next(&mut import);
            if image.is_some() {
                info = info.push_next(&mut alone);
            }
            let memory = self.device.allocate_memory(&info, None)?;
            let _ = file.into_raw_fd();
            Ok(memory)
        }
    }
}

/// Whether nothing more can be done with the device that this came from.
pub(super) fn is_lost(error: &Failure) -> bool {
    error.downcast_ref() == Some(&vk::Result::ERROR_DEVICE_LOST)
}

/// What a driver says of a device that is lost.
pub(super) fn lost() -> Failure {
    vk::Result::ERROR_DEVICE_LOST.into()
}

/// What Vulkan calls a format.
fn named(code: Fourcc) -> Result<vk::Format, Failure> {
    Ok(match code {
        Fourcc::Argb8888 | Fourcc::Xrgb8888 => vk::Format::B8G8R8A8_UNORM,
        Fourcc::Abgr8888 | Fourcc::Xbgr8888 => vk::Format::R8G8B8A8_UNORM,
        Fourcc::Argb2101010 | Fourcc::Xrgb2101010 => vk::Format::A2R10G10B10_UNORM_PACK32,
        Fourcc::Abgr2101010 | Fourcc::Xbgr2101010 => vk::Format::A2B10G10R10_UNORM_PACK32,
        other => return Err(format!("no copies of {other}").into()),
    })
}

/// Where the rows begin, and how many bytes they are apart.
fn first_plane(dmabuf: &Dmabuf) -> Result<(u64, u64), Failure> {
    if dmabuf.num_planes() != 1 {
        return Err("it has more than one plane".into());
    }
    let plane = dmabuf.offsets().zip(dmabuf.strides()).next().ok_or("it has no memory")?;
    Ok((plane.0.into(), plane.1.into()))
}

/// How large its memory is. A client says itself where its rows are, so they may be outside of it, which is an error here.
/// Where the rows of another layout end only the driver knows.
fn bytes(dmabuf: &Dmabuf) -> Result<u64, Failure> {
    let file = dmabuf.handles().next().ok_or("it has no memory")?;
    let bytes = rustix::fs::seek(file, rustix::fs::SeekFrom::End(0))?;
    let ((at, row), width, height) = (first_plane(dmabuf)?, u64::from(dmabuf.width()), u64::from(dmabuf.height()));
    let is_linear = dmabuf.format().modifier == Modifier::Linear;
    if at >= bytes || (is_linear && (row < width * 4 || row * height > bytes - at)) {
        return Err("its rows are not inside of its memory".into());
    }
    Ok(bytes)
}

/// The byte where a piece begins.
fn start(piece: &Piece, (at, row): (u64, u64)) -> u64 {
    at + piece.loc.y as u64 * row + piece.loc.x as u64 * 4
}

fn of_rows(piece: &Piece, from: (u64, u64), into: (u64, u64)) -> impl Iterator<Item = vk::BufferCopy> + use<> {
    let (source, target, size) = (start(piece, from), start(piece, into), piece.size.w as u64 * 4);
    (0..piece.size.h as u64).map(move |y| vk::BufferCopy {
        src_offset: source + y * from.1,
        dst_offset: target + y * into.1,
        size,
    })
}

fn of_image(piece: &Piece, at: u64, row: u64) -> vk::BufferImageCopy {
    vk::BufferImageCopy::default()
        .buffer_offset(start(piece, (at, row)))
        .buffer_row_length((row / 4) as u32)
        .image_subresource(COLOUR)
        .image_offset(vk::Offset3D { x: piece.loc.x, y: piece.loc.y, z: 0 })
        .image_extent(vk::Extent3D { width: piece.size.w as u32, height: piece.size.h as u32, depth: 1 })
}

unsafe fn extensions(vulkan: &ash::Instance, physical: vk::PhysicalDevice) -> Result<Vec<std::ffi::CString>, Failure> {
    // SAFETY: the caller's.
    let all = unsafe { vulkan.enumerate_device_extension_properties(physical)? };
    Ok(all.iter().filter_map(|it| it.extension_name_as_c_str().ok().map(CStr::to_owned)).collect())
}

/// The driver of the GPU with this node, or the one that draws on the processor.
unsafe fn find(vulkan: &ash::Instance, node: Option<(i64, i64)>) -> Result<Option<vk::PhysicalDevice>, Failure> {
    // SAFETY: the caller's.
    unsafe {
        for physical in vulkan.enumerate_physical_devices()? {
            let properties = vulkan.get_physical_device_properties(physical);
            // What is asked of it here came with that version, whatever the loader has.
            if properties.api_version < vk::API_VERSION_1_1 {
                continue;
            }
            let is_it = match node {
                None => properties.device_type == vk::PhysicalDeviceType::CPU,
                Some(node)
                    if extensions(vulkan, physical)?.iter().any(|it| **it == *ext::physical_device_drm::NAME) =>
                {
                    let mut drm = vk::PhysicalDeviceDrmPropertiesEXT::default();
                    let mut all = vk::PhysicalDeviceProperties2::default().push_next(&mut drm);
                    vulkan.get_physical_device_properties2(physical, &mut all);
                    drm.has_render == vk::TRUE && (drm.render_major, drm.render_minor) == node
                }
                Some(_) => false,
            };
            if is_it {
                return Ok(Some(physical));
            }
        }
    }
    Ok(None)
}

/// The queue that does nothing but copy, or the first that can.
unsafe fn queue(vulkan: &ash::Instance, physical: vk::PhysicalDevice) -> Option<(u32, vk::QueueFamilyProperties)> {
    // SAFETY: the caller's.
    let all = unsafe { vulkan.get_physical_device_queue_family_properties(physical) };
    // One that draws or computes copies too, and need not say so.
    let copies = vk::QueueFlags::TRANSFER | vk::QueueFlags::GRAPHICS | vk::QueueFlags::COMPUTE;
    let all = (0..).zip(all).filter(|(_, it)| it.queue_count > 0 && it.queue_flags.intersects(copies));
    all.min_by_key(|(_, it)| it.queue_flags.intersects(NOTHING_ELSE))
}

unsafe fn gives_sync_files(vulkan: &ash::Instance, physical: vk::PhysicalDevice) -> bool {
    let info = vk::PhysicalDeviceExternalSemaphoreInfo::default().handle_type(SYNC_FILE);
    let mut said = vk::ExternalSemaphoreProperties::default();
    // SAFETY: the caller's.
    unsafe { vulkan.get_physical_device_external_semaphore_properties(physical, &info, &mut said) };
    said.external_semaphore_features.contains(vk::ExternalSemaphoreFeatureFlags::EXPORTABLE)
}

#[cfg(test)]
mod tests {
    use smithay::backend::allocator::dmabuf::DmabufFlags;

    use super::*;

    #[test]
    fn a_piece_is_copied_row_by_row_to_its_place() {
        let piece = Piece::new((3, 2).into(), (5, 2).into());
        let regions: Vec<_> = of_rows(&piece, (100, 400), (0, 256)).collect();
        let bytes = regions.iter().map(|it| (it.src_offset, it.dst_offset, it.size)).collect::<Vec<_>>();
        assert_eq!(bytes, [(912, 524, 20), (1312, 780, 20)]);
        let region = of_image(&piece, 0, 256);
        assert_eq!((region.buffer_offset, region.buffer_row_length), (524, 64));
    }

    #[test]
    fn rows_outside_of_the_memory_are_refused() {
        let buffer = |at: u32, row: u32| {
            let memory = rustix::fs::memfd_create("test", rustix::fs::MemfdFlags::CLOEXEC).unwrap();
            rustix::fs::ftruncate(&memory, 4096).unwrap();
            let mut buffer = Dmabuf::builder((64, 16), Fourcc::Argb8888, Modifier::Linear, DmabufFlags::empty());
            buffer.add_plane(memory, at, row);
            bytes(&buffer.build().unwrap()).is_ok()
        };
        assert!(buffer(0, 256));
        for (at, row) in [(1, 256), (0, 257), (0, 255), (4096, 256), (u32::MAX, u32::MAX)] {
            assert!(!buffer(at, row), "{at} {row}");
        }
    }
}
