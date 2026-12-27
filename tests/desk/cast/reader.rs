//! A program that reads a stream of PipeWire, as an app in a call does.

use std::{
    cell::{Cell, RefCell},
    io::Cursor,
    os::fd::BorrowedFd,
    path::Path,
    process::{Child, Command},
    ptr::null_mut,
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
        mpsc::{self, Receiver, RecvTimeoutError},
    },
    thread::JoinHandle,
    time::{Duration, Instant},
};

use dwerg_test::Image;
use pipewire::{
    channel::{Sender, channel},
    client::Client,
    context::ContextRc,
    link::Link,
    main_loop::MainLoopRc,
    properties::properties,
    spa::{
        param::{
            ParamType,
            format::{FormatProperties, MediaSubtype, MediaType},
            video::{VideoFormat, VideoInfoRaw},
        },
        pod::{ChoiceValue, Object, Pod, Property, PropertyFlags, Value, serialize::PodSerializer},
        sys,
        utils::{Choice, ChoiceEnum, ChoiceFlags, Direction, Fraction, Id, Rectangle, SpaTypes},
    },
    stream::{StreamFlags, StreamRc, StreamState},
    types::ObjectType,
};
use rustix::mm::{MapFlags, ProtFlags, mmap, munmap};

/// The layout that a driver chooses and does not say, `DRM_FORMAT_MOD_INVALID`.
pub const UNNAMED: i64 = 0x00ff_ffff_ffff_ffff;

/// A PipeWire of the test's own.
pub struct PipeWire(Child);

impl PipeWire {
    /// Starts it and has this process use it. Each test is a process of its own.
    pub fn start(folder: &Path) -> Self {
        let file = folder.join("cast.conf");
        std::fs::write(&file, include_str!("pipewire.conf")).unwrap();
        let mut program = Command::new("pipewire");
        program.arg("-c").arg(file).env("XDG_RUNTIME_DIR", folder);
        for name in ["PIPEWIRE_REMOTE", "PIPEWIRE_RUNTIME_DIR", "DBUS_SESSION_BUS_ADDRESS"] {
            program.env_remove(name);
        }
        let own = Self(program.spawn().unwrap());
        let socket = folder.join("pipewire-0");
        let deadline = Instant::now() + Duration::from_secs(20);
        while !socket.exists() {
            assert!(Instant::now() < deadline, "PipeWire does not start");
            std::thread::sleep(Duration::from_millis(5));
        }
        // SAFETY: no other thread of this process reads the environment yet.
        unsafe { std::env::set_var("PIPEWIRE_REMOTE", socket) };
        own
    }
}

impl Drop for PipeWire {
    fn drop(&mut self) {
        self.0.kill().unwrap();
        self.0.wait().unwrap();
    }
}

/// Tells the program that has a node what WirePlumber does when the link to a reader of it fails.
pub fn say_that_a_link_failed(node: u32) {
    let main = MainLoopRc::new(None).unwrap();
    let core = ContextRc::new(&main, None).unwrap().connect_rc(None).unwrap();
    let registry = core.get_registry_rc().unwrap();
    let (clients, owner) = (Rc::new(RefCell::new(Vec::new())), Rc::new(Cell::new(None)));
    let (finds, owns) = (clients.clone(), owner.clone());
    let _registry = registry
        .add_listener_local()
        .global(move |global| match global.type_ {
            ObjectType::Client => finds.borrow_mut().push(global.to_owned()),
            ObjectType::Node if global.id == node => {
                owns.set(global.props.and_then(|about| about.get("client.id")?.parse::<u32>().ok()));
            }
            _ => {}
        })
        .register();
    let round = || {
        let (own, quits) = (core.sync(0).unwrap(), main.clone());
        let _core = core
            .add_listener_local()
            .done(move |_, seq| {
                if seq == own {
                    quits.quit()
                }
            })
            .register();
        main.run();
    };
    round();
    let clients = clients.borrow();
    let client = clients.iter().find(|client| Some(client.id) == owner.get()).unwrap();
    let client: Client = registry.bind(client).unwrap();
    client.error(node, -32, "Format negotiation failed");
    round();
}

/// What came with one buffer.
#[derive(Debug)]
pub struct Picture {
    /// None when only the pointer moved.
    pub image: Option<Image>,
    pub is_of_gpu: bool,
    /// What is different: left, top, width and height.
    pub changed: Vec<[i32; 4]>,
    /// Where the pointer is, with its picture if it has one.
    pub pointer: Option<((i32, i32), Option<Image>)>,
}

/// What a reader does with its buffers.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Gives {
    Back,
    /// It says of each that it has one.
    None,
    /// All but the first, which it never gets again.
    AllButFirst(i32),
}

