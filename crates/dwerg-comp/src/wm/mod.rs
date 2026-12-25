//! What the user does with windows: asks for them, carries them about and pulls their borders.

mod acts;
mod answers;
pub(crate) mod asked;
mod behind;
mod drift;
mod effects;
mod hand;
mod hover;
mod lift;
mod mark;
mod offer;
mod pull;
mod rules;
mod sizes;
mod snap;
mod switch;

use std::collections::{BTreeMap, BTreeSet};

use dwerg_layout::{Edges, Point, WindowId};

use crate::TimerId;

/// What is done with windows now.
#[derive(Default)]
pub struct Wm {
    hold: Option<hand::Hold>,
    lift: Option<lift::Lift>,
    mark: Option<mark::Mark>,
    drift: Option<drift::Drift>,
    leaving: Vec<effects::Leaving>,
    sizes: sizes::Sizes,
    pull: Option<pull::Pull>,
    /// Windows whose border was let go before they had answered, with the sides that were pulled.
    late: BTreeMap<WindowId, Edges>,
    /// Windows that were let go before they had chosen a size.
    dropped: BTreeMap<WindowId, (Point, hand::Grip)>,
    asked: asked::Asked,
    switch: Option<switch::Switch>,
    /// The windows that a dialog keeps from being used.
    behind: BTreeSet<WindowId>,
    asked_for_life: Vec<answers::Asked>,
    /// The focus goes to what is under the pointer then.
    rests: Option<TimerId>,
    /// The window that a button went down on, until it comes to the front.
    pressed: Option<(WindowId, TimerId)>,
    /// How long each answer to a size took while a border was pulled.
    #[cfg(feature = "test-control")]
    pub(crate) answers: Vec<(WindowId, std::time::Duration)>,
}
