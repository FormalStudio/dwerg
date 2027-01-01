//! One frozen frame per display for selection, preview, clipboard and file.
mod editor;
mod freeze;
mod output;
mod picker;
mod record;

use crate::{
    model::{Desktop, Target},
    notifications::Notifications,
    surface::{self, Role, State, Surface, SurfaceEvent, SurfaceOptions},
};
use dwerg_ui::gpui::{
    App, AppContext, Bounds, Context, DispatchPhase, DisplayId, Entity, FocusHandle, HitboxBehavior, IntoElement,
    Pixels, Point, RenderImage, Styled, TouchDragEvent, TouchPhase, canvas, point, px, size,
};
pub(crate) use freeze::Source;
use image::{Frame, RgbaImage};
use std::sync::Arc;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Mode {
    Select,
    Screen,
    Window,
    /// Opens as `Select`, with recording already chosen.
    Record,
}

impl Mode {
    pub(crate) fn named(action: &str) -> Self {
        match action {
            "screenshot-screen" => Self::Screen,
            "screenshot-window" => Self::Window,
            "record" => Self::Record,
            _ => Self::Select,
        }
    }
}

struct Request {
    serial: Option<u32>,
    display: DisplayId,
    output: u32,
    name: String,
    room: Bounds<Pixels>,
    mode: Mode,
    targets: Vec<(u32, Bounds<Pixels>)>,
}

struct Frozen {
    surface: Option<Surface>,
    request: Request,
    pixels: RgbaImage,
    preview: Arc<RenderImage>,
    windows: std::collections::BTreeMap<u32, Arc<RenderImage>>,
    start: Option<Point<Pixels>>,
    pointer: Option<Point<Pixels>>,
    selected: Option<usize>,
}

pub(crate) struct Tool {
    desktop: Entity<Desktop>,
    notices: Entity<Notifications>,
    focus: FocusHandle,
    waiting: Vec<Request>,
    reading: bool,
    // The first display owns the toolbar and keyboard actions, even when another surface has focus.
    shots: Vec<Frozen>,
    video: bool,
    audio: record::Audio,
    stop: Option<(Arc<std::sync::atomic::AtomicBool>, u32)>,
    annotate: bool,
    editor: Option<editor::Editor>,
    closing: bool,
    generation: u64,
    delivery: Option<dwerg_ui::gpui::Task<()>>,
}

pub(crate) fn new(desktop: Entity<Desktop>, notices: Entity<Notifications>, cx: &mut App) -> Entity<Tool> {
    cx.new(|cx| {
        cx.subscribe(&notices, |tool: &mut Tool, _, edit: &crate::notifications::EditScreenshot, cx| {
            tool.reopen(edit.0.clone(), cx)
        })
        .detach();
        cx.subscribe(&desktop, |tool: &mut Tool, _, target: &Target, cx| tool.target(target, cx)).detach();
        cx.observe(&desktop, |tool, desktop, cx| {
            let model = desktop.read(cx);
            if let Some((stop, id)) = &tool.stop
                && (model.locked || !model.outputs.contains_key(id))
            {
                stop.store(true, std::sync::atomic::Ordering::Release);
            }
            if model.locked || tool.shots.iter().any(|shot| !shot.request.valid(model, cx)) {
                tool.waiting.clear();
                tool.reading = false;
                tool.remove(cx);
            }
        })
        .detach();
        Tool {
            desktop,
            notices,
            focus: cx.focus_handle(),
            waiting: Vec::new(),
            reading: false,
            shots: Vec::new(),
            video: false,
            audio: record::Audio::default(),
            stop: None,
            annotate: false,
            editor: None,
            closing: false,
            generation: 0,
            delivery: None,
        }
    })
}

impl Request {
    fn new(display: DisplayId, output: u32, info: &crate::model::Output, mode: Mode, serial: Option<u32>) -> Self {
        let room = Bounds { origin: Point::default(), size: size(px(info.size.0 as f32), px(info.size.1 as f32)) };
        Self { serial, display, output, name: info.name.clone(), room, mode, targets: Vec::new() }
    }

    fn valid(&self, model: &Desktop, cx: &App) -> bool {
        model.output(self.display, cx).is_some_and(|(id, output)| {
            id == self.output
                && output.name == self.name
                && self.room.size == size(px(output.size.0 as f32), px(output.size.1 as f32))
        })
    }
}

impl Tool {
    pub(crate) fn begin(&mut self, mode: Mode, on: Option<DisplayId>, cx: &mut Context<Self>) {
        self.start(mode, on, None, cx);
    }