/// It reads until it is dropped.
pub struct Reader {
    pictures: Receiver<Picture>,
    /// `false` ends it, `true` has it agree on the same format again.
    says: Sender<bool>,
    agreed: Arc<AtomicUsize>,
    thread: Option<JoinHandle<()>>,
}

impl Drop for Reader {
    fn drop(&mut self) {
        self.says.send(false).ok();
        self.thread.take().unwrap().join().ok();
    }
}

impl Reader {
    /// Reads a node, at most so many pictures a second when it says a number.
    pub fn start(node: u32, rate: Option<u32>) -> Self {
        Self::with(node, vec![format(rate, None)], Gives::Back)
    }

    /// One that gets buffers and gives none of them back before it ends.
    pub fn that_hangs(node: u32) -> Self {
        Self::with(node, vec![format(None, None)], Gives::None)
    }

    /// One that keeps the first buffer for as long as it reads, and takes so many at most.
    pub fn that_keeps(node: u32, most: i32) -> Self {
        Self::with(node, vec![format(None, None)], Gives::AllButFirst(most))
    }

    /// The same with buffers in memory of a GPU, and nothing when there are none.
    pub fn of_gpu(node: u32) -> Self {
        // The plain layout, which can be read without a GPU.
        Self::with(node, vec![format(None, Some(0))], Gives::Back)
    }

    /// One on another GPU, which has only the layout without a name in common with the first, or memory that is shared.
    pub fn of_another_gpu(node: u32) -> Self {
        Self::with(node, vec![format(None, Some(UNNAMED)), format(None, None)], Gives::Back)
    }

    fn with(node: u32, formats: Vec<Vec<u8>>, does: Gives) -> Self {
        let (gives, pictures) = mpsc::channel();
        let (says, said) = channel();
        let agreed = Arc::new(AtomicUsize::new(0));
        let counts = agreed.clone();
        let thread = std::thread::spawn(move || read(node, formats, does, gives, said, counts));
        Self { pictures, says, agreed, thread: Some(thread) }
    }

    /// Has PipeWire make all buffers again, for pictures of the same size at another rate.
    pub fn agree_again(&self) {
        let before = self.agreed.load(Ordering::SeqCst);
        self.says.send(true).ok();
        let deadline = Instant::now() + Duration::from_secs(20);
        while self.agreed.load(Ordering::SeqCst) == before {
            assert!(Instant::now() < deadline, "no buffers come");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// The next buffer that comes while something is done again and again.
    pub fn next(&self, mut meanwhile: impl FnMut()) -> Picture {
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            match self.pictures.recv_timeout(Duration::from_millis(2)) {
                Ok(picture) => return picture,
                Err(RecvTimeoutError::Timeout) => assert!(Instant::now() < deadline, "no picture comes"),
                Err(RecvTimeoutError::Disconnected) => panic!("the stream is over"),
            }
            meanwhile();
        }
    }

    /// The first picture for which something is so.
    pub fn until(&self, mut meanwhile: impl FnMut(), so: impl Fn(&Picture) -> bool) -> Picture {
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            let picture = self.next(&mut meanwhile);
            if so(&picture) {
                return picture;
            }
            assert!(Instant::now() < deadline, "no such picture comes");
        }
    }

    /// All that has come and was not looked at.
    pub fn rest(&self) -> Vec<Picture> {
        self.pictures.try_iter().collect()
    }
}

