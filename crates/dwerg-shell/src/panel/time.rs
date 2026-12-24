//! The clock of all bars.

use dwerg_services::clock::{ClockFormat, Ticks, locale};
use dwerg_settings::{Clock as Wanted, Hours};
use dwerg_ui::gpui::{App, AppContext, Entity, SharedString};

/// What the clock shows. It changes when a minute begins, or a second if those are shown.
pub struct Clock {
    /// In the bar.
    pub text: SharedString,
    /// For a screen reader.
    pub spoken: SharedString,
}

impl Clock {
    /// A clock that goes.
    pub fn start(wanted: &Wanted, cx: &mut App) -> Entity<Self> {
        let region = ClockFormat::of_region(locale(|name| std::env::var(name).ok()));
        let format = ClockFormat {
            hours_24: wanted.format.map_or(region.hours_24, |hours| hours == Hours::Day),
            date: wanted.date,
            weekday: wanted.weekday,
            seconds: wanted.seconds,
            ..region
        };
        let seconds = wanted.seconds;
        let read = move || {
            let now = dwerg_services::clock::now();
            Self { text: format.text(&now).into(), spoken: format.spoken(&now).into() }
        };
        let clock = cx.new(|_| read());
        let going = clock.downgrade();
        cx.spawn(async move |cx| {
            let ticks = match Ticks::new() {
                Ok(ticks) => ticks,
                Err(error) => return tracing::error!("the clock stands still: {error}"),
            };
            loop {
                if let Err(error) = ticks.next(seconds).await {
                    return tracing::error!("the clock stands still: {error}");
                }
                let shown = going.update(cx, |clock, cx| {
                    let now = read();
                    if now.text != clock.text {
                        *clock = now;
                        cx.notify();
                    }
                });
                if shown.is_err() {
                    return;
                }
            }
        })
        .detach();
        clock
    }
}
