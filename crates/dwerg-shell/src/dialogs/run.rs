//! The popup that runs a command, which Alt+F2 opens. What it knows and what a line starts is in [`dwerg_services::run`].

use dwerg_services::run::Runner;
use dwerg_ui::{
    field::{Changed, Field},
    gpui::{
        App, AppContext, Context, Entity, FocusHandle, InteractiveElement, IntoElement, KeyDownEvent, ParentElement,
        Pixels, Render, Role as Name, SharedString, Size, StatefulInteractiveElement, Styled, Window, div, px, size,
    },
    style::{Style, Type},
};
use nd_adwaita::{Glyph, button::STROKE, glyph};
use nd_icons::Icon;

use crate::{
    apps::Apps,
    dialog::{self, BUTTON_GAP, PADDING, RADIUS, SPACING, WIDTH},
    focus,
    look::Look,
    surface::{Placement, Role, State, Surface, SurfaceEvent, SurfaceOptions, open_surface},
    words,
};

/// The popup.
pub(crate) struct Run {
    apps: Entity<Apps>,
    field: Entity<Field>,
    runner: Runner,
    buttons: [FocusHandle; 2],
    /// Why the last line started nothing.
    mistake: Option<SharedString>,
    surface: Option<Surface>,
}

fn size_of(style: &Style) -> Size<Pixels> {
    let high = PADDING * 2.
        + style.entry_size().height
        + style.em(19.)
        + SPACING * 3.
        + style.em(25.)
        + dialog::button_height(style);
    size(WIDTH, high.ceil())
}

/// Makes the popup. The compositor opens it with its first picture.
pub(crate) fn open(apps: Entity<Apps>, cx: &mut App) -> anyhow::Result<Entity<Run>> {
    let run = cx.new(|cx| {
        let field = cx.new(Field::new);
        cx.subscribe(&field, |run: &mut Run, _, Changed, cx| {
            run.runner.typed(run.field.read(cx).text());
            run.mistake = None;
            cx.notify();
        })
        .detach();
        cx.observe(&field, |_, _, cx| cx.notify()).detach();
        Run {
            apps,
            field,
            runner: Runner::default(),
            buttons: std::array::from_fn(|_| cx.focus_handle().tab_stop(true)),
            mistake: None,
            surface: None,
        }
    });
    let kept = dwerg_settings::kept_file(|name| std::env::var_os(name)).map(|kept| kept.with_file_name("commands"));
    let read = cx.background_spawn(async move { Runner::read(kept, std::env::var_os("PATH").as_deref()) });
    let reads = run.downgrade();
    cx.spawn(async move |cx| {
        let runner = read.await;
        let knows = |run: &mut Run, cx: &mut Context<Run>| {
            run.runner = runner;
            cx.notify();
        };
        reads.update(cx, knows).ok();
    })
    .detach();
    let options = SurfaceOptions {
        role: Role::Popup,
        name: Run::NAME.into(),
        display: None,
        size: size_of(&Look::of(cx).desktop),
    };
    let (view, heard) = (run.clone(), run.downgrade());
    let listener = move |event, cx: &mut App| {
        heard.update(cx, |run, cx| run.hear(event, cx)).ok();
    };
    let surface = open_surface(cx, options, listener, move |_, _| view)?;
    surface.role().set_radius(RADIUS.into());
    surface.role().set_placement(Placement::Center);
    run.update(cx, |run, _| run.surface = Some(surface));
    Ok(run)
}

impl Run {
    /// What the key asks for it by.
    pub const NAME: &str = "run";

    /// Has the size that the style gives it.
    pub fn measure(&self, cx: &mut App) {
        let Some(surface) = self.surface.clone() else { return };
        cx.defer(move |cx| {
            let wanted = size_of(&Look::of(cx).desktop);
            surface.window().update(cx, |_, window, _| surface.fit(window, wanted)).ok();
        });
    }

    fn hear(&mut self, event: SurfaceEvent, cx: &mut Context<Self>) {
        match event {
            SurfaceEvent::Update(serial) => self.surface.iter().for_each(|surface| surface.ready(serial)),
            SurfaceEvent::Opened(_) => {
                self.focus_field(cx);
                // What was installed since then.
                let programs = cx.background_spawn(async { Runner::programs(std::env::var_os("PATH").as_deref()) });
                cx.spawn(async move |run, cx| {
                    let programs = programs.await;
                    let knows = |run: &mut Self, cx: &mut Context<Self>| {
                        run.runner.set_programs(programs);
                        cx.notify();
                    };
                    run.update(cx, knows).ok();
                })
                .detach();
            }
            SurfaceEvent::Settled(State::Closed) => {
                self.field.update(cx, Field::clear);
                self.mistake = None;
                cx.notify();
            }
            _ => {}
        }
    }

    fn focus_field(&self, cx: &mut Context<Self>) {
        let (Some(surface), field) = (self.surface.clone(), self.field.read(cx).focus().clone()) else { return };
        cx.defer(move |cx| {
            surface.window().update(cx, |_, window, cx| field.focus(window, cx)).ok();
        });
    }

