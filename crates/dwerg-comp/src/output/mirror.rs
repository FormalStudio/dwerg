//! Displays that show what the primary one does, scaled to fit. Neither the layout nor an app has one of them, so nothing
//! moves when they come or go. Each draws the scene for itself, at its own rate.

use std::time::Duration;

use dwerg_anim::Time;
use dwerg_layout::OutputId;
use dwerg_scene::{Audience, Frame, NodeId};
use dwerg_settings::Use;

use super::{
    Outputs,
    coming::{BEHIND, WAIT},
};
use crate::{State, backend::OutputInfo, lock::PLAIN};

pub(super) struct Mirror {
    info: OutputInfo,
    stage: Stage,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Stage {
    /// It is not lit yet, and its first picture is drawn soon.
    Waits,
    /// The backend has that picture.
    Told,
    Lit,
}

impl Outputs {
    /// What the backend said of a display that mirrors another one.
    pub(super) fn mirror(&self, id: OutputId) -> Option<&OutputInfo> {
        self.mirrors.get(&id).map(|mirror| &mirror.info)
    }

    /// Those that are lit.
    pub(crate) fn lit_mirrors(&self) -> impl Iterator<Item = OutputId> {
        self.mirrors.iter().filter(|(_, mirror)| mirror.stage == Stage::Lit).map(|(id, _)| *id)
    }

    /// Those that show what is on an output.
    pub(crate) fn mirrors_of(&self, id: OutputId) -> Vec<OutputId> {
        self.lit_mirrors().filter(|_| self.mirrored == Some(id)).collect()
    }

    /// The output whose picture a display shows: another one's if it is a mirror.
    pub(crate) fn shown_by(&self, id: OutputId) -> OutputId {
        self.mirrored.filter(|_| self.mirrors.contains_key(&id)).unwrap_or(id)
    }

