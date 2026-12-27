//! What another session has left lit when this one takes a card for the first time: the last picture of the login screen, above
//! all. Each display keeps it until it is lit with a picture of ours, so nothing is black in between.

use std::io;

use smithay::{
    backend::drm::DrmDeviceFd,
    reexports::drm::control::{AtomicCommitFlags, Device as _, connector, crtc},
};

use crate::trial::{Question, pipe_of, planes};

/// A pipe that shows something of another session on this connector.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Left {
    pub connector: connector::Handle,
    pub crtc: crtc::Handle,
}

/// Switches off what cannot go on as it is, and says what does. A pipe goes on when it is that of one connector alone.
pub fn take(card: &DrmDeviceFd) -> io::Result<Vec<Left>> {
    let all = card.resource_handles()?;
    let mut on = Vec::new();
    for connector in all.connectors() {
        on.extend(pipe_of(card, *connector)?.map(|crtc| Left { connector: *connector, crtc }));
    }
    let shown: Vec<_> = planes(card)?.into_iter().filter(|plane| plane.is_primary).filter_map(|it| it.now).collect();
    let (mut stays, mut goes) = (Vec::new(), Vec::new());
    for crtc in all.crtcs() {
        let own: Vec<_> = on.iter().filter(|left| left.crtc == *crtc).collect();
        match own[..] {
            [left] if shown.contains(crtc) => stays.push(*left),
            [] if card.get_crtc(*crtc)?.mode().is_none() => {}
            _ => goes.push(*crtc),
        }
    }
    free(card, &goes)?;
    Ok(stays)
}

/// Switches these pipes off with all that is on them.
pub fn free(card: &DrmDeviceFd, pipes: &[crtc::Handle]) -> io::Result<()> {
    if pipes.is_empty() {
        return Ok(());
    }
    let mut question = Question::new(card);
    for connector in card.resource_handles()?.connectors() {
        if pipe_of(card, *connector)?.is_some_and(|crtc| pipes.contains(&crtc)) {
            question.connect(*connector, None)?;
        }
    }
    for plane in planes(card)?.iter().filter(|plane| plane.now.is_some_and(|crtc| pipes.contains(&crtc))) {
        question.empty(plane.handle)?;
    }
    for crtc in pipes {
        question.pipe(*crtc, None)?;
    }
    question.commit(AtomicCommitFlags::ALLOW_MODESET)
}