fn read(
    node: u32,
    formats: Vec<Vec<u8>>,
    does: Gives,
    gives: mpsc::Sender<Picture>,
    said: pipewire::channel::Receiver<bool>,
    agreed: Arc<AtomicUsize>,
) {
    let main = MainLoopRc::new(None).unwrap();
    let core = ContextRc::new(&main, None).unwrap().connect_rc(None).unwrap();
    let quits = main.downgrade();
    let about = properties! { "node.name" => "reader", "media.class" => "Stream/Input/Video" };
    let stream = StreamRc::new(core.clone(), "reader", about).unwrap();
    let agrees = stream.clone();
    let _said = said.attach(main.loop_(), move |goes_on| match goes_on {
        true => agrees.update_params(&mut [Pod::from_bytes(&format(Some(59), None)).unwrap()]).unwrap(),
        false => quits.upgrade().iter().for_each(|main| main.quit()),
    });
    let quits = main.downgrade();
    // The node takes a link once PipeWire has heard that it is active, which it is told right after this state.
    let (own, waits) = (Rc::new(Cell::new(None)), Rc::new(Cell::new(None)));
    let (reads, waited) = (own.clone(), waits.clone());
    let (links, link) = (core.clone(), RefCell::new(None::<Link>));
    // Named, since PipeWire looks for one that has no reader yet when it is only told the node.
    let (port, finds) = (Rc::new(Cell::new(None)), core.get_registry_rc().unwrap());
    let found = port.clone();
    let _finds = finds
        .add_listener_local()
        .global(move |global| {
            let is = |key, value: &str| global.props.is_some_and(|about| about.get(key) == Some(value));
            if global.type_ == ObjectType::Port && is("node.id", &node.to_string()) && is("port.direction", "out") {
                found.set(Some(global.id));
            }
        })
        .register();
    let done = move |_, seq| {
        if waited.get() == Some(seq)
            && let Some(own) = reads.take()
        {
            let ends = properties! {
                "link.output.node" => node.to_string(),
                "link.output.port" => port.get().unwrap().to_string(),
                "link.input.node" => own,
            };
            *link.borrow_mut() = Some(links.create_object("link-factory", &ends).unwrap());
        }
    };
    let _core = core.add_listener_local().done(done).register();
    let sizes = Rc::new(Cell::new((0, 0)));
    let read_size = sizes.clone();
    let (kept, ends) = (Cell::new(null_mut()), main.downgrade());
    let _listener = stream
        .add_local_listener::<()>()
        .state_changed(move |stream, (), _, now| match now {
            // No session manager is there to do it.
            StreamState::Paused if waits.get().is_none() => {
                own.set(Some(stream.node_id().to_string()));
                waits.set(Some(core.sync(0).unwrap()));
            }
            StreamState::Error(_) | StreamState::Unconnected => {
                quits.upgrade().iter().for_each(|main| main.quit());
            }
            _ => {}
        })
        .param_changed(move |stream, (), id, pod| {
            let Some(pod) = pod.filter(|_| id == ParamType::Format.as_raw()) else { return };
            let mut info = VideoInfoRaw::new();
            info.parse(pod).unwrap();
            sizes.set((info.size().width, info.size().height));
            let wants = [
                meta(sys::SPA_META_Header, size_of::<sys::spa_meta_header>()),
                meta(sys::SPA_META_VideoDamage, size_of::<sys::spa_meta_region>() * 16),
                meta(sys::SPA_META_Cursor, 48 + 256 * 256 * 4),
            ];
            let most = if let Gives::AllButFirst(most) = does { Some(at_most(most)) } else { None };
            let mut wants: Vec<_> = wants.iter().chain(&most).map(|bytes| Pod::from_bytes(bytes).unwrap()).collect();
            stream.update_params(&mut wants).unwrap();
        })
        .add_buffer(move |_, (), _| _ = agreed.fetch_add(1, Ordering::SeqCst))
        .process(move |stream, ()| {
            if does == Gives::None {
                gives.send(Picture { image: None, is_of_gpu: false, changed: Vec::new(), pointer: None }).ok();
                return;
            }
            loop {
                // SAFETY: what is taken goes back below, and nobody else has it until then.
                let raw = unsafe { stream.dequeue_raw_buffer() };
                if raw.is_null() {
                    break;
                }
                let picture = unsafe { picture(&*(*raw).buffer, read_size.get()) };
                if raw == kept.get() {
                    // No panic goes through PipeWire. The test hears that the stream is over.
                    eprintln!("it gets the buffer that it has");
                    ends.upgrade().iter().for_each(|main| main.quit());
                    return;
                }
                if matches!(does, Gives::AllButFirst(_)) && kept.get().is_null() {
                    kept.set(raw);
                } else {
                    unsafe { stream.queue_raw_buffer(raw) };
                }
                gives.send(picture).ok();
            }
        })
        .register()
        .unwrap();
    let mut formats: Vec<_> = formats.iter().map(|format| Pod::from_bytes(format).unwrap()).collect();
    stream.connect(Direction::Input, None, StreamFlags::empty(), &mut formats).unwrap();
    main.run();
}

