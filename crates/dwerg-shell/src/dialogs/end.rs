//! The question before the session ends. It says which apps would lose something, and only without one does it go on by
//! itself, after a minute in which somebody can see it. The end itself is the compositor's.

use std::{
    sync::OnceLock,
    time::{Duration, Instant},
};

use dwerg_services::machine::session::{Blocker, End};
use dwerg_ui::{
    gpui::{
        App, AppContext, Context, Div, Entity, FocusHandle, InteractiveElement, IntoElement, KeyDownEvent,
        ParentElement, Pixels, Render, Role as Name, ScrollHandle, SharedString, Stateful, StatefulInteractiveElement,
        Styled, Task, Window, div, point, prelude::FluentBuilder, px, size,
    },
    style::{Style, Type, all_of},
};

use crate::{
    apps::Apps,
    dialog::{self, BUTTON_GAP, PADDING, RADIUS, SPACING, WIDTH, plain},
    focus,
    icon::AppIcon,
    look::Look,
    machine::Machine,
    model::Desktop,
    surface::{Role, State, Surface, SurfaceEvent, SurfaceOptions, open_surface},
    words,
};

/// How long it can be seen before it goes on by itself.
const STAYS: Duration = Duration::from_secs(60);
static KEPT: OnceLock<Option<Duration>> = OnceLock::new();

/// Has it wait this long instead, or for good, for a test whose own time stands still. Only before the first question.
pub fn stay_for(time: Option<Duration>) {
    KEPT.get_or_init(|| time);
}

/// How long the button that ends the session takes nothing after what is said has changed.
const READ: Duration = Duration::from_millis(500);
static READS: OnceLock<Duration> = OnceLock::new();

/// Has the button take nothing for this long instead, for a test on a machine of any speed. Only before the first press.
pub fn read_for(time: Duration) {
    READS.get_or_init(|| time);
}

// Lengths of GNOME's dialog.
const OVER: Pixels = px(36.);
const OVER_BUTTONS: Pixels = px(24.);
const ICON: Pixels = px(64.);
const GAP: Pixels = px(12.);

/// How many rows of the list there is room for. The half one says that there is more.
const ROWS: f32 = 2.5;
/// How far an arrow key moves it.
const SCROLL: Pixels = px(60.);
/// The longest reason that is looked at.
const LONGEST: usize = 200;

/// An app that would lose something.
struct Busy {
    name: SharedString,
    why: SharedString,
    icon: SharedString,
}

/// What it asks.
struct Shows {
    end: End,
    blockers: Vec<Blocker>,
    rows: Vec<Busy>,
    /// How high the list is, and what it has no room for.
    list: [Pixels; 2],
}

/// The dialog. It is kept closed until somebody wants the session to end.
pub struct Ends {
    desktop: Entity<Desktop>,
    machine: Entity<Machine>,
    apps: Entity<Apps>,
    /// Which it still shows while it closes.
    shows: Option<Shows>,
    scroll: ScrollHandle,
    /// Cancel, which has the keyboard first, and the end.
    buttons: [FocusHandle; 2],
    surface: Option<Surface>,
    is_open: bool,
    /// It is to open with what it shows now, and an earlier question can still be on its way out.
    is_opening: bool,
    /// It is told to close, and can be open until that is done.
    is_closing: bool,
    is_seen: bool,
    /// What it asks again once whatever else is asked now has its answer: two at once would share the keyboard.
    waits: Option<End>,
    /// Since when it says what it does.
    since: Option<Instant>,
    /// When it goes on by itself, how many seconds it says are left, and what counts them.
    over: Option<Instant>,
    left: u64,
    ticks: Task<()>,
    /// Looks for who would lose something, and whether the session ends when that is nobody.
    looks: Option<Task<()>>,
    goes: bool,
    from_app: bool,
    declined: Option<(Instant, Duration)>,
}

