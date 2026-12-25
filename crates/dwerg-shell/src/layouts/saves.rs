//! What the user chose for the workspaces, on its way into the user's file.

use std::{collections::BTreeMap, path::PathBuf};

use dwerg_settings::{TilingLayout, write_workspace_layout};
use dwerg_ui::gpui::{AppContext, Context};

use crate::model::SaveLayout;

/// One is written after the other. Of several for one workspace that wait only the last one is, so the file never goes back
/// to an earlier one.
pub struct Saves {
    file: Option<PathBuf>,
    queue: Queue,
}

/// What is to be written, by the number of the workspace.
#[derive(Default)]
struct Queue {
    waiting: BTreeMap<u32, Option<TilingLayout>>,
    writes: bool,
}

impl Queue {
    /// Whether nothing is being written, so that somebody has to begin.
    fn put(&mut self, number: u32, layout: Option<TilingLayout>) -> bool {
        self.waiting.insert(number, layout);
        !std::mem::replace(&mut self.writes, true)
    }

    /// The next one to write, once the one before it is.
    fn next(&mut self) -> Option<(u32, Option<TilingLayout>)> {
        let next = self.waiting.pop_first();
        self.writes = next.is_some();
        next
    }
}

impl Saves {
    /// For this file. Without one nothing is kept.
    pub fn new(file: Option<PathBuf>) -> Self {
        Self { file, queue: Queue::default() }
    }

    /// Writes a choice as soon as those before it are written.
    pub fn save(&mut self, SaveLayout { number, layout }: &SaveLayout, cx: &mut Context<Self>) {
        let Some(file) = self.file.clone() else { return };
        let layout = match layout.as_deref().map(TilingLayout::named) {
            Some(None) => return tracing::error!("the settings have no layout {layout:?}"),
            named => named.flatten(),
        };
        if !self.queue.put(*number, layout) {
            return;
        }
        let writing = cx.spawn(async move |saves, cx| {
            while let Ok(Some((number, layout))) = saves.update(cx, |saves, _| saves.queue.next()) {
                let to = file.clone();
                let written = cx.background_spawn(async move { write_workspace_layout(&to, number, layout) }).await;
                // Some have a file that a program makes for them. The choice then counts until the session ends.
                if let Err(error) = written {
                    tracing::error!("the layout of workspace {number} is not saved in {}: {error}", file.display());
                }
            }
        });
        writing.detach();
    }
}

#[cfg(test)]
mod tests {
    use TilingLayout::{Dwindle, Free, Scrolling};

    use super::*;

    #[test]
    fn only_the_last_choice_for_a_workspace_waits_for_the_one_that_is_written() {
        let mut queue = Queue::default();
        assert!(queue.put(2, Some(Dwindle)));
        assert_eq!(queue.next(), Some((2, Some(Dwindle))));
        for (number, layout) in [(2, Some(Scrolling)), (1, Some(Free)), (2, None)] {
            assert!(!queue.put(number, layout), "one is written already");
        }
        assert_eq!([(); 3].map(|()| queue.next()), [Some((1, Some(Free))), Some((2, None)), None]);
        assert!(queue.put(1, None), "the one that wrote has ended");
    }
}
