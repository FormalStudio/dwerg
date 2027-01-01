//! What the system asks the user through the shell.

pub mod ask;
pub mod auth;
mod choose;
pub mod end;
mod keyring;
#[cfg(test)]
mod late;
mod mount;
mod pairing;
pub(crate) mod run;
mod secrets;
mod transfer;

use std::{cell::RefCell, rc::Rc, time::Duration};

use dwerg_ui::gpui::{App, Context, Entity, Render, px, size};

use crate::{
    dialog::{RADIUS, WIDTH},
    model::Desktop,
    surface::{Role, Surface, SurfaceEvent, SurfaceOptions, open_surface},
};

trait AgentDialog: Render + Sized + 'static {
    const NAME: &'static str;

    fn surface(&self) -> Option<&Surface>;
    fn set_surface(&mut self, surface: Option<Surface>, cx: &mut Context<Self>);
    fn event(&mut self, event: SurfaceEvent, cx: &mut Context<Self>);
    /// Its window cannot be made for now, which is tried further. Called after each such try.
    fn cannot_open(&mut self, _: &mut Context<Self>) {}
}

// The compositor finishes even a hidden window when the last output goes. The bus registration and pending
// questions belong to the shell, so keep the entity in the observer and replace only its window.
fn keep<D: AgentDialog>(dialog: &Entity<D>, desktop: &Entity<Desktop>, cx: &mut App) {
    let open = |dialog: &Entity<D>, cx: &mut App| {
        let options =
            SurfaceOptions { role: Role::Dialog, name: D::NAME.into(), display: None, size: size(WIDTH, px(1.)) };
        let (view, heard) = (dialog.clone(), dialog.downgrade());
        let listener = move |event, cx: &mut App| {
            heard.update(cx, |dialog, cx| dialog.event(event, cx)).ok();
        };
        let surface = open_surface(cx, options, listener, move |_, _| view)?;
        surface.role().set_radius(RADIUS.into());
        dialog.update(cx, |dialog, cx| dialog.set_surface(Some(surface), cx));
        Ok(())
    };
    // One task per missing window. Other changes of Desktop must not start more attempts.
    let task = Rc::new(RefCell::new(None));
    let reopen = {
        let task = task.clone();
        let dialog = dialog.clone();
        move |desktop: &Entity<Desktop>, cx: &mut App| {
            if desktop.read(cx).outputs.is_empty() {
                task.take();
            } else if dialog.read(cx).surface().is_none() && task.borrow().is_none() {
                let dialog = dialog.clone();
                task.replace(Some(cx.spawn(async move |cx| {
                    let tries = |is_late| {
                        cx.update(|cx| {
                            let opened = open(&dialog, cx);
                            if is_late && opened.is_err() {
                                dialog.update(cx, |dialog, cx| dialog.cannot_open(cx));
                            }
                            opened
                        })
                    };
                    try_open(D::NAME, TRIES, tries).await;
                })));
            }
        }
    };
    reopen(desktop, cx);
    let watch = reopen.clone();
    cx.observe(desktop, move |desktop, cx| watch(&desktop, cx)).detach();
    let (dialog, desktop) = (dialog.clone(), desktop.clone());
    cx.on_window_closed(move |cx, id| {
        if dialog.read(cx).surface().is_some_and(|s| s.window().window_id() == id) {
            dialog.update(cx, |dialog, cx| dialog.set_surface(None, cx));
            task.take();
            reopen(&desktop, cx);
        }
    })
    .detach();
}

/// How long after each failed try the next one comes. The last is for all that follow.
const TRIES: [Duration; 4] =
    [Duration::from_millis(100), Duration::from_millis(250), Duration::from_millis(500), Duration::from_secs(5)];

/// Ends once the window is there. `open` hears whether all the short waits are over.
async fn try_open(name: &str, waits: [Duration; 4], mut open: impl FnMut(bool) -> anyhow::Result<()>) {
    for tries in 0.. {
        let Err(error) = open(tries >= waits.len()) else { return };
        if tries == waits.len() - 1 {
            tracing::error!("the {name} dialog cannot open: {error:#}");
        }
        async_io::Timer::after(waits[tries.min(waits.len() - 1)]).await;
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    #[test]
    fn a_dialog_opens_however_late_its_window_can_be_made() {
        let (mut attempts, mut late) = (0, 0);
        async_io::block_on(super::try_open("test", [Duration::from_millis(1); 4], |is_late| {
            attempts += 1;
            late += u32::from(is_late);
            anyhow::ensure!(attempts == 9, "cannot create the window");
            Ok(())
        }));
        assert_eq!((attempts, late), (9, 5));
    }
}