/// Makes the dialog, closed.
pub(crate) fn open(
    desktop: Entity<Desktop>,
    machine: Entity<Machine>,
    apps: Entity<Apps>,
    cx: &mut App,
) -> anyhow::Result<Entity<Ends>> {
    let ends = cx.new(|cx| {
        cx.observe(&desktop, |ends: &mut Ends, _, cx| ends.take_turns(cx)).detach();
        Ends {
            desktop,
            machine,
            apps,
            shows: None,
            scroll: ScrollHandle::new(),
            buttons: [(); 2].map(|()| cx.focus_handle().tab_stop(true)),
            surface: None,
            is_open: false,
            is_opening: false,
            is_closing: false,
            is_seen: false,
            waits: None,
            since: None,
            over: None,
            left: 0,
            ticks: Task::ready(()),
            looks: None,
            goes: false,
            from_app: false,
            declined: None,
        }
    });
    let options =
        SurfaceOptions { role: Role::Dialog, name: "end-session".into(), display: None, size: size(WIDTH, px(1.)) };
    let (view, heard) = (ends.clone(), ends.downgrade());
    let listener = move |event, cx: &mut App| {
        heard.update(cx, |ends, cx| ends.hear(event, cx)).ok();
    };
    let surface = open_surface(cx, options, listener, move |_, _| view)?;
    surface.role().set_radius(RADIUS.into());
    ends.update(cx, |ends, _| ends.surface = Some(surface));
    Ok(ends)
}

/// What a key or a menu asks for this by.
pub(crate) fn name(end: End) -> &'static str {
    match end {
        End::LogOut => "log-out",
        End::Restart => "restart",
        End::PowerOff => "power-off",
    }
}

pub(crate) fn named(wanted: &str) -> Option<End> {
    [End::LogOut, End::Restart, End::PowerOff].into_iter().find(|end| name(*end) == wanted)
}

/// What is said to be left, which is told in tens until the last ten.
fn said(left: Duration) -> u64 {
    let seconds = left.as_secs() + u64::from(left.subsec_nanos() > 0);
    if seconds > 10 { seconds.next_multiple_of(10) } else { seconds }
}

/// How long it goes on being said.
fn until_the_next(left: Duration) -> Duration {
    let said = said(left);
    left.saturating_sub(Duration::from_secs(said.saturating_sub(if said > 10 { 10 } else { 1 })))
}

fn pause_after_cancel(previous: Option<(Instant, Duration)>, now: Instant) -> (Instant, Duration) {
    let delay = match previous {
        Some((until, delay)) if now.saturating_duration_since(until) < Duration::from_secs(300) => {
            (delay * 2).min(Duration::from_secs(120))
        }
        _ => Duration::from_secs(15),
    };
    (now + delay, delay)
}

impl Ends {
    fn hear(&mut self, event: SurfaceEvent, cx: &mut Context<Self>) {
        match event {
            SurfaceEvent::Opened(_) => {
                (self.is_open, self.is_opening) = (true, false);
                self.count(cx);
                self.take_turns(cx);
            }
            // Whatever closed it, that was no yes.
            SurfaceEvent::Closed(_) => {
                if !self.is_closing && !self.is_opening {
                    self.decline(cx);
                }
                self.is_open = false;
                self.count(cx);
                self.take_turns(cx);
            }
            SurfaceEvent::Settled(State::Closed) if !self.is_open && !self.is_opening => {
                self.shows = None;
                cx.notify();
            }
            SurfaceEvent::Seen(seen) => {
                self.is_seen = seen;
                self.count(cx);
            }
            _ => {}
        }
    }

    /// Makes room for another question, and comes back after it.
    fn take_turns(&mut self, cx: &mut Context<Self>) {
        match (self.desktop.read(cx).is_asking(), self.waits) {
            (true, None) if self.is_open && !self.is_closing => {
                self.waits = self.shows.as_ref().map(|shows| shows.end);
                self.go_away();
            }
            (false, Some(end)) if !self.is_open => {
                self.waits = None;
                self.look(end, false, cx);
            }
            _ => {}
        }
    }

    /// Asks whether the session is to end like this. The same once more takes the question back.
    pub fn ask(&mut self, end: End, cx: &mut Context<Self>) {
        if self.is_open && self.shows.as_ref().is_some_and(|shows| shows.end == end) {
            return self.close(cx);
        }
        self.from_app = false;
        self.look(end, false, cx);
    }

