//! What is taken for a game (`docs/ARCHITECTURE.md`, "Games"). Nothing here is proof, and nothing that others are kept from
//! hangs on it.

use std::{cell::RefCell, collections::HashMap};

use dwerg_layout::WindowId;
use smithay::{
    reexports::{
        wayland_protocols::wp::content_type::v1::server::wp_content_type_v1::Type,
        wayland_server::{Resource, protocol::wl_surface::WlSurface},
    },
    wayland::{compositor::with_states, content_type::ContentTypeSurfaceCachedState},
};

use super::{Kind, Program};
use crate::{State, state::ClientState, x11::X11App};

/// The X11 windows whose process was looked at, by its number, and whether that is a game. Xwayland is the client of them all,
/// and a window is asked about too often to read `/proc` each time.
#[derive(Default)]
pub(crate) struct X11Games(RefCell<HashMap<WindowId, (u32, bool)>>);

impl State {
    /// Whether a window is taken for a game: by what the user says of its app, else by its content, its app id, or the
    /// process it comes from.
    pub(crate) fn is_game(&self, root: &WlSurface) -> bool {
        self.game_profile(root).0
    }

    pub(crate) fn game_profile(&self, root: &WlSurface) -> (bool, Option<&dwerg_settings::App>) {
        let Some(window) = self.xdg.window(root) else { return (false, None) };
        let (app, known) = self.xdg.with_app_id(window, |id| (self.settings.apps.get(id), is_games_id(id)));
        if let Some(said) = app.and_then(|app| app.game) {
            return (said, app.filter(|_| said));
        }
        let content = with_states(root, |states| {
            let cached = states.cached_state.has::<ContentTypeSurfaceCachedState>();
            cached.then(|| *states.cached_state.get::<ContentTypeSurfaceCachedState>().current().content_type())
        });
        let game = content == Some(Type::Game)
            || known
            || {
                let client = root.client();
                let data = client.as_ref().and_then(|client| client.get_data::<ClientState>());
                data.is_some_and(|data| matches!(&data.kind, Kind::App(program) if program.game))
            }
            || self.is_x11_game(window);
        (game, app.filter(|_| game))
    }

    fn is_x11_game(&self, window: WindowId) -> bool {
        let Some(X11App::Process(number)) = self.x11_app(window) else { return false };
        let known = self.x11_games.0.borrow().get(&window).copied();
        if let Some((_, game)) = known.filter(|(of, _)| *of == number) {
            return game;
        }
        let game = Program::of_process(number).game;
        let mut all = self.x11_games.0.borrow_mut();
        all.retain(|window, _| self.xdg.x11_window(*window).is_some());
        all.insert(window, (number, game));
        game
    }
}

fn is_games_id(app_id: &str) -> bool {
    let exe = app_id.len().checked_sub(4).and_then(|at| app_id.get(at..));
    app_id.starts_with("steam_app_")
        || matches!(app_id, "gamescope" | "steam_proton")
        || exe.is_some_and(|end| end.eq_ignore_ascii_case(".exe"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_game_is_known_by_its_app_id() {
        assert!(["steam_app_620", "steam_proton", "gamescope", "Celeste.exe", "GAME.EXE"].into_iter().all(is_games_id));
        assert!(
            !["", "exe", "steam", "steam_proton_helper", "org.gnome.Nautilus", "é.ex"].into_iter().any(is_games_id)
        );
    }
}
