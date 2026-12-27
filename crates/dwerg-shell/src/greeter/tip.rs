//! The name of a control that is only a sign, beside it while a pointer rests there.

use std::time::{Duration, Instant};

use dwerg_ui::{
    gpui::{
        Context, Div, InteractiveElement, ParentElement, Pixels, Role as Name, SharedString, Stateful,
        StatefulInteractiveElement, Styled, Task, Window, px,
    },
    style::{Style, Type},
};

use super::view::Screen;

/// How long a pointer rests before a name comes, and how long after one the next comes at once.
const DELAY: Duration = Duration::from_millis(500);
/// Between a control and its name.
pub const AWAY: Pixels = px(6.);

/// What has a name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Of {
    Submit,
    Layout,
    Access,
    Power,
}

#[derive(Default)]
pub struct Tip {
    /// Where the pointer is.
    over: Option<Of>,
    is_shown: bool,
    /// When a name went last.
    went: Option<Instant>,
    waits: Option<Task<()>>,
}

impl Tip {
    /// The control whose name is shown.
    pub fn of(&self) -> Option<Of> {
        self.over.filter(|_| self.is_shown)
    }

    /// False when the name comes later.
    fn comes(&mut self, of: Of, now: Instant) -> bool {
        self.is_shown |= self.went.is_some_and(|went| now.duration_since(went) < DELAY);
        self.over = Some(of);
        self.is_shown
    }

    fn goes(&mut self, now: Instant) {
        if self.of().is_some() {
            self.went = Some(now);
        }
        (self.over, self.is_shown, self.waits) = (None, false, None);
    }
}

impl Screen {
    pub(super) fn hovers(&mut self, of: Of, on: bool, cx: &mut Context<Self>) {
        // The next control can say that it is entered before this one says that it is left.
        if !on && self.tip.over != Some(of) {
            return;
        }
        self.tip.goes(Instant::now());
        if on && !self.tip.comes(of, Instant::now()) {
            self.tip.waits = Some(cx.spawn(async move |screen, cx| {
                cx.background_executor().timer(DELAY).await;
                screen
                    .update(cx, |screen, cx| {
                        screen.tip.is_shown = true;
                        cx.notify();
                    })
                    .ok();
            }));
        }
        cx.notify();
    }

    /// A press says that the control is known.
    pub(super) fn no_tip(&mut self) {
        self.tip = Tip::default();
    }
}

/// The name and how wide it is.
pub fn tip(name: &SharedString, style: &Style, window: &Window) -> (Stateful<Div>, Pixels) {
    let (text, wide) = style.label_text(name, Type::Title, style.widest_label(), window);
    let label = style.label(Type::Title).id("tip").role(Name::Tooltip).aria_label(name.clone());
    (label.w(wide).child(text), wide)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_name_of_the_next_control_comes_at_once() {
        let (mut tip, begin) = (Tip::default(), Instant::now());
        let at = |ms| begin + Duration::from_millis(ms);
        assert!(!tip.comes(Of::Access, at(0)));
        tip.goes(at(100));
        assert!(!tip.comes(Of::Power, at(110)), "none was there before");
        tip.is_shown = true;
        assert_eq!(tip.of(), Some(Of::Power));
        tip.goes(at(1000));
        assert_eq!(tip.of(), None);
        assert!(tip.comes(Of::Access, at(1400)));
        tip.goes(at(1500));
        assert!(!tip.comes(Of::Access, at(2000)));
    }
}
