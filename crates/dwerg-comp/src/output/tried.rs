//! What each monitor offers, and a set of displays that somebody tries, as a program that arranges them does or the question
//! after a new mode. It stands before the settings until those say something else, or the session ends.

use dwerg_layout::Rect;
use dwerg_settings::{Display, Monitor, Use, of_monitors};
use smithay::utils::Transform;

use crate::{
    State,
    backend::{Offer, OfferedMode},
};

/// Why a set of displays is not in force.
pub type NotTried = String;

type Answer = Box<dyn FnOnce(&mut State, Result<(), NotTried>)>;

/// A set that is not decided yet.
pub(super) struct Trial {
    wanted: Vec<Display>,
    test: bool,
    /// What was tried before it, once this one is being put in force.
    before: Option<Vec<Display>>,
    done: Answer,
}

/// How a display that is lit is shown. One that mirrors another has what that one has.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Shown {
    /// Its scale.
    pub scale: f64,
    /// Where it is on the desktop.
    pub rect: Rect,
    /// How the display itself is turned.
    pub transform: Transform,
}

/// Whether a mode is one that is asked for. Half a hertz tells the rates apart, as where one is chosen.
fn is_asked_for(mode: &OfferedMode, said: &Display) -> bool {
    said.mode.is_none_or(|size| (i32::from(size.width), i32::from(size.height)) == mode.size)
        && said.rate.is_none_or(|hertz| (hertz * 1000. - f64::from(mode.refresh)).abs() < 500.)
}

/// Whether these monitors can have what is said of them, as far as they say so themselves.
fn can_be(offers: &[Offer], said: &[Display]) -> Result<(), NotTried> {
    let monitors: Vec<_> = offers.iter().map(|offer| offer.identity.clone().into()).collect();
    let of = of_monitors(said, &monitors).into_iter().map(|at| said.get(at?));
    let mut is_used = false;
    for (offer, said) in offers.iter().zip(of) {
        if said.is_some_and(|said| said.r#use == Some(Use::Off)) {
            continue;
        }
        is_used = true;
        if said.is_some_and(|said| !offer.modes.iter().any(|mode| is_asked_for(mode, said))) {
            return Err(format!("{} does not have this mode", offer.name));
        }
    }
    if is_used { Ok(()) } else { Err("no display would be used".into()) }
}

impl State {
    /// Each monitor that is connected, also one that is not used. How it is shown is there for one that is lit.
    pub fn offers(&self) -> Vec<(Offer, Option<Shown>)> {
        let shown = |id| {
            let transform = self.outputs.info(id)?.transform;
            let id = self.outputs.shown_by(id);
            Some(Shown { scale: self.outputs.info(id)?.scale, rect: self.outputs.rect(id)?, transform })
        };
        let with_shown = |offer: Offer| {
            let shown = offer.mode.and_then(|_| shown(offer.id));
            (offer, shown)
        };
        self.backend.offers().into_iter().map(with_shown).collect()
    }

    /// Has these displays instead of what the settings say of them, each record whole but for the layout of windows, or only
    /// asks whether that can be. `done` hears of it, at once or later. After a refusal everything is as it was before.
    ///
    /// A mode the monitor does not list is refused, and so is a set in which no display is used. While one is tried, the next
    /// one ends it as refused.
    pub fn try_displays(
        &mut self,
        wanted: Vec<Display>,
        test: bool,
        done: impl FnOnce(&mut Self, Result<(), NotTried>) + 'static,
    ) {
        self.end_trial("another set is tried");
        let said = [wanted.as_slice(), &self.settings.display].concat();
        if let Err(why) = can_be(&self.backend.offers(), &said) {
            return done(self, Err(why));
        }
        self.outputs.trial = Some(Trial { wanted, test, before: None, done: Box::new(done) });
        if let Some(answer) = self.backend.test_displays(&said) {
            self.displays_tested(answer);
        }
    }

    /// The driver has answered to the last [`Backend::test_displays`](crate::backend::Backend::test_displays). For the backend.
    pub fn displays_tested(&mut self, answer: Result<(), NotTried>) {
        let Some(mut trial) = self.outputs.trial.take_if(|trial| trial.before.is_none()) else { return };
        if trial.test || answer.is_err() {
            return (trial.done)(self, answer);
        }
        trial.before = Some(std::mem::replace(&mut self.outputs.tried, trial.wanted.clone()));
        self.outputs.trial = Some(trial);
        self.displays_changed();
        self.displays_moved();
    }

    /// Something of the monitors is different, or of what becomes of them. For the backend.
    pub fn displays_moved(&mut self) {
        self.boost_capability_changed();
        self.look_at_offers();
        if self.outputs.trial.as_ref().is_none_or(|trial| trial.before.is_none()) {
            return;
        }
        match self.backend.keeps_to(self.outputs.tried.len()) {
            None => {}
            Some(Err(why)) => self.end_trial(&why),
            Some(Ok(())) => {
                if let Some(trial) = self.outputs.trial.take() {
                    (trial.done)(self, Ok(()));
                }
            }
        }
    }

