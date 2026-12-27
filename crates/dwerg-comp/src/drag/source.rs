//! Where what one app gives to another comes from.

use std::{
    any::Any,
    os::fd::OwnedFd,
    sync::{Mutex, PoisonError},
};

use smithay::{
    input::dnd::{DndAction, Source, SourceMetadata},
    reexports::wayland_server::protocol::wl_data_device_manager::DndAction as Actions,
    utils::IsAlive,
};

/// How it ended for the app that began it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum End {
    /// The target has it.
    Finished,
    Cancelled,
}

/// Any source, of Wayland or of X11, that remembers how it ended. It hears of one end only.
pub(super) struct Dragged {
    source: Box<dyn Source>,
    end: Mutex<Option<End>>,
}

impl Dragged {
    pub fn new(source: Box<dyn Source>) -> Self {
        Self { source, end: Mutex::new(None) }
    }

    pub fn end(&self) -> Option<End> {
        *self.end.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// What it can do.
    pub fn actions(&self) -> Actions {
        let can = self.metadata().map(|it| it.dnd_actions).unwrap_or_default();
        can.into_iter().fold(Actions::empty(), |all, one| all | Actions::from(one))
    }

    /// Says whether it had not ended before.
    fn ends(&self, end: End) -> bool {
        let mut is = self.end.lock().unwrap_or_else(PoisonError::into_inner);
        let first = is.is_none();
        is.get_or_insert(end);
        first
    }
}

impl IsAlive for Dragged {
    fn alive(&self) -> bool {
        self.source.alive()
    }
}

impl Source for Dragged {
    fn is_client_local(&self, target: &dyn Any) -> bool {
        self.source.is_client_local(target)
    }

    fn metadata(&self) -> Option<SourceMetadata> {
        self.source.metadata()
    }

    fn accepted(&self, mime_type: Option<String>) {
        self.source.accepted(mime_type);
    }

    fn choose_action(&self, action: DndAction) {
        self.source.choose_action(action);
    }

    fn send(&self, mime_type: &str, fd: OwnedFd) {
        self.source.send(mime_type, fd);
    }

    fn drop_performed(&self) {
        self.source.drop_performed();
    }

    fn cancel(&self) {
        if self.ends(End::Cancelled) {
            self.source.cancel();
        }
    }

    fn finished(&self) {
        if self.ends(End::Finished) {
            self.source.finished();
        }
    }
}