    fn start(&mut self, mode: Mode, on: Option<DisplayId>, serial: Option<u32>, cx: &mut Context<Self>) {
        if let Some((stop, _)) = &self.stop {
            stop.store(true, std::sync::atomic::Ordering::Release);
            return;
        }
        // The last one only fades. Its windows are left out of the frozen picture.
        if self.closing {
            self.remove(cx);
        }
        let model = self.desktop.read(cx);
        if self.reading || !self.waiting.is_empty() || !self.shots.is_empty() || model.locked {
            return;
        }
        let Some(display) = on.or_else(|| model.in_use(cx)) else { return };
        let Some((output, info)) = model.output(display, cx) else { return };
        self.video = mode == Mode::Record;
        let mode = if self.video { Mode::Select } else { mode };
        self.waiting.push(Request::new(display, output, info, mode, serial));
        if !model.capture_targets(output) {
            self.target(&Target::Ready(output), cx);
        }
    }

    fn target(&mut self, target: &Target, cx: &mut Context<Self>) {
        if let Target::Frozen(output, serial, mode) = *target {
            let model = self.desktop.read(cx);
            if let Some(display) = model.outputs.get(&output).and_then(|info| model.display(info, cx)) {
                self.start(mode, Some(display), Some(serial), cx);
            }
            return;
        }
        let Some(pending) = self.waiting.last_mut() else { return };
        match *target {
            Target::Window(id, [x, y, w, h]) => {
                if self.desktop.read(cx).windows.contains_key(&id) {
                    let rect =
                        Bounds { origin: point(px(x as f32), px(y as f32)), size: size(px(w as f32), px(h as f32)) };
                    pending.targets.push((id, rect));
                }
                return;
            }
            Target::Ready(id) if pending.output != id => return,
            _ => {}
        }
        let mode = pending.mode;
        let model = self.desktop.read(cx);
        // The window events have no output id. Finish one list before asking for the next.
        if mode != Mode::Screen
            && let Some((output, info, display)) = model.outputs.iter().find_map(|(&id, info)| {
                if self.waiting.iter().any(|request| request.output == id) {
                    return None;
                }
                Some((id, info, model.display(info, cx)?))
            })
        {
            self.waiting.push(Request::new(display, output, info, mode, None));
            if !model.capture_targets(output) {
                self.target(&Target::Ready(output), cx);
            }
            return;
        }
        let requests = std::mem::take(&mut self.waiting);
        let Some(source) = surface::capture_source(cx) else { return self.failed(cx) };
        self.reading = true;
        let generation = self.generation;
        let desktop = model.capture_desktop();
        // Read every display before mapping any picker. The connection has a single batch limit.
        let pixels = cx.background_spawn(async move {
            let mut pictures = Vec::new();
            for request in requests {
                let windows = request.targets.iter().filter(|_| mode != Mode::Screen).map(|(id, _)| *id).collect();
                let (pixels, windows) = freeze::take(
                    source.clone(),
                    &request.name,
                    desktop.clone(),
                    windows,
                    freeze::Purpose::Still(request.serial),
                )?;
                let preview = (mode != Mode::Screen).then(|| drawable(pixels.clone()));
                let windows = windows.into_iter().map(|(id, image)| (id, drawable(image))).collect();
                pictures.push((request, pixels, windows, preview));
            }
            anyhow::Ok(pictures)
        });
        cx.spawn(async move |tool, cx| {
            let result = pixels.await;
            tool.update(cx, |tool, cx| {
                if generation != tool.generation {
                    return;
                }
                tool.reading = false;
                let pictures = match result {
                    Ok(pictures) => pictures,
                    Err(error) => {
                        tracing::warn!("screenshot: {error:#}");
                        return tool.failed(cx);
                    }
                };
                let model = tool.desktop.read(cx);
                if model.locked || pictures.iter().any(|(request, ..)| !request.valid(model, cx)) {
                    return;
                }
                let mut shots = Vec::new();
                for (request, pixels, windows, preview) in pictures {
                    let Some(preview) = preview else { return tool.deliver(Some(pixels), cx) };
                    shots.push(Frozen {
                        surface: None,
                        request,
                        pixels,
                        preview,
                        windows,
                        start: None,
                        pointer: None,
                        selected: None,
                    });
                }
                if shots.iter().all(|shot| shot.windows.is_empty()) {
                    shots[0].request.mode = Mode::Select;
                }
                tool.show(shots, cx);
            })
            .ok();
        })
        .detach();
    }

