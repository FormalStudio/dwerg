//! One popup, with an expanded activity and a scrollable list of the others.
use super::{
    Activities,
    draw::{digits, measure},
};
use crate::{
    dialog, focus,
    look::Look,
    parts::{self, Driver, Part, Stop},
    popup::Under,
    surface::{self, Role, State as Position, SurfaceEvent, SurfaceOptions, open_surface},
};
use dwerg_services::live::{Kind, Progress, Source, State};
use dwerg_ui::{
    gpui::{
        App, AppContext, Bounds, Context, Div, Entity, FocusHandle, InteractiveElement, IntoElement, KeyDownEvent,
        ParentElement, Pixels, Render, Role as Name, ScrollHandle, SharedString, StatefulInteractiveElement, Styled,
        Window, canvas, div, point, px, relative, size,
    },
    style::{Style, Type},
};
use nd_adwaita::{
    Glyph, Pointer,
    scroll::page_fade,
    shell::{MENU_RADIUS, ROW_RADIUS},
};
use nd_icons::Icon;
use std::time::{Instant, SystemTime};

const WIDTH: f32 = 384.;
const ROW: f32 = 48.;
const VISIBLE: usize = 4;

impl Activities {
    pub fn toggle(&mut self, under: Under, cx: &mut Context<Self>) {
        if let Some((_, surface)) = &self.open {
            surface.close();
            return;
        }
        if self.compact.title.is_empty() && self.store.entries().is_empty() {
            return;
        }
        let this = cx.weak_entity();
        cx.defer(move |cx| {
            let Some(live) = this.upgrade() else { return };
            let count = live.read(cx).store.order(Instant::now(), SystemTime::now()).len();
            if count == 0 || live.read(cx).open.is_some() {
                return;
            }
            let style = &Look::of(cx).desktop;
            let whole = size(style.em(WIDTH), style.em(190. + ROW * (count - 1).min(VISIBLE) as f32));
            let options =
                SurfaceOptions { role: Role::Popup, name: "live".into(), display: Some(under.display), size: whole };
            let listener = move |event, cx: &mut App| {
                if let SurfaceEvent::Settled(Position::Closed) = event {
                    this.update(cx, |live, cx| {
                        if let Some((_, surface)) = live.open.take() {
                            surface.window().update(cx, |_, window, _| window.remove_window()).ok();
                        }
                        let front = live
                            .store
                            .order(Instant::now(), SystemTime::now())
                            .first()
                            .filter(|e| e.live.state == State::Failed)
                            .map(|e| e.live.source.clone());
                        if let Some(source) = front {
                            live.store.remove(&source);
                        }
                        live.refresh(cx);
                    })
                    .ok();
                }
            };
            let view = live.clone();
            let opened = open_surface(cx, options, listener, move |window, cx| {
                cx.new(|cx| {
                    cx.observe(&view, |_, _, cx| cx.notify()).detach();
                    let focus = cx.focus_handle();
                    window.focus(&focus, cx);
                    Detail {
                        live: view,
                        focus,
                        buttons: (0..36).map(|_| cx.focus_handle().tab_stop(true)).collect(),
                        menu: false,
                        scroll: ScrollHandle::new(),
                        last: None,
                    }
                })
            });
            match opened {
                Ok(surface) => {
                    surface.role().set_radius(MENU_RADIUS.into());
                    surface.set_anchor(&under.bar, under.rect);
                    surface.open();
                    live.update(cx, |live, cx| {
                        live.open = Some((under.display, surface));
                        live.refresh(cx);
                    });
                }
                Err(error) => tracing::warn!("cannot open Live Activities: {error:#}"),
            }
        });
    }
}

struct Detail {
    live: Entity<Activities>,
    focus: FocusHandle,
    buttons: Vec<FocusHandle>,
    menu: bool,
    scroll: ScrollHandle,
    last: Option<(Source, f64)>,
}

