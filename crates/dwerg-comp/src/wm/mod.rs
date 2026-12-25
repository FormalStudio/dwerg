//! What the user does with windows: asks for them, carries them about and pulls their borders.

mod acts;
mod answers;
pub(crate) mod asked;
mod effects;
mod hand;
pub(crate) mod held;
mod mark;
mod pull;
mod snap;
mod switch;

use std::collections::BTreeMap;

use dwerg_layout::{Edges, Point, WindowId};

/// What is done with windows now.
#[derive(Default)]
pub struct Wm {
    hold: Option<hand::Hold>,
    mark: Option<mark::Mark>,
    leaving: Vec<effects::Leaving>,
    pull: Option<pull::Pull>,
    /// Windows whose border was let go before they had answered, with the sides that were pulled.
    late: BTreeMap<WindowId, Edges>,
    /// Windows that were let go before they had chosen a size.
    dropped: BTreeMap<WindowId, (Point, hand::Grip)>,
    asked: asked::Asked,
    switch: Option<switch::Switch>,
    asked_for_life: Vec<answers::Asked>,
    /// How long each answer to a size took while a border was pulled.
    #[cfg(feature = "test-control")]
    pub(crate) answers: Vec<(WindowId, std::time::Duration)>,
}