/// Copies what a buffer has.
unsafe fn picture(buffer: &sys::spa_buffer, (width, height): (u32, u32)) -> Picture {
    let mut picture = Picture { image: None, is_of_gpu: false, changed: Vec::new(), pointer: None };
    // SAFETY: PipeWire says how long each part of the buffer is.
    unsafe {
        let data = &*buffer.datas;
        let chunk = &*data.chunk;
        if chunk.size > 0 {
            let stride = chunk.stride as u32;
            assert_eq!(chunk.size, stride * height);
            let memory = BorrowedFd::borrow_raw(data.fd as i32);
            let length = data.maxsize as usize;
            let all = mmap(null_mut(), length, ProtFlags::READ, MapFlags::SHARED, memory, 0).unwrap();
            let first = all.cast::<u8>().add(chunk.offset as usize);
            let mut whole = image(first, (stride / 4, height), true);
            munmap(all, length).unwrap();
            let rows = whole.pixels.chunks_exact(stride as usize);
            whole.pixels = rows.flat_map(|row| row[..width as usize * 4].to_vec()).collect();
            whole.width = width;
            picture.image = Some(whole);
            picture.is_of_gpu = data.type_ == sys::SPA_DATA_DmaBuf;
        }
        for meta in std::slice::from_raw_parts(buffer.metas, buffer.n_metas as usize) {
            match meta.type_ {
                sys::SPA_META_Header => {
                    let header = &*meta.data.cast::<sys::spa_meta_header>();
                    assert_eq!(header.flags & sys::SPA_META_HEADER_FLAG_CORRUPTED, 0, "OBS would not look at it");
                }
                sys::SPA_META_VideoDamage => {
                    let count = meta.size as usize / size_of::<sys::spa_meta_region>();
                    let all = std::slice::from_raw_parts(meta.data.cast::<sys::spa_meta_region>(), count);
                    let there = all.iter().map(|region| region.region).take_while(|region| region.size.width > 0);
                    picture.changed = there
                        .map(|part| [part.position.x, part.position.y, part.size.width as i32, part.size.height as i32])
                        .collect();
                }
                sys::SPA_META_Cursor => {
                    let cursor = &*meta.data.cast::<sys::spa_meta_cursor>();
                    let bitmap = meta.data.byte_add(cursor.bitmap_offset as usize);
                    let about = &*bitmap.cast::<sys::spa_meta_bitmap>();
                    let pixels = bitmap.byte_add(about.offset as usize).cast();
                    let size = (about.size.width, about.size.height);
                    let own = (about.offset > 0).then(|| image(pixels, size, false));
                    picture.pointer = (cursor.id != 0).then_some(((cursor.position.x, cursor.position.y), own));
                }
                _ => {}
            }
        }
    }
    picture
}

unsafe fn image(from: *const u8, (width, height): (u32, u32), opaque: bool) -> Image {
    // SAFETY: the caller has so many pixels there.
    let mut pixels = unsafe { std::slice::from_raw_parts(from, (width * height * 4) as usize) }.to_vec();
    for pixel in pixels.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
        if opaque {
            pixel[3] = 255;
        }
    }
    Image { width, height, pixels }
}

fn at_most(max: i32) -> Vec<u8> {
    let counts = ChoiceEnum::Range { default: max, min: 1, max };
    let count = Value::Choice(ChoiceValue::Int(Choice(ChoiceFlags::empty(), counts)));
    write(Object {
        type_: SpaTypes::ObjectParamBuffers.as_raw(),
        id: ParamType::Buffers.as_raw(),
        properties: vec![Property::new(sys::SPA_PARAM_BUFFERS_buffers, count)],
    })
}

fn meta(kind: u32, bytes: usize) -> Vec<u8> {
    let sizes = ChoiceEnum::Range { default: bytes as i32, min: 0, max: bytes as i32 };
    let size = Value::Choice(ChoiceValue::Int(Choice(ChoiceFlags::empty(), sizes)));
    write(Object {
        type_: SpaTypes::ObjectParamMeta.as_raw(),
        id: ParamType::Meta.as_raw(),
        properties: vec![
            Property::new(sys::SPA_PARAM_META_type, Value::Id(Id(kind))),
            Property::new(sys::SPA_PARAM_META_size, size),
        ],
    })
}

fn format(rate: Option<u32>, layout: Option<i64>) -> Vec<u8> {
    let of = |key: FormatProperties, value| Property::new(key.as_raw(), value);
    let side = |side| Rectangle { width: side, height: side };
    let sizes = ChoiceEnum::Range { default: side(320), min: side(1), max: side(8192) };
    let mut properties = vec![
        of(FormatProperties::MediaType, Value::Id(Id(MediaType::Video.as_raw()))),
        of(FormatProperties::MediaSubtype, Value::Id(Id(MediaSubtype::Raw.as_raw()))),
        of(FormatProperties::VideoFormat, Value::Id(Id(VideoFormat::BGRx.as_raw()))),
        of(FormatProperties::VideoSize, Value::Choice(ChoiceValue::Rectangle(Choice(ChoiceFlags::empty(), sizes)))),
    ];
    if let Some(num) = rate {
        properties.push(of(FormatProperties::VideoMaxFramerate, Value::Fraction(Fraction { num, denom: 1 })));
    }
    if let Some(layout) = layout {
        let key = FormatProperties::VideoModifier.as_raw();
        properties.push(Property { key, flags: PropertyFlags::MANDATORY, value: Value::Long(layout) });
    }
    write(Object { type_: SpaTypes::ObjectParamFormat.as_raw(), id: ParamType::EnumFormat.as_raw(), properties })
}

fn write(object: Object) -> Vec<u8> {
    PodSerializer::serialize(Cursor::new(Vec::new()), &Value::Object(object)).unwrap().0.into_inner()
}