fn bytes(n: u64) -> String {
    let (unit, scale) = if n >= 1_000_000_000 {
        ("GB", 1_000_000_000.)
    } else if n >= 1_000_000 {
        ("MB", 1_000_000.)
    } else if n >= 1000 {
        ("KB", 1000.)
    } else {
        return format!("{n} B");
    };
    format!("{:.1} {unit}", n as f64 / scale)
}

fn track(style: &Style, fraction: f32, steps: usize) -> Div {
    let ink = style.shell.accent[0];
    let segments = (0..steps).map(|i| {
        let share = (fraction * steps as f32 - i as f32).clamp(0., 1.);
        let fill = div().h_full().rounded_full().bg(ink).w(relative(share));
        div().flex_1().min_w_0().h(style.em(6.)).bg(style.shell.track).rounded_full().child(fill)
    });
    style.row().flex_none().w_full().gap(style.em(3.)).children(segments)
}

fn progress_parts(area: Bounds<Pixels>, whole: Bounds<Pixels>, steps: usize, style: &Style) -> Vec<Part> {
    use crate::parts::Kind::{Picture, Solid};
    let mut parts = vec![Part::new(Picture, Driver::Track, whole.size, vec![(0, Stop::picture(whole))])];
    let gap = style.em(3.);
    let width = ((area.size.width + gap) / steps as f32 - gap).max(px(0.));
    for i in 0..steps {
        let piece = |w: Pixels| {
            let from = (gap + width) * i as f32;
            let x = if style.is_rtl() { area.right() - from - w } else { area.left() + from };
            let rect = Bounds::new(point(x, area.top()), size(w, area.size.height));
            Stop::solid(rect, area.size.height / 2., style.shell.accent[0])
        };
        let stops = vec![(i as u32, piece(px(0.))), (i as u32 + 1, piece(width))];
        parts.push(Part::new(Solid, Driver::Track, Default::default(), stops));
    }
    parts
}

impl Detail {
    fn close(&self, cx: &App) {
        if let Some((_, surface)) = &self.live.read(cx).open {
            surface.close();
        }
    }

    fn key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        match event.keystroke.key.as_str() {
            "escape" if self.menu => {
                self.menu = false;
                cx.notify();
            }
            "escape" => self.close(cx),
            "up" => window.focus_prev(cx),
            "down" => window.focus_next(cx),
            _ if focus::step(event, Look::of(cx).desktop.is_rtl(), window, cx) => {}
            _ => return,
        }
        cx.stop_propagation();
    }
}