    fn completion(&self, cx: &App) -> Option<String> {
        let field = self.field.read(cx);
        if !field.at_end() || field.text().is_empty() {
            return None;
        }
        let line = field.text();
        let apps = self.apps.read(cx).installed()?;
        let first = || self.runner.complete(line, apps).into_iter().next().map(|one| one.line().to_owned());
        let next = self.runner.extend(line).or_else(first)?;
        let space = &line[..line.len() - line.trim_start().len()];
        let completion = format!("{space}{next}");
        (completion != line).then_some(completion)
    }

    fn write(&mut self, line: &str, cx: &mut Context<Self>) {
        self.field.update(cx, |field, cx| {
            field.clear(cx);
            field.write(line, cx);
        });
    }

    fn key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let written = self.field.read(cx).text().to_owned();
        let in_field = self.field.read(cx).focus().is_focused(window);
        let modifiers = event.keystroke.modifiers;
        match event.keystroke.key.as_str() {
            "escape" => self.surface.iter().for_each(Surface::close),
            "enter" if event.is_held => {}
            "enter" if in_field => self.run(&written, modifiers.control, cx),
            "tab"
                if in_field
                    && !modifiers.shift
                    && let Some(line) = self.completion(cx) =>
            {
                self.write(&line, cx)
            }
            "tab" => {
                focus::step(event, Look::of(cx).desktop.is_rtl(), window, cx);
            }
            key @ ("up" | "down") if in_field => {
                let line = if key == "up" { self.runner.older(&written) } else { self.runner.newer() };
                if let Some(line) = line.map(ToOwned::to_owned) {
                    self.write(&line, cx);
                }
            }
            _ => return,
        }
        cx.stop_propagation();
        cx.notify();
    }

    fn run(&mut self, line: &str, terminal: bool, cx: &mut Context<Self>) {
        if line.trim().is_empty() {
            return;
        }
        let Some(installed) = self.apps.read(cx).installed() else { return };
        match self.runner.app(line, terminal, installed) {
            Ok(app) => {
                let keeps = self.runner.note(line);
                cx.background_spawn(async move {
                    if let Err(error) = keeps() {
                        tracing::warn!("what was run is not kept: {error}");
                    }
                })
                .detach();
                self.surface.iter().for_each(Surface::close);
                self.apps.update(cx, |apps, cx| apps.run(app, cx));
            }
            Err(mistake) => self.mistake = Some(words::mistake(&mistake)),
        }
        cx.notify();
    }
}

impl Render for Run {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let style = Look::of(cx).desktop.on(window);
        let ink = style.shell.text;
        let hint = SharedString::from(words::RUN);
        let line = style.field(&self.field, hint, [ink, style.shell.text_second, style.shell.surface], window, cx);
        let field = self.field.read(cx);
        let written = field.text();
        let tail = self.completion(cx).and_then(|next| {
            let suffix = next.get(written.len()..)?;
            (next.get(..written.len())?.eq_ignore_ascii_case(written) && !suffix.is_empty()).then(|| suffix.to_owned())
        });
        let ghost = tail.filter(|_| self.mistake.is_none() && field.focus().is_focused(window)).map(|tail| {
            let offset = style.text_width(&written.to_owned().into(), Type::Body, window);
            style
                .text(div(), Type::Body)
                .absolute()
                .left(offset + px(1.))
                .right_0()
                .truncate()
                .text_color(style.shell.text_second)
                .child(tail)
        });
        let line = div().relative().flex().flex_1().min_w_0().overflow_hidden().children(ghost).child(line);
        let entry = style
            .entry()
            .relative()
            .w_full()
            .flex_none()
            .px(px(14.))
            .bg(ink.opacity(0.1))
            .child(glyph(Glyph::symbolic(Icon::ChevronRight, "utilities-terminal-symbolic"), px(18.), ink, STROKE))
            .child(line)
            .children(dialog::outline(&style, style.entry_size().height / 2., field.focus().is_focused(window)));
        let note = self.mistake.clone().unwrap_or_else(|| words::RUN_HINT.into());
        let note = style
            .text(div(), Type::Body)
            .id("note")
            .role(Name::Status)
            .flex_none()
            .truncate()
            .text_color(if self.mistake.is_some() { ink } else { style.shell.text_second })
            .child(note);
        let cancel = dialog::button(
            words::CANCEL,
            &self.buttons[0],
            &style,
            window,
            cx.listener(|run, _, _, _| {
                run.surface.iter().for_each(Surface::close);
            }),
        );
        let go = dialog::filled(
            "Run".into(),
            &self.buttons[1],
            style.shell.accent,
            &style,
            window,
            cx.listener(|run, _, _, cx| {
                let line = run.field.read(cx).text().to_owned();
                run.run(&line, false, cx);
            }),
        )
        .text_color(style.shell.on_accent);
        let go = if written.trim().is_empty() { dialog::unavailable(go) } else { go };
        div()
            .id("run")
            .role(Name::Dialog)
            .aria_label(words::RUN)
            .capture_key_down(cx.listener(|run, event, window, cx| run.key(event, window, cx)))
            .size_full()
            .bg(style.shell.surface)
            .text_color(ink)
            .p(PADDING)
            .flex()
            .flex_col()
            .gap(SPACING)
            .child(style.text(div(), Type::Heading).text_center().child(words::RUN))
            .child(entry)
            .child(note.text_center())
            .child(style.row().w_full().flex_none().gap(BUTTON_GAP).child(cancel).child(go))
    }
}
