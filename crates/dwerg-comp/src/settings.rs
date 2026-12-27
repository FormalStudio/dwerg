//! The user's settings file: read before the first frame, and followed on the thread of its watch.

use std::path::{Path, PathBuf};

use dwerg_settings::{Mistake, Settings, Watch};
use smithay::reexports::calloop::{
    LoopHandle,
    channel::{Event, channel},
};

use crate::State;

/// Reads the file, and has every change of it reach [`State::set_settings`] until the watch is dropped.
pub(crate) fn follow(
    file: &Path,
    kept: Option<PathBuf>,
    handle: &LoopHandle<'static, State>,
) -> Result<(Settings, Option<Watch>), Box<dyn std::error::Error>> {
    let (to, from) = channel();
    let swap = |event, (): &mut (), state: &mut State| {
        if let Event::Msg(settings) = event {
            state.set_settings(settings);
        }
    };
    handle.insert_source(from, swap).map_err(|error| error.error)?;
    let name = file.display().to_string();
    let changed = {
        let name = name.clone();
        move |settings, mistakes: Vec<Mistake>| {
            tell(&name, &mistakes);
            // It fails when the compositor has ended.
            to.send(settings).ok();
        }
    };
    if let Err(error) = dwerg_settings::take_back(file, kept.as_deref()) {
        tracing::error!("the displays do not go back: {error}");
    }
    let (settings, mistakes, watch) = Watch::start(file, kept, changed);
    tell(&name, &mistakes);
    let watch = watch.inspect_err(|error| tracing::error!("{name} is not followed: {error}")).ok();
    Ok((settings, watch))
}

fn tell(file: &str, mistakes: &[Mistake]) {
    mistakes.iter().for_each(|mistake| tracing::error!("{file}: {mistake}"));
}
