//! The portal needs a readable caller. Exec replaces the private address space before it can inspect one.

use std::{
    cell::OnceCell,
    io,
    os::unix::ffi::OsStringExt,
    path::PathBuf,
    process::{ChildStdin, Command, Stdio},
    rc::Rc,
};

use nd::prelude::*;
use rustix::process::{DumpableBehavior, dumpable_behavior};

/// Settings can run its own executable even when it is not installed yet.
pub struct Helper(pub Box<dyn Fn() -> Command>);

/// Dropping the form closes the pipe, including while the portal is waiting for a choice.
#[derive(Default)]
pub(crate) struct Dialog(OnceCell<ChildStdin>);

pub const FAILED: &str = "Couldn’t open the file chooser. Try again.";

#[derive(Default)]
struct Failures(std::collections::HashSet<(nd::core::WindowId, String)>);

pub fn error(key: &str, cx: &App) -> Option<String> {
    let failures = cx.try_global::<Failures>()?;
    failures.0.contains(&(cx.current_window()?, key.to_owned())).then(|| FAILED.to_owned())
}

pub fn open(
    key: &str,
    window: &mut Window,
    cx: &mut App,
    dialog: OpenDialog,
    done: impl FnOnce(Option<PathBuf>, &mut App) + 'static,
) {
    let id = window.id();
    let button = (id, key.to_owned());
    if cx.try_global_mut::<Failures>().is_some_and(|failures| failures.0.remove(&button)) {
        cx.refresh_window(id);
    }
    if matches!(dumpable_behavior(), Ok(DumpableBehavior::Dumpable)) {
        window.open_dialog(cx, dialog, move |paths, cx| done(paths.and_then(|paths| paths.into_iter().next()), cx));
        return;
    }
    let owner = Rc::new(Dialog::default());
    let keep = owner.clone();
    choose(window, cx, dialog, &owner, move |result, cx| {
        drop(keep);
        match result {
            Ok(path) => done(path, cx),
            Err(_) => {
                if !cx.has_global::<Failures>() {
                    cx.set_global(Failures::default());
                }
                cx.global_mut::<Failures>().0.insert(button);
                cx.refresh_window(id);
            }
        }
    });
}

pub(crate) fn choose(
    window: &mut Window,
    cx: &mut App,
    dialog: OpenDialog,
    owner: &Rc<Dialog>,
    done: impl FnOnce(io::Result<Option<PathBuf>>, &mut App) + 'static,
) {
    let owner = Rc::downgrade(owner);
    let handover = cx.backend_as::<nd_backend_gpui::GpuiBackend>().map(|backend| backend.hand_over(window.id()));
    let parent = async move {
        if let Some(handover) = handover {
            return handover.await.parent.map(|parent| parent.to_portal()).unwrap_or_default();
        }
        String::new()
    };
    nd::system::spawn(parent, move |parent, cx| {
        let Some(active) = owner.upgrade() else { return };
        let mut command = cx.try_global::<Helper>().map_or_else(|| Command::new("dwerg-settings"), |run| run.0());
        let prompt = dialog.prompt.as_deref().unwrap_or("Choose");
        let title = dialog.title.as_deref().unwrap_or(prompt);
        let kind = if dialog.directories { "directory" } else { "file" };
        command.args(["--choose-file", &parent, kind, title, prompt]);
        for extension in dialog.extensions {
            command.arg(&*extension);
        }
        match start(command, &active) {
            Ok(receive) => {
                nd::system::spawn(
                    async move { receive.recv().await.unwrap_or_else(|_| Err(io::ErrorKind::BrokenPipe.into())) },
                    move |result, cx| {
                        if owner.upgrade().is_some() {
                            done(result, cx);
                        }
                    },
                );
            }
            Err(error) => {
                tracing::warn!(kind = ?error.kind(), "could not start the file chooser");
                done(Err(error), cx);
            }
        }
    });
}

type Choice = io::Result<Option<PathBuf>>;

fn start(mut command: Command, owner: &Dialog) -> io::Result<async_channel::Receiver<Choice>> {
    let mut child = command.stdin(Stdio::piped()).stdout(Stdio::piped()).spawn()?;
    let (send, receive) = async_channel::bounded(1);
    let pipe = child.stdin.take().ok_or_else(|| io::Error::other("missing chooser pipe"))?;
    std::thread::Builder::new().spawn(move || {
        let result = child.wait_with_output().and_then(|output| {
            if !output.status.success() {
                return Err(io::Error::other("file chooser failed"));
            }
            if output.stdout.is_empty() {
                return Ok(None);
            }
            let path = PathBuf::from(std::ffi::OsString::from_vec(output.stdout));
            if !path.is_absolute() {
                return Err(io::Error::other("invalid path"));
            }
            Ok(Some(path))
        });
        let _ = send.send_blocking(result);
    })?;
    let _ = owner.0.set(pipe);
    Ok(receive)
}
