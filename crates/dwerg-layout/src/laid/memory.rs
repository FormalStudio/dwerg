//! What is written down of how a workspace is laid out, and a window that gets the leaf of one that was waited for.

use serde::{Deserialize, Serialize};

use super::{Laid, Shelf};
use crate::{Dwindle, Free, Layout, Scrolling, WindowId};

/// The layouts that are there in every session.
const LAYOUTS: [&dyn Layout; 3] = [&Free, &Dwindle, &Scrolling];

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct Written {
    chosen: Vec<Option<String>>,
    layout: String,
    order: Vec<WindowId>,
    now: Shelf,
    kept: Vec<(String, Shelf)>,
}

fn by_name(name: &str) -> Option<&'static dyn Layout> {
    LAYOUTS.into_iter().find(|layout| layout.id() == name)
}

impl From<Laid> for Written {
    fn from(laid: Laid) -> Self {
        // Whoever stands in for a layout does so with an arrangement that this one can go on with.
        let layout = laid.wanted().id().to_owned();
        Self {
            chosen: laid.chosen.iter().map(|chosen| chosen.map(|layout| layout.id().to_owned())).collect(),
            kept: laid.kept.into_iter().map(|(layout, shelf)| (layout.id().to_owned(), shelf)).collect(),
            layout,
            order: laid.order,
            now: laid.now,
        }
    }
}

impl From<Written> for Laid {
    /// One with a layout that is not there any more keeps only the order of its windows.
    fn from(written: Written) -> Self {
        let mut laid = Self { order: written.order, ..Self::default() };
        let known = |chosen: Option<String>| match chosen {
            Some(name) => by_name(&name).map(Some),
            None => Some(None),
        };
        laid.chosen = written.chosen.into_iter().filter_map(known).collect();
        laid.kept =
            written.kept.into_iter().filter_map(|(name, shelf)| Some((by_name(&name)?, shelf.usable()))).collect();
        if let Some(layout) = by_name(&written.layout) {
            (laid.layout, laid.now) = (layout, written.now.usable());
        }
        laid
    }
}

impl Shelf {
    /// With shares that can be reckoned with and each window once, whoever wrote it.
    fn usable(mut self) -> Self {
        self.arrangement.keep(&mut |_| true);
        self
    }

    fn rename(&mut self, from: WindowId, to: WindowId) {
        self.arrangement.swap(from, to);
        let lefts = self.rest.iter_mut().flat_map(|rest| rest.lefts.iter_mut().map(|(id, _)| id));
        let lists = self.order.iter_mut().chain(&mut self.left_out).chain(&mut self.followed).chain(lefts);
        lists.filter(|id| **id == from).for_each(|id| *id = to);
        if let Some(rest) = self.rest.as_mut().filter(|rest| rest.by.window == from) {
            rest.by.window = to;
        }
        if let Some(told) = self.told.remove(&from) {
            self.told.insert(to, told);
        }
    }
}

impl Laid {
    /// Gives a window everything that another one had here.
    pub(crate) fn rename(&mut self, from: WindowId, to: WindowId) {
        self.order.iter_mut().filter(|id| **id == from).for_each(|id| *id = to);
        self.now.rename(from, to);
        self.kept.iter_mut().for_each(|(_, shelf)| shelf.rename(from, to));
        if let Some(place) = self.places.remove(&from) {
            self.places.insert(to, place);
        }
    }
}