    fn reopen(&mut self, path: std::path::PathBuf, cx: &mut Context<Self>) {
        let model = self.desktop.read(cx);
        if model.locked || !self.waiting.is_empty() || self.reading || !self.shots.is_empty() {
            return;
        }
        let Some(display) = model.in_use(cx) else { return };
        let Some((output, info)) = model.output(display, cx) else { return };
        let request = Request::new(display, output, info, Mode::Screen, None);
        self.reading = true;
        let generation = self.generation;
        let read = cx.background_spawn(async move {
            let pixels = image::open(path)?.into_rgba8();
            let preview = drawable(pixels.clone());
            image::ImageResult::Ok((pixels, preview))
        });
        cx.spawn(async move |tool, cx| {
            let result = read.await;
            tool.update(cx, |tool, cx| {
                if generation != tool.generation {
                    return;
                }
                tool.reading = false;
                if !request.valid(tool.desktop.read(cx), cx) || tool.desktop.read(cx).locked {
                    return;
                }
                let Ok((pixels, preview)) = result else { return tool.failed(cx) };
                tool.editor = Some(editor::Editor::new());
                tool.show(
                    vec![Frozen {
                        surface: None,
                        request,
                        pixels,
                        preview,
                        windows: Default::default(),
                        start: None,
                        pointer: None,
                        selected: None,
                    }],
                    cx,
                );
            })
            .ok();
        })
        .detach();
    }

    fn failed(&mut self, cx: &mut Context<Self>) {
        self.deliver(None, cx);
    }

    fn show(&mut self, shots: Vec<Frozen>, cx: &mut Context<Self>) {
        let options: Vec<_> = shots
            .iter()
            .map(|shot| SurfaceOptions {
                role: Role::Dialog,
                name: "screenshot".into(),
                display: Some(shot.request.display),
                size: shot.request.room.size,
            })
            .collect();
        let view = cx.entity();
        let focus = self.focus.clone();
        let generation = self.generation;
        self.shots = shots;
        // Opening a GPUI window renders its root synchronously. Finish this entity update first.
        cx.defer(move |cx| {
            for (index, options) in options.into_iter().enumerate() {
                if view.read(cx).generation != generation {
                    return;
                }
                let weak = view.downgrade();
                let listener = move |event, cx: &mut App| {
                    if event == SurfaceEvent::Settled(State::Closed) {
                        weak.update(cx, |tool, cx| {
                            if tool.generation == generation && tool.closing {
                                tool.remove(cx);
                            }
                        })
                        .ok();
                    }
                };
                let surface = surface::open_surface(cx, options, listener, |window, cx| {
                    focus.focus(window, cx);
                    view.clone()
                });
                view.update(cx, |tool, cx| match surface {
                    Ok(surface) => {
                        surface.role().set_radius(0.);
                        surface.open();
                        tool.shots[index].surface = Some(surface);
                    }
                    Err(error) => {
                        tracing::warn!("screenshot picker: {error:#}");
                        tool.remove(cx);
                        tool.failed(cx);
                    }
                });
            }
        });
    }

    fn remove(&mut self, cx: &mut App) {
        self.generation = self.generation.wrapping_add(1);
        self.closing = false;
        self.video = false;
        self.audio = record::Audio::default();
        self.annotate = false;
        if let Some(image) = self.editor.take().and_then(|ed| ed.image) {
            cx.drop_image(image, None);
        }
        for shot in self.shots.drain(..) {
            shot.remove(cx);
        }
    }

    fn finish(&mut self, save: bool, cx: &mut Context<Self>) {
        if self.closing {
            return;
        }
        let Some(shot) = self.shots.first() else { return };
        if save && self.video && self.editor.is_none() {
            return self.record(cx);
        }
        if save {
            let Some(rect) = shot.selection() else { return };
            let pixels = if let Some((id, _)) = shot.window() {
                let Some(image) = shot.windows.get(&id) else { return };
                let size = image.size(0);
                let Some(mut pixels) = image
                    .as_bytes(0)
                    .and_then(|bytes| RgbaImage::from_raw(size.width.into(), size.height.into(), bytes.to_vec()))
                else {
                    return;
                };
                pixels.pixels_mut().for_each(|pixel| pixel.0.swap(0, 2));
                pixels
            } else {
                let [x, y, w, h] = crop(rect, shot.request.room, shot.pixels.dimensions());
                image::imageops::crop_imm(&shot.pixels, x, y, w, h).to_image()
            };
            if self.annotate && self.editor.is_none() {
                self.editor = Some(editor::Editor::new());
                for other in self.shots.drain(1..) {
                    // Destroying an open dialog suppresses keys meant for the editor.
                    if let Some(surface) = &other.surface {
                        surface.close();
                    }
                    cx.defer(move |cx| other.remove(cx));
                }
                if let Some(shot) = self.shots.first_mut() {
                    let old = std::mem::replace(&mut shot.preview, drawable(pixels.clone()));
                    let windows = std::mem::take(&mut shot.windows);
                    cx.defer(move |cx| {
                        cx.drop_image(old, None);
                        for image in windows.into_values() {
                            cx.drop_image(image, None);
                        }
                    });
                    shot.pixels = pixels;
                    shot.request.mode = Mode::Screen;
                    shot.start = None;
                }
                cx.notify();
                return;
            }
            self.deliver(Some(pixels), cx);
        }
        if let Some(image) = self.editor.take().and_then(|ed| ed.image) {
            cx.defer(move |cx| cx.drop_image(image, None));
        }
        self.video = false;
        self.audio = record::Audio::default();
        self.closing = true;
        for surface in self.shots.iter().filter_map(|shot| shot.surface.as_ref()) {
            surface.close();
        }
    }

