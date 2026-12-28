//! A single frozen frame for selection, preview, clipboard and file.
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
    App, AppContext, Bounds, Context, DisplayId, Entity, FocusHandle, Pixels, Point, RenderImage, point, px, size,
};
pub(crate) use freeze::Source;
use image::{Frame, RgbaImage};
use std::sync::Arc;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Mode {
    Select,
    Screen,
    Window,
}

impl Mode {
    pub(crate) fn named(action: &str) -> Self {
        match action {
            "screenshot-screen" => Self::Screen,
            "screenshot-window" => Self::Window,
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
    waiting: Option<Request>,
    reading: bool,
    shot: Option<Frozen>,
    video: bool,
    audio: record::Audio,
    stop: Option<(Arc<std::sync::atomic::AtomicBool>, u32)>,
    annotate: bool,
    editor: Option<editor::Editor>,
    surface: Option<Surface>,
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
            if model.locked || tool.shot.as_ref().is_some_and(|shot| !shot.request.valid(model, cx)) {
                tool.generation = tool.generation.wrapping_add(1);
                tool.waiting = None;
                tool.reading = false;
                tool.remove(cx);
            }
        })
        .detach();
        Tool {
            desktop,
            notices,
            focus: cx.focus_handle(),
            waiting: None,
            reading: false,
            shot: None,
            video: false,
            audio: record::Audio::default(),
            stop: None,
            annotate: false,
            editor: None,
            surface: None,
            generation: 0,
            delivery: None,
        }
    })
}

impl Request {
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
        let model = self.desktop.read(cx);
        if self.reading || self.waiting.is_some() || self.surface.is_some() || self.shot.is_some() || model.locked {
            return;
        }
        let Some(display) = on.or_else(|| model.in_use(cx)) else { return };
        let Some((output, info)) = model.output(display, cx) else { return };
        let room = Bounds { origin: Point::default(), size: size(px(info.size.0 as f32), px(info.size.1 as f32)) };
        self.waiting =
            Some(Request { serial, display, output, name: info.name.clone(), room, mode, targets: Vec::new() });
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
        let Some(pending) = self.waiting.as_mut() else { return };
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
        let Some(request) = self.waiting.take() else { return };
        let Some(source) = surface::capture_source(cx) else { return self.failed(cx) };
        self.reading = true;
        let generation = self.generation;
        let name = request.name.clone();
        let desktop = self.desktop.read(cx).capture_desktop();
        let windows = request.targets.iter().filter(|_| request.mode != Mode::Screen).map(|(id, _)| *id).collect();
        let pixels = cx.background_spawn(async move {
            let (pixels, windows) =
                freeze::take(source, &name, desktop, windows, freeze::Purpose::Still(request.serial))?;
            let preview = (request.mode != Mode::Screen).then(|| drawable(pixels.clone()));
            let windows = windows
                .into_iter()
                .map(|(id, image)| (id, drawable(image)))
                .collect::<std::collections::BTreeMap<_, _>>();
            anyhow::Ok((pixels, windows, preview))
        });
        cx.spawn(async move |tool, cx| {
            let result = pixels.await;
            tool.update(cx, |tool, cx| {
                if generation != tool.generation {
                    return;
                }
                tool.reading = false;
                if !request.valid(tool.desktop.read(cx), cx) || tool.desktop.read(cx).locked {
                    return;
                }
                match result {
                    Ok((pixels, windows, preview)) => {
                        if let Some(preview) = preview {
                            let mut request = request;
                            if windows.is_empty() {
                                request.mode = Mode::Select;
                            }
                            tool.show(
                                Frozen {
                                    request,
                                    pixels,
                                    preview,
                                    windows,
                                    start: None,
                                    pointer: None,
                                    selected: None,
                                },
                                cx,
                            )
                        } else {
                            tool.deliver(Some(pixels), cx);
                        }
                    }
                    Err(error) => {
                        tracing::warn!("screenshot: {error:#}");
                        tool.failed(cx);
                    }
                }
            })
            .ok();
        })
        .detach();
    }

    fn reopen(&mut self, path: std::path::PathBuf, cx: &mut Context<Self>) {
        let model = self.desktop.read(cx);
        if model.locked || self.waiting.is_some() || self.reading || self.surface.is_some() || self.shot.is_some() {
            return;
        }
        let Some(display) = model.in_use(cx) else { return };
        let Some((output, info)) = model.output(display, cx) else { return };
        let room = Bounds { origin: Point::default(), size: size(px(info.size.0 as f32), px(info.size.1 as f32)) };
        let request = Request {
            serial: None,
            display,
            output,
            name: info.name.clone(),
            room,
            mode: Mode::Screen,
            targets: Vec::new(),
        };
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
                    Frozen {
                        request,
                        pixels,
                        preview,
                        windows: Default::default(),
                        start: None,
                        pointer: None,
                        selected: None,
                    },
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

    fn show(&mut self, shot: Frozen, cx: &mut Context<Self>) {
        let request = &shot.request;
        let options = SurfaceOptions {
            role: Role::Dialog,
            name: "screenshot".into(),
            display: Some(request.display),
            size: request.room.size,
        };
        let weak = cx.weak_entity();
        let listener = move |event, cx: &mut App| {
            if event == SurfaceEvent::Settled(State::Closed) {
                weak.update(cx, |tool, cx| tool.remove(cx)).ok();
            }
        };
        let view = cx.entity();
        let focus = self.focus.clone();
        let generation = self.generation;
        self.shot = Some(shot);
        // Opening a GPUI window renders its root synchronously. Finish this entity update first.
        cx.defer(move |cx| {
            if view.read(cx).generation != generation || view.read(cx).shot.is_none() {
                return;
            }
            let root = view.clone();
            let surface = surface::open_surface(cx, options, listener, move |window, cx| {
                focus.focus(window, cx);
                root
            });
            view.update(cx, |tool, cx| match surface {
                Ok(surface) => {
                    surface.role().set_radius(0.);
                    surface.open();
                    tool.surface = Some(surface);
                }
                Err(error) => {
                    tracing::warn!("screenshot picker: {error:#}");
                    tool.remove(cx);
                    tool.failed(cx);
                }
            });
        });
    }

    fn remove(&mut self, cx: &mut App) {
        self.video = false;
        self.audio = record::Audio::default();
        self.annotate = false;
        if let Some(image) = self.editor.take().and_then(|ed| ed.image) {
            cx.drop_image(image, None);
        }
        if let Some(shot) = self.shot.take() {
            cx.drop_image(shot.preview, None);
            for image in shot.windows.into_values() {
                cx.drop_image(image, None);
            }
        }
        if let Some(surface) = self.surface.take() {
            surface.window().update(cx, |_, window, _| window.remove_window()).ok();
        }
    }

    fn finish(&mut self, save: bool, cx: &mut Context<Self>) {
        let Some(shot) = self.shot.as_ref() else { return };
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
                if let Some(shot) = self.shot.as_mut() {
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
        self.surface.iter().for_each(Surface::close);
        if let Some(shot) = self.shot.take() {
            cx.defer(move |cx| {
                cx.drop_image(shot.preview, None);
                for image in shot.windows.into_values() {
                    cx.drop_image(image, None);
                }
            });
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