    /// What was tried last is refused after all, and what was there before is put back.
    fn end_trial(&mut self, why: &str) {
        let Some(trial) = self.outputs.trial.take() else { return };
        if let Some(before) = trial.before {
            self.outputs.tried = before;
            self.displays_changed();
        }
        (trial.done)(self, Err(why.into()));
    }

    /// The file says something else of displays. What it says of one that is there counts from then on.
    pub(crate) fn settings_said_displays(&mut self, before: &[Display]) {
        let monitors: Vec<_> = self.strips.monitors.values().cloned().collect();
        let all = |said: &[Display]| -> Vec<_> {
            let of = of_monitors(said, &monitors).into_iter().map(|at| said.get(at?));
            of.map(|said| {
                let Display { primary, r#use, scale, mode, rate, place, transform, vrr, .. } =
                    said.cloned().unwrap_or_default();
                (primary, r#use, scale, mode, rate, place, transform, vrr)
            })
            .collect()
        };
        if all(before) != all(&self.settings.display) {
            self.end_trial("the settings say something else");
            self.outputs.tried.clear();
        }
        self.displays_changed();
    }

    /// Tells those that show the displays, once anything of them is different.
    pub(super) fn look_at_offers(&mut self) {
        let offers = self.offers();
        if self.outputs.offers != offers {
            self.outputs.offers = offers;
            self.offers_changed();
        }
    }

    /// [`offers`](Self::offers) says something else than before.
    fn offers_changed(&mut self) {
        tracing::debug!(offers = ?self.outputs.offers, "the displays offer something else");
        self.tell_managers();
    }

    /// What is said of each of these monitors now, as a record for that one alone. Without a mode that it fell back from, or
    /// nothing else could be tried either.
    pub(crate) fn records_for(&self, offers: &[(Offer, Option<Shown>)]) -> Vec<Display> {
        let monitors: Vec<_> = offers.iter().map(|(offer, _)| Monitor::from(offer.identity.clone())).collect();
        let of = of_monitors(&self.outputs.records, &monitors);
        let text = |text: String| Some(text).filter(|text| !text.is_empty());
        let record = |((Monitor { make, model, serial, connector }, at), (offer, _)): (
            (Monitor, Option<usize>),
            &(Offer, _),
        )| {
            let mut said = at.and_then(|at| self.outputs.records.get(at)).cloned().unwrap_or_default();
            let has = |mode: &OfferedMode| is_asked_for(mode, &said);
            if !offer.mode.map_or_else(|| offer.modes.iter().any(has), |at| offer.modes.get(at).is_some_and(has)) {
                (said.mode, said.rate) = (None, None);
            }
            Display { make: text(make), model: text(model), serial: text(serial), connector: text(connector), ..said }
        };
        monitors.into_iter().zip(of).zip(offers).map(record).collect()
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "a test ends at the first thing that is wrong")]
mod tests {
    use dwerg_layout::OutputId;
    use dwerg_settings::{Size, Vary};

    use super::*;
    use crate::output::Identity;

    fn offer(number: u32) -> Offer {
        let modes = [(1920, 1080, 60_000), (1920, 1080, 59_940), (1280, 720, 60_000)];
        let mode = |(width, height, refresh)| OfferedMode { size: (width, height), refresh, preferred: false };
        Offer {
            id: OutputId::new(number).unwrap(),
            name: format!("DP-{number}"),
            identity: Identity { connector: format!("DP-{number}"), ..Identity::default() },
            builtin: false,
            millimetres: (0, 0),
            modes: modes.map(mode).to_vec(),
            mode: Some(0),
            can_vary: None,
            vary: Vary::Games,
        }
    }

    fn said(number: u32, mode: Option<(u16, u16)>, rate: Option<f64>, r#use: Use) -> Display {
        let mode = mode.map(|(width, height)| Size { width, height });
        Display { connector: Some(format!("DP-{number}")), mode, rate, r#use: Some(r#use), ..Display::default() }
    }

    #[test]
    fn a_set_has_only_what_the_monitors_list_and_uses_one_of_them() {
        let offers = [offer(1), offer(2)];
        let can = |said: &[Display]| can_be(&offers, said).is_ok();
        assert!(can(&[]));
        assert!(can(&[said(1, Some((1280, 720)), Some(60.), Use::Extend), said(2, None, Some(59.94), Use::Extend)]));
        assert!(can(&[said(1, None, None, Use::Off)]));
        assert!(!can(&[said(1, None, None, Use::Off), said(2, None, None, Use::Off)]), "none is used");
        assert!(!can(&[said(2, Some((1280, 800)), None, Use::Extend)]));
        assert!(!can(&[said(2, Some((1280, 720)), Some(75.), Use::Extend)]));
        assert!(can(&[said(2, Some((1280, 800)), None, Use::Off)]), "nobody sees that mode");
        // The first one that is for a monitor counts.
        assert!(can(&[said(1, None, None, Use::Extend), said(1, Some((1, 1)), None, Use::Extend)]));
    }
}
