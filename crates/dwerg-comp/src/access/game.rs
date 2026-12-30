//! What is taken for a game (`docs/ARCHITECTURE.md`, "Games"). Nothing here is proof, and nothing that others are kept from
//! hangs on it.

use smithay::{
    reexports::{
        wayland_protocols::wp::content_type::v1::server::wp_content_type_v1::Type,
        wayland_server::{Resource, protocol::wl_surface::WlSurface},
    },
    wayland::{compositor::with_states, content_type::ContentTypeSurfaceCachedState},
};

use super::Kind;
use crate::{State, state::ClientState};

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
        let game = content == Some(Type::Game) || known || {
            let client = root.client();
            let data = client.as_ref().and_then(|client| client.get_data::<ClientState>());
            data.is_some_and(|data| matches!(&data.kind, Kind::App(program) if program.game))
        };
        (game, app.filter(|_| game))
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