    /// Whether one that no lid covers is on its way.
    pub(super) fn a_mirror_comes(&self) -> bool {
        self.mirrors.values().any(|mirror| mirror.stage != Stage::Lit && !mirror.info.builtin)
    }
}

impl State {
    fn is_to_mirror(&self, id: OutputId) -> bool {
        self.said_of(id).is_some_and(|said| said.r#use == Some(Use::Mirror))
    }

    /// What a display shows at a moment, or some nodes of that alone.
    pub(crate) fn sample(&self, output: OutputId, at: Time, nodes: Option<&[NodeId]>) -> Option<Frame> {
        match (self.outputs.mirror(output), nodes) {
            (Some(info), _) => {
                let nodes = nodes.map(|nodes| (nodes, PLAIN));
                let changes = nodes.is_none().then(|| self.replacements());
                let audience = changes.as_ref().map_or(Audience::User, Audience::Others);
                self.scene.sample_onto(self.outputs.shown_by(output), at, nodes, (output, info.size), audience)
            }
            (None, Some(nodes)) => self.scene.sample_from(output, at, nodes, PLAIN),
            (None, None) => self.scene.sample(output, at),
        }
    }

    /// A display comes, and mirrors another one if it is to and there is one. Says whether it does.
    pub(super) fn comes_as_mirror(&mut self, info: &OutputInfo) -> bool {
        let id = info.id;
        if self.outputs.mirrors.remove(&id).is_some() {
            self.forget_pictures(id);
        }
        let entries = &self.outputs.entries;
        if !self.is_to_mirror(id) || entries.is_empty() || entries.contains_key(&id) {
            return false;
        }
        tracing::info!(?id, size = ?info.size, "a mirror comes");
        self.outputs.mirrors.insert(id, Mirror { info: info.clone(), stage: Stage::Waits });
        self.find_mirrored();
        self.share_lid();
        let wait = if self.has_planned() { BEHIND } else { Duration::ZERO };
        self.after(wait, move |state| state.light_mirror(id, false));
        true
    }

    /// Draws the first picture of one that waits for that, which has no window in it.
    pub(super) fn light_mirrors(&mut self) {
        let waiting = self.outputs.mirrors.iter().filter(|(_, mirror)| mirror.stage == Stage::Waits);
        waiting.map(|(id, _)| *id).collect::<Vec<_>>().into_iter().for_each(|id| self.light_mirror(id, false));
    }

    /// The same for those whose picture is of the session, which is locked now.
    pub(super) fn light_mirrors_again(&mut self) {
        let told = self.outputs.mirrors.iter().filter(|(_, mirror)| mirror.stage == Stage::Told);
        told.map(|(id, _)| *id).collect::<Vec<_>>().into_iter().for_each(|id| self.light_mirror(id, true));
    }

    fn light_mirror(&mut self, id: OutputId, again: bool) {
        let stage = if again { Stage::Told } else { Stage::Waits };
        if self.outputs.mirrors.get(&id).is_none_or(|mirror| mirror.stage != stage) {
            return;
        }
        self.find_mirrored();
        let Some(source) = self.outputs.mirrored else {
            // What it was to show has stayed away.
            if let Some(mirror) = self.outputs.mirrors.remove(&id) {
                self.comes_until(mirror.info, self.now() + self.outputs.held.wait(WAIT));
            }
            return;
        };
        if self.outputs.is_new(source) {
            return;
        }
        if let Some(mirror) = self.outputs.mirrors.get_mut(&id) {
            mirror.stage = Stage::Told;
        }
        self.lay_committed();
        let first = self.first_picture(source, id, true);
        self.backend.light(id, first.as_ref());
        if let Some(frame) = &first {
            self.keep_buffers(frame);
        }
    }

    /// One that was to come stays away.
    pub(super) fn mirror_stays_away(&mut self, id: OutputId) {
        if self.outputs.mirrors.remove(&id).is_some() {
            self.forget_pictures(id);
            self.share_lid();
        }
    }

    /// Takes the displays out of these that are not for the layout. One of all has to be, and one that is not to mirror any more
    /// goes on until it has its wallpaper and its panel.
    pub(super) fn take_mirrors(&mut self, all: &mut Vec<OutputInfo>, is_one_held: bool) -> Vec<OutputInfo> {
        let is_whole = |info: &OutputInfo| !self.is_to_mirror(info.id) && self.outputs.mirror(info.id).is_none();
        let is_one_there = is_one_held || all.iter().any(is_whole);
        let own = |info: &&OutputInfo| self.outputs.entries.contains_key(&info.id);
        let no_mirror = |info: &&OutputInfo| !self.is_to_mirror(info.id);
        let stays = all.iter().find(no_mirror).or(all.iter().find(own)).or(all.first()).map(|info| info.id);
        let stays = stays.filter(|_| !is_one_there);
        let is_mirror = |info: &mut OutputInfo| {
            let is_mirror = self.is_to_mirror(info.id) || is_one_there && self.outputs.mirror(info.id).is_some();
            is_mirror && Some(info.id) != stays
        };
        let mirrors: Vec<_> = all.extract_if(.., is_mirror).collect();
        self.outputs.mirrors.retain(|id, _| !all.iter().any(|info| info.id == *id));
        mirrors
    }

    /// These displays are lit and mirror the primary one, and no others do.
    pub(super) fn set_mirrors(&mut self, all: Vec<OutputInfo>) {
        let is_gone =
            |id: &OutputId, mirror: &Mirror| mirror.stage == Stage::Lit && !all.iter().any(|info| info.id == *id);
        let gone: Vec<_> = self.outputs.mirrors.extract_if(.., |id, mirror| is_gone(id, mirror)).collect();
        gone.into_iter().for_each(|(id, _)| self.forget_pictures(id));
        let mut different = Vec::new();
        for info in all {
            let id = info.id;
            let is_to_mirror = self.is_to_mirror(id);
            let is_coming = self.outputs.entries.contains_key(&id);
            if is_to_mirror && is_coming {
                self.output_stays_away(id);
            }
            let before = self.outputs.mirrors.insert(id, Mirror { info: info.clone(), stage: Stage::Lit });
            if before.is_none_or(|before| before.stage != Stage::Lit || !before.info.is_like(&info)) {
                different.push(id);
            }
            if !is_to_mirror && !is_coming {
                self.comes_until(info, self.now() + self.outputs.held.wait(WAIT));
            }
        }
        if self.find_mirrored() {
            different = self.outputs.lit_mirrors().collect();
            for id in &different {
                // It goes dark with what it shows.
                let lit = !self.is_dark(self.outputs.shown_by(*id));
                if !self.outputs.dark && !self.is_locked() && self.is_off(*id) == lit {
                    self.power(*id, lit);
                }
            }
        }
        different.into_iter().for_each(|id| self.redraw(id));
        self.light_mirrors();
    }

    /// Looks which display is the primary one, and says whether that is another one than before.
    fn find_mirrored(&mut self) -> bool {
        let primary = self.desktop.layout().primary_output().filter(|id| self.outputs.entries.contains_key(id));
        // Before the first one is lit, it is the one that will be.
        let now = primary.or_else(|| self.outputs.entries.keys().next().copied());
        std::mem::replace(&mut self.outputs.mirrored, now) != now
    }

    /// A mirror has what it needs to be a display of its own.
    pub(super) fn ends_mirror(&mut self, id: OutputId) -> bool {
        let is_one = self.outputs.mirrors.remove(&id).is_some();
        if is_one {
            self.settle_outputs(self.backend.outputs());
        }
        is_one
    }
}