    /// Anybody on the bus can ask, so only an explicit confirmation can end the session.
    pub(crate) fn ask_from_app(&mut self, cx: &mut Context<Self>) -> bool {
        if self.desktop.read(cx).locked
            || self.looks.is_some()
            || self.is_open
            || self.is_opening
            || self.waits.is_some()
            || self.declined.is_some_and(|(until, _)| Instant::now() < until)
        {
            return false;
        }
        self.from_app = true;
        self.look(End::LogOut, false, cx);
        true
    }

    /// Looks for who would lose something. When it `goes` on, that is after what the user has seen, and only somebody else
    /// than those is another question.
    fn look(&mut self, end: End, goes: bool, cx: &mut Context<Self>) {
        self.goes = goes;
        let blockers = self.machine.read(cx).blockers(end, cx);
        self.looks = Some(cx.spawn(async move |ends, cx| {
            let blockers = blockers.await;
            let looked = |ends: &mut Self, cx: &mut Context<Self>| {
                ends.looks = None;
                let seen = ends.shows.as_ref().filter(|_| goes).map(|shows| &shows.blockers);
                if seen.is_some_and(|seen| blockers.iter().all(|blocker| seen.contains(blocker))) {
                    ends.waits = None;
                    ends.go_away();
                    ends.desktop.read(cx).end_session(end);
                } else {
                    ends.show(end, blockers, cx);
                }
            };
            ends.update(cx, looked).ok();
        }));
    }

    fn show(&mut self, end: End, blockers: Vec<Blocker>, cx: &mut Context<Self>) {
        let Some(surface) = self.surface.clone() else { return };
        if self.desktop.read(cx).is_asking() {
            self.waits = Some(end);
            return self.go_away();
        }
        let apps = self.apps.read(cx);
        let row = |Blocker { who, why }: &Blocker| {
            let app = apps.find(Some(who), who);
            let named = || if who.is_empty() { words::UNKNOWN_APP.into() } else { plain(who) };
            let (name, icon) = app.map_or_else(|| (named(), "".into()), |app| (app.name, app.icon));
            Busy { name, why: dialog::clean(why, LONGEST).into(), icon }
        };
        let rows = blockers.iter().map(row).collect();
        self.shows = Some(Shows { end, blockers, rows, list: [px(0.); 2] });
        (self.scroll, self.since) = (ScrollHandle::new(), None);
        self.is_opening = !self.is_open || self.is_closing;
        self.is_closing = false;
        self.count(cx);
        cx.notify();
        let ends = cx.weak_entity();
        // The height of the text needs the window, which can not be read while a window is what called this.
        cx.defer(move |cx| {
            let done = surface.window().update(cx, |_, window, cx| {
                let height = ends.update(cx, |ends, cx| ends.measure(&Look::of(cx).desktop.on(window), window, cx))?;
                let cancel = ends.read_with(cx, |ends, _| ends.buttons[0].clone())?;
                dialog::open(surface, height, &cancel, window, cx, move |surface, cx| {
                    let opens = |ends: &mut Self, _: &mut Context<Self>| {
                        if !ends.is_closing {
                            ends.since = Some(Instant::now());
                            surface.open();
                        }
                    };
                    ends.update(cx, opens).ok();
                });
                anyhow::Ok(())
            });
            if let Err(error) = done.and_then(|done| done) {
                tracing::error!("nobody can be asked about the end of the session: {error:#}");
            }
        });
    }

    /// The user does not want it.
    fn close(&mut self, cx: &App) {
        self.waits = None;
        self.go_away();
        self.decline(cx);
    }

    fn decline(&mut self, cx: &App) {
        if self.from_app {
            self.declined = Some(pause_after_cancel(self.declined, Instant::now()));
        }
        self.machine.read(cx).stays(cx);
    }

    fn go_away(&mut self) {
        (self.looks, self.ticks) = (None, Task::ready(()));
        (self.is_opening, self.is_closing) = (false, true);
        self.surface.iter().for_each(Surface::close);
    }

