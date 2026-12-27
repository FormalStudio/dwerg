//! The clock of all bars.

use std::time::Duration;

use dwerg_services::clock::{ClockFormat, Moment, Ticks, locale};
use dwerg_settings::{Clock as Wanted, Hours};
use dwerg_ui::gpui::{App, AppContext, Context, Entity, SharedString, Task};

/// What a clock shows.
#[derive(Clone, Default)]
pub struct Time {
    /// In the bar.
    pub text: SharedString,
    /// For a screen reader.
    pub spoken: SharedString,
}

impl Time {
    /// The date and the time of the bar's text. Without a date the first is empty.
    pub fn halves(&self) -> [SharedString; 2] {
        Self::divide(&self.text, "\u{2002}")
    }

    /// The same for a screen reader.
    pub fn spoken_halves(&self) -> [SharedString; 2] {
        Self::divide(&self.spoken, ", ")
    }

    fn divide(text: &str, at: &str) -> [SharedString; 2] {
        let (date, time) = text.rsplit_once(at).unwrap_or(("", text));
        [date.to_owned().into(), time.to_owned().into()]
    }
}

/// The time, which changes when a minute begins, or a second if those are shown.
pub struct Clock {
    /// The time of the moment.
    pub time: Time,
    /// How a time is written, without its date.
    hours: ClockFormat,
    /// The time that it is for ever, for one that stands still.
    stands: Option<Moment>,
    /// Keeps it going. One that stands still has none.
    goes: Option<Task<()>>,
}

impl Clock {
    /// A clock that goes.
    pub fn start(wanted: &Wanted, cx: &mut App) -> Entity<Self> {
        cx.new(|cx| {
            let mut clock = Self::still(SharedString::default());
            clock.go(wanted, cx);
            clock
        })
    }

    /// A clock that shows this text for ever.
    pub fn still(text: SharedString) -> Self {
        let time = Time { spoken: text.clone(), text };
        Self { time, hours: hours(&Wanted::default()), stands: None, goes: None }
    }

    /// The same with the time that everything else goes by.
    pub fn still_at(text: SharedString, time: Moment) -> Self {
        Self { stands: Some(time), ..Self::still(text) }
    }

    /// Moves one that stands still on by this much.
    pub fn pass(&mut self, time: Duration, cx: &mut Context<Self>) {
        self.stands = Some(self.now() + time);
        cx.notify();
    }

    /// The time that it is.
    pub(crate) fn now(&self) -> Moment {
        self.stands.unwrap_or_else(dwerg_services::clock::now)
    }

    /// What the clock will show after this long, to the minute.
    pub(crate) fn after(&self, time: Duration) -> SharedString {
        let half = Duration::from_secs(30);
        self.hours.text(&(self.now() + time + half)).into()
    }

    /// Shows the time in another way, unless it stands still.
    pub fn set(&mut self, wanted: &Wanted, cx: &mut Context<Self>) {
        if self.goes.is_some() {
            self.go(wanted, cx);
        }
    }

    fn go(&mut self, wanted: &Wanted, cx: &mut Context<Self>) {
        self.hours = hours(wanted);
        let format =
            ClockFormat { date: wanted.date, weekday: wanted.weekday, seconds: wanted.seconds, ..self.hours.clone() };
        let seconds = wanted.seconds;
        self.read(&format, cx);
        self.goes = Some(cx.spawn(async move |clock, cx| {
            let ticks = match Ticks::new() {
                Ok(ticks) => ticks,
                Err(error) => return tracing::error!("the clock stands still: {error}"),
            };
            loop {
                if let Err(error) = ticks.next(seconds).await {
                    return tracing::error!("the clock stands still: {error}");
                }
                if clock.update(cx, |clock, cx| clock.read(&format, cx)).is_err() {
                    return;
                }
            }
        }));
    }

    fn read(&mut self, format: &ClockFormat, cx: &mut Context<Self>) {
        let now = dwerg_services::clock::now();
        let text = format.text(&now);
        if *text != *self.time.text {
            self.time = Time { text: text.into(), spoken: format.spoken(&now).into() };
            cx.notify();
        }
    }
}

fn hours(wanted: &Wanted) -> ClockFormat {
    let region = ClockFormat::of_region(locale(|name| std::env::var(name).ok()));
    let hours_24 = wanted.format.map_or(region.hours_24, |hours| hours == Hours::Day);
    ClockFormat { hours_24, date: false, ..region }
}