impl Render for Detail {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let style = Look::of(cx).desktop.on(window);
        let wide = style.em(WIDTH);
        let style = style.fitted(wide, window.viewport_size().width);
        let (now, wall) = (Instant::now(), SystemTime::now());
        let live = self.live.read(cx);
        let order = live.store.order(now, wall);
        let Some(first) = order.first() else { return div().into_any_element() };
        let item = &first.live;
        let source = item.source.clone();
        let ink = style.shell.text;
        let second = style.shell.text_second;
        let mut root = style
            .shell
            .menu()
            .size_full()
            .p(style.em(16.))
            .id("activities")
            .role(Name::Group)
            .aria_label("Live Activities")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::key));
        let menu = div()
            .id("live-menu")
            .role(Name::Button)
            .aria_label("Activity Options")
            .aria_expanded(self.menu)
            .track_focus(&self.buttons[1])
            .on_click(cx.listener(|view, _, _, cx| {
                view.menu = !view.menu;
                cx.notify();
            }));
        let menu =
            style.shell.round_button(menu, Glyph::symbolic(Icon::Ellipsis, "view-more-symbolic"), true, &Pointer::Own);
        let title = style.text(div().truncate(), Type::Title).child(item.title.clone());
        let sub = if first.stale(now) {
            let at = dwerg_services::clock::Moment::from(wall - now.duration_since(first.last_update()));
            format!("No news since {}", at.format("%H:%M"))
        } else if item.detail.is_empty() {
            item.name.clone()
        } else {
            item.detail.clone()
        };
        let detail = style.text(div().truncate(), Type::Caption).text_color(second).child(sub);
        let text = div().flex().flex_col().flex_1().min_w_0().gap(style.em(2.)).child(title).child(detail);
        let open = source.clone();
        let head = style
            .row()
            .gap(style.em(12.))
            .flex_1()
            .min_w_0()
            .id("live-open")
            .role(Name::Button)
            .aria_label(SharedString::from(item.title.clone()))
            .track_focus(&self.buttons[0])
            .on_click(cx.listener(move |view, _, _, cx| {
                view.live.update(cx, |live, cx| live.press(&open, "default", cx));
                view.close(cx);
            }))
            .child(measure(item.kind, item.state, item.progress, style.em(38.), ink))
            .child(text);
        root = root.child(style.row().flex_none().h(style.em(48.)).gap(style.em(6.)).child(head).child(menu));
        let label = item.progress.label(first.clock(wall));
        let mut body = div()
            .flex()
            .flex_col()
            .justify_center()
            .flex_none()
            .h(style.em(60.))
            .gap(style.em(7.))
            .font_features(digits());
        let clock = matches!(item.kind, Kind::Timer | Kind::Recording | Kind::Call);
        let target = item.progress.fraction();
        let moves = !self.menu && !clock && target.is_some() && style.time().is_some();
        if !moves
            && self.last.take().is_some()
            && let Some((_, surface)) = &live.open
        {
            parts::set(surface.role(), &[]);
        }
        if self.menu {
            let file = live.apps.as_ref().and_then(|a| a.read(cx).file().map(ToOwned::to_owned));
            let id = item.app.clone();
            let hide = source.clone();
            let hide = dialog::button(
                "Hide",
                &self.buttons[2],
                &style,
                window,
                cx.listener(move |view, _, _, cx| {
                    view.menu = false;
                    view.live.update(cx, |live, cx| live.toggle_hidden(&hide, cx));
                }),
            );
            let off = dialog::button(
                format!("Turn Off for {}", dialog::clean(&item.name, 15)),
                &self.buttons[3],
                &style,
                window,
                cx.listener(move |view, _, _, cx| {
                    if let Some(file) = file.clone() {
                        let id = id.clone();
                        cx.background_spawn(async move {
                            if let Err(error) = dwerg_settings::write_app(&file, &id, "live", Some(false.into())) {
                                tracing::warn!("cannot save live preference: {error}");
                            }
                        })
                        .detach();
                    }
                    view.close(cx);
                }),
            );
            body = body.child(style.row().gap(style.em(8.)).child(hide).child(off));
        } else if clock {
            body = body.child(
                style
                    .text(div(), Type::Heading)
                    .text_size(style.em(32.))
                    .line_height(style.em(38.))
                    .text_center()
                    .child(label),
            );
        } else {
            let steps = match item.progress {
                Progress::Step(_, of) if of <= 32 => of as usize,
                _ => 1,
            };
            let amount = match item.progress {
                _ if item.state == State::Paused => "Paused".into(),
                _ if item.state == State::Waiting => "Waiting".into(),
                _ if item.state == State::Done => "Done".into(),
                _ if item.state == State::Failed => "Failed".into(),
                _ if item.expected.is_some() => format!("Expected {}", item.expected.as_deref().unwrap_or_default()),
                Progress::Unknown => "In progress".into(),
                Progress::Amount(done, total) => format!("{} of {}", bytes(done), bytes(total)),
                _ => first.minutes().map(|n| format!("About {n} min left")).unwrap_or_default(),
            };
            let mut measure = track(&style, if moves { 0. } else { target.unwrap_or_default() as f32 }, steps);
            if moves && let Some((_, surface)) = &live.open {
                let surface = surface.clone();
                let whole = Bounds::new(point(px(0.), px(0.)), window.viewport_size());
                let to = target.unwrap_or_default() * steps as f64;
                let next = (source.clone(), to);
                let changed = self.last.as_ref() != Some(&next);
                let duration = if self.last.as_ref().is_some_and(|(key, _)| *key == source) { 160 } else { 0 };
                self.last = Some(next);
                let appearance = style.clone();
                measure = measure.relative().child(
                    canvas(
                        |_, _, _| {},
                        move |bounds, (), _, _| {
                            let role = surface.role();
                            parts::set(role, &progress_parts(bounds, whole, steps, &appearance));
                            if changed {
                                role.set_track(
                                    0,
                                    to,
                                    duration,
                                    dwerg_protocol::client::dwerg_surface_v1::Curve::EaseOutQuad,
                                );
                            }
                        },
                    )
                    .absolute()
                    .inset_0()
                    .size_full(),
                );
            }
            body = body.child(measure).child(
                style
                    .row()
                    .justify_between()
                    .child(style.text(div().truncate(), Type::Caption).text_color(second).child(amount))
                    .child(style.text(div(), Type::Number).child(label)),
            );
        }
        root = root.child(body);
        let actions = if self.menu || item.state.ended() { &[][..] } else { item.actions.as_slice() };
        if !actions.is_empty() {
            let buttons = actions.iter().enumerate().map(|(i, (key, label))| {
                let (key, source) = (key.clone(), source.clone());
                let press =
                    cx.listener(move |view, _, _, cx| view.live.update(cx, |live, cx| live.press(&source, &key, cx)));
                dialog::button(dialog::clean(label, 18), &self.buttons[i + 2], &style, window, press)
            });
            root = root.child(style.row().flex_none().gap(style.em(10.)).children(buttons));
        }
        let count = order.len() - 1;
        let height = style.em(142.)
            + if actions.is_empty() { px(0.) } else { dialog::button_height(&style) }
            + if count > 0 { style.em(10. + ROW * count.min(VISIBLE) as f32) } else { px(0.) };
        let wanted = size(style.em(WIDTH), height);
        if count > 0 {
            let rows = order.iter().skip(1).enumerate().map(|(i, e)| {
                let other = &e.live;
                let id = other.source.clone();
                let pin = cx.listener(move |view, _, _, cx| {
                    view.menu = false;
                    view.live.update(cx, |live, cx| {
                        live.store.pin(&id);
                        live.refresh(cx);
                    });
                });
                let handle = &self.buttons[i + 4];
                let ring = handle.is_focused(window).then(|| style.shell.focus_ring(false, ROW_RADIUS));
                let row = div()
                    .id(("activity", i))
                    .role(Name::Button)
                    .aria_label(SharedString::from(other.title.clone()))
                    .track_focus(handle)
                    .on_click(pin);
                style
                    .shell
                    .menu_row(row, &Pointer::Own)
                    .relative()
                    .h(style.em(ROW))
                    .px(style.em(6.))
                    .child(measure(other.kind, other.state, other.progress, style.em(24.), ink))
                    .child(style.text(div().flex_1().min_w_0().truncate(), Type::Body).child(other.title.clone()))
                    .child(
                        style
                            .text(div().font_features(digits()), Type::Number)
                            .text_color(second)
                            .child(other.progress.label(e.clock(wall))),
                    )
                    .children(ring)
            });
            let view = style.em(ROW * count.min(VISIBLE) as f32);
            let height = style.em(ROW * count as f32);
            let list = div()
                .id("live-list")
                .size_full()
                .overflow_y_scroll()
                .track_scroll(&self.scroll)
                .on_scroll(cx.listener(|_, _, _, cx| cx.notify()))
                .child(div().h(height).children(rows));
            let past = -self.scroll.offset().y;
            let fade = |hidden: dwerg_ui::gpui::Pixels, top| {
                page_fade(style.shell.surface, px(0.), view, hidden.max(px(0.)), top)
            };
            root = root.child(
                div()
                    .relative()
                    .mt(style.em(10.))
                    .h(view)
                    .child(list)
                    .children(fade(past, true))
                    .children(fade(height - view - past, false)),
            );
        }
        if let Some((_, surface)) = &live.open
            && surface.asked() != surface::viewport(wanted)
        {
            let surface = surface.clone();
            window.defer(cx, move |window, _| {
                surface.fit(window, wanted);
            });
        }
        root.into_any_element()
    }
}