    /// Lets the time run while somebody can see it and nobody would lose anything, always from its beginning. Whoever can not
    /// see it any more can not take back either what is about to happen, so that does not.
    fn count(&mut self, cx: &mut Context<Self>) {
        let can_say_no = self.is_open && self.is_seen;
        if self.goes && !can_say_no {
            (self.looks, self.goes) = (None, false);
        }
        let runs = !self.from_app && can_say_no && self.shows.as_ref().is_some_and(|shows| shows.blockers.is_empty());
        let stays = KEPT.get().copied().unwrap_or(Some(STAYS));
        self.over = stays.filter(|_| runs).map(|stays| Instant::now() + stays);
        self.left = said(stays.unwrap_or(STAYS));
        cx.notify();
        self.ticks = if self.over.is_some() {
            cx.spawn(async move |ends, cx| {
                while let Ok(Some(wait)) = ends.update(cx, Self::tick) {
                    cx.background_executor().timer(wait).await;
                }
            })
        } else {
            Task::ready(())
        };
    }

    /// Says how much is left, and for how long that is right. Goes on when nothing is.
    fn tick(&mut self, cx: &mut Context<Self>) -> Option<Duration> {
        let left = self.over?.saturating_duration_since(Instant::now());
        if left.is_zero() {
            let end = self.shows.as_ref()?.end;
            self.look(end, true, cx);
            return None;
        }
        if self.left != said(left) {
            self.left = said(left);
            cx.notify();
        }
        Some(until_the_next(left))
    }

    fn go(&mut self, cx: &mut Context<Self>) {
        let is_read = self.since.is_some_and(|since| since.elapsed() >= *READS.get_or_init(|| READ));
        if let Some(end) = self.shows.as_ref().filter(|_| is_read && self.is_open).map(|shows| shows.end) {
            self.look(end, true, cx);
        }
    }

    fn key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        match event.keystroke.key.as_str() {
            "escape" => self.close(cx),
            "up" => self.scroll_by(-SCROLL, cx),
            "down" => self.scroll_by(SCROLL, cx),
            _ if focus::step(event, Look::of(cx).desktop.is_rtl(), window, cx) => {}
            _ => return,
        }
        cx.stop_propagation();
    }

    fn scroll_by(&self, by: Pixels, cx: &mut Context<Self>) {
        let hidden = self.shows.as_ref().map_or(px(0.), |shows| shows.list[1]);
        let past = (-self.scroll.offset().y + by).clamp(px(0.), hidden);
        self.scroll.set_offset(point(px(0.), -past));
        cx.notify();
    }

    /// What it says under its title: that something would be lost, or when it goes on.
    fn text(&self, left: u64) -> SharedString {
        match &self.shows {
            Some(shows) if shows.blockers.is_empty() && self.from_app => "Save your work before logging out.".into(),
            Some(shows) if shows.blockers.is_empty() => words::ends_in(shows.end, left),
            _ => words::UNSAVED.into(),
        }
    }

    /// The text at its longest, so that nothing moves while the time runs.
    fn text_height(&self, style: &Style, window: &Window) -> Pixels {
        style.text_height(&self.text(60), Type::Body, WIDTH - PADDING * 2., window)
    }

    /// As high as what it says, where the lowest output has room for that. The list has what is left.
    fn measure(&mut self, style: &Style, window: &Window, cx: &App) -> Pixels {
        let title = style.text_height(&"A".into(), Type::Heading, WIDTH, window);
        let fixed = OVER + title + SPACING + self.text_height(style, window);
        let fixed = fixed + OVER_BUTTONS + dialog::button_height(style) + PADDING;
        let lowest = self.desktop.read(cx).outputs.values().map(|output| output.size.1).min();
        let Some(shows) = self.shows.as_mut().filter(|shows| !shows.rows.is_empty()) else { return fixed.ceil() };
        let (row, count) = (row_height(style), shows.rows.len() as f32);
        let all = row * count + GAP * (count - 1.);
        let most = lowest.map_or(Pixels::MAX, |lowest| px(lowest as f32) - PADDING * 2. - fixed - SPACING);
        let high = all.min(row * ROWS + GAP * ROWS.floor()).min(most.max(row));
        shows.list = [high, all - high];
        (fixed + SPACING + high).ceil()
    }

    /// Who would lose something, and what.
    fn list(&self, style: &Style, window: &Window, cx: &mut Context<Self>) -> Option<Div> {
        let shows = self.shows.as_ref().filter(|shows| !shows.rows.is_empty())?;
        let rows = shows.rows.iter().map(|busy| {
            let icon = AppIcon::new(&busy.icon, ICON, window, cx).ink(style.shell.text).draw();
            let name = style.text(div(), Type::Title).truncate().child(all_of(&busy.name));
            let why = style.text(div(), Type::Caption).opacity(0.7).line_clamp(2).child(all_of(&busy.why));
            let words = div().flex_1().min_w_0().flex().flex_col().child(name);
            let words = if style.is_rtl() { words.text_right() } else { words.text_left() };
            let words = words.when(!busy.why.is_empty(), |words| words.child(why));
            let row = style.at_start(style.row()).w_full().h(row_height(style)).flex_none().items_center().gap(GAP);
            row.child(div().flex_none().size(ICON).child(icon)).child(words)
        });
        let rows = div().flex().flex_col().gap(GAP).children(rows);
        let [high, hidden] = shows.list;
        let list = dialog::scrolled(rows, &self.scroll, hidden, style, cx.listener(|_, _, _, cx| cx.notify()));
        Some(list.mt(SPACING).h(high).flex_none())
    }

    fn button(&self, yes: bool, style: &Style, window: &Window, cx: &Context<Self>) -> Stateful<Div> {
        let label = if yes { self.shows.as_ref().map_or("", |shows| words::end(shows.end)) } else { words::CANCEL };
        let does = cx.listener(move |ends, _, _, cx| if yes { ends.go(cx) } else { ends.close(cx) });
        dialog::button(label, &self.buttons[usize::from(yes)], style, window, does)
    }
}