    fn deliver(&mut self, pixels: Option<RgbaImage>, cx: &mut Context<Self>) {
        let mut editor = self.editor.take();
        if let Some(image) = editor.as_mut().and_then(|ed| ed.image.take()) {
            cx.defer(move |cx| cx.drop_image(image, None));
        }
        let notices = self.notices.clone();
        let previous = self.delivery.take();
        self.delivery = Some(cx.spawn(async move |_, cx| {
            if let Some(previous) = previous {
                previous.await;
            }
            let Some(mut pixels) = pixels else {
                notices.update(cx, |notices, cx| notices.screenshot(None, cx));
                return;
            };
            let thumb = cx
                .background_spawn(async move {
                    if let Some(editor) = editor {
                        editor.paint(&mut pixels, 1.);
                    }
                    let side = pixels.width().min(pixels.height());
                    let square = image::imageops::crop_imm(
                        &pixels,
                        (pixels.width() - side) / 2,
                        (pixels.height() - side) / 2,
                        side,
                        side,
                    );
                    let thumb = image::imageops::thumbnail(&*square, 100, 100);
                    (pixels, drawable(thumb))
                })
                .await;
            let result = match output::deliver(thumb.0, cx).await {
                Ok(saved) => Some((saved.path, saved.copied, thumb.1)),
                Err(error) => {
                    tracing::warn!("screenshot output: {error:#}");
                    None
                }
            };
            notices.update(cx, |notices, cx| notices.screenshot(result, cx));
        }));
    }
}

impl Frozen {
    fn remove(self, cx: &mut App) {
        cx.drop_image(self.preview, None);
        for image in self.windows.into_values() {
            cx.drop_image(image, None);
        }
        if let Some(surface) = self.surface {
            surface.window().update(cx, |_, window, _| window.remove_window()).ok();
        }
    }
}

/// Hears the fingers on what it lies in. GPUI makes a scroll of a finger that nothing claims, and never a drag of the
/// pointer.
fn touches<F: Fn(&mut Tool, &TouchDragEvent, &mut Context<Tool>) + 'static>(
    cx: &Context<Tool>,
    hear: F,
) -> impl IntoElement + use<F> {
    let tool = cx.weak_entity();
    canvas(
        |area, window, _| window.insert_hitbox(area, HitboxBehavior::Normal),
        move |_, area, window, _| {
            window.on_mouse_event(move |event: &TouchDragEvent, phase, window, cx| {
                let begins = event.phase == TouchPhase::Started;
                // The buttons above it keep their taps.
                if phase != DispatchPhase::Bubble || begins && !area.is_hovered_at(event.position, window) {
                    return;
                }
                if begins {
                    window.prevent_default();
                }
                tool.update(cx, |tool, cx| hear(tool, event, cx)).ok();
            });
        },
    )
    .absolute()
    .top_0()
    .left_0()
    .size_full()
}

fn drawable(mut pixels: RgbaImage) -> Arc<RenderImage> {
    pixels.pixels_mut().for_each(|pixel| pixel.0.swap(0, 2));
    Arc::new(RenderImage::new(vec![Frame::new(pixels)]))
}

fn crop(rect: Bounds<Pixels>, room: Bounds<Pixels>, (width, height): (u32, u32)) -> [u32; 4] {
    let edge = |at: Pixels, span: Pixels, n: u32| {
        (f64::from(at) * f64::from(n) / f64::from(span)).round().clamp(0., f64::from(n)) as u32
    };
    let x = |at| edge(at, room.size.width, width);
    let y = |at| edge(at, room.size.height, height);
    let left = x(rect.left()).min(width - 1);
    let top = y(rect.top()).min(height - 1);
    [left, top, x(rect.right()).saturating_sub(left).max(1), y(rect.bottom()).saturating_sub(top).max(1)]
}