/// An icon, or a name with two lines under it where those are higher.
fn row_height(style: &Style) -> Pixels {
    ICON.max(style.em(19.) + style.em(15.) * 2.)
}

impl Render for Ends {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let style = Look::of(cx).desktop.on(window);
        let Some(shows) = &self.shows else { return div().id("dialog") };
        let title = words::end(shows.end);
        let text = self.text(self.left);
        let named = shows.rows.iter().map(|busy| words::held_up(&busy.name, &busy.why));
        let told: Vec<_> = std::iter::once(text.clone()).chain(named).collect();
        let buttons = [false, true].map(|yes| self.button(yes, &style, window, cx));
        div()
            .id("dialog")
            .role(Name::AlertDialog)
            .aria_label(title)
            .aria_description(told.join(". "))
            .on_key_down(cx.listener(|ends, event, window, cx| ends.key(event, window, cx)))
            .size_full()
            .bg(style.shell.surface)
            .p(PADDING)
            .pt(OVER)
            .flex()
            .flex_col()
            .text_color(style.shell.text)
            .text_center()
            .child(style.text(div(), Type::Heading).flex_none().child(title))
            .child(
                style
                    .text(div(), Type::Body)
                    .mt(SPACING)
                    .h(self.text_height(&style, window))
                    .flex_none()
                    .child(all_of(&text)),
            )
            .children(self.list(&style, window, cx))
            .child(style.row().w_full().flex_none().mt(OVER_BUTTONS).gap(BUTTON_GAP).children(buttons))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repeated_cancellations_delay_app_requests_until_they_stop() {
        let start = Instant::now();
        let mut pause = pause_after_cancel(None, start);
        assert_eq!(pause.0, start + Duration::from_secs(15));
        for seconds in [30, 60, 120, 120] {
            let at = pause.0;
            pause = pause_after_cancel(Some(pause), at);
            assert_eq!(pause.0, at + Duration::from_secs(seconds));
        }
        let later = pause.0 + Duration::from_secs(300);
        assert_eq!(pause_after_cancel(Some(pause), later), pause_after_cancel(None, later));
    }

    #[test]
    fn the_time_is_told_in_tens_until_the_last_ten_seconds() {
        let after = |milliseconds| Duration::from_millis(60_000_u64 - milliseconds);
        assert_eq!([0, 1, 9_999, 10_000].map(|at| said(after(at))), [60, 60, 60, 50]);
        assert_eq!([49_999, 50_000, 50_001, 51_000, 59_001].map(|at| said(after(at))), [20, 10, 10, 9, 1]);
        // It looks again exactly when that changes.
        let (mut at, mut told) = (Duration::from_secs(60), Vec::new());
        while !at.is_zero() {
            told.push(said(at));
            at -= until_the_next(at);
        }
        assert_eq!(told, [60, 50, 40, 30, 20, 10, 9, 8, 7, 6, 5, 4, 3, 2, 1]);
    }
}
