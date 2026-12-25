//! What an app may do only after the user has said yes: the question, which the shell shows, and the answer.

use std::{collections::VecDeque, time::Duration};

use dwerg_anim::Time;
use dwerg_protocol::server::dwerg_desktop_v1::{DwergDesktopV1, Question as Wire};
use dwerg_settings::Action;
use smithay::reexports::wayland_server::{Resource, backend::ClientId, protocol::wl_surface::WlSurface};

use super::{Kind, Program};
use crate::{State, state::ClientState};

/// How often the user is asked for one program in [`A_WHILE`] without an answer. One that says another id each time or
/// connects anew could fill the screen with questions otherwise.
const MOST_ASKED: usize = 3;
const A_WHILE: Duration = Duration::from_secs(600);

/// What is asked.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum About {
    /// To have all keys, those of the desktop too.
    Shortcuts,
}

/// Who asks: an app by its id, or the client of one that says none. Any program can call itself what it likes, so an answer
/// for a name that a sandbox vouches for is none for a program that says the same.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Who {
    App(String),
    Vouched(String),
    Client(ClientId),
}

impl Who {
    fn id(&self) -> Option<&String> {
        match self {
            Self::App(id) | Self::Vouched(id) => Some(id),
            Self::Client(_) => None,
        }
    }
}

struct Question {
    /// 0 until it is asked.
    serial: u32,
    about: About,
    who: Who,
    program: Program,
    surface: WlSurface,
}

/// The questions, and what was answered in this session.
#[derive(Default)]
pub(crate) struct Questions {
    last: u32,
    /// The first one is open.
    all: VecDeque<Question>,
    /// The settings come before these.
    answers: Vec<(About, Who, bool)>,
    /// The programs that asked in the last while and have no answer, each as often as it did.
    asked: Vec<(Program, Time)>,
    /// Who was not asked about last, since that was too often.
    refused: Option<Who>,
}

impl State {
    /// Whether the user lets the app of a surface do this. One who has not said gets the question.
    pub(crate) fn is_allowed(&mut self, about: About, surface: &WlSurface) -> bool {
        let Some(who) = self.who(surface) else { return false };
        let set = who.id().and_then(|id| self.settings.apps.get(id)).and_then(|app| match about {
            About::Shortcuts => app.all_keys,
        });
        let now = self.now();
        let Questions { all, answers, asked, refused, .. } = &mut self.access.questions;
        let said = answers.iter().find(|(of, by, _)| (*of, by) == (about, &who)).map(|(.., yes)| *yes);
        if let Some(yes) = set.or(said) {
            return yes;
        }
        if all.iter().any(|one| (one.about, &one.who) == (about, &who)) {
            return false;
        }
        let client = surface.client();
        let data = client.as_ref().and_then(|client| client.get_data::<ClientState>());
        let Some(program) = data.and_then(|data| data.kind.program()) else { return false };
        asked.retain(|(_, at)| now - *at < A_WHILE);
        if asked.iter().filter(|(of, _)| of == program).count() < MOST_ASKED {
            asked.push((program.clone(), now));
            all.push_back(Question { serial: 0, about, who, program: program.clone(), surface: surface.clone() });
            self.ask_next();
        } else if refused.as_ref() != Some(&who) {
            tracing::warn!(?about, ?who, ?program, "the user is not asked, since this program has asked too often");
            *refused = Some(who);
        }
        false
    }

    /// Nothing for what no app is.
    pub(crate) fn who(&self, surface: &WlSurface) -> Option<Who> {
        let client = surface.client()?;
        let who = match &client.get_data::<ClientState>()?.kind {
            Kind::Sandboxed { app_id, .. } => Who::Vouched(app_id.clone().unwrap_or_default()),
            Kind::App(_) => Who::App(self.xdg.info(self.xdg.window(&self.base_of(surface))?).app_id),
            Kind::Shell | Kind::Lock => return None,
        };
        Some(if who.id().is_some_and(String::is_empty) { Who::Client(client.id()) } else { who })
    }

    /// Asks the first one, if there is one and nothing is asked already.
    fn ask_next(&mut self) {
        let Questions { last, all, .. } = &mut self.access.questions;
        if let Some(first) = all.front_mut().filter(|first| first.serial == 0) {
            *last += 1;
            first.serial = *last;
            self.shell_desktops().for_each(|to| self.send_question(to));
        }
    }

    /// The open question, for a shell that hears of it now. None in the lock, which asks again when it ends.
    pub(crate) fn send_question(&self, to: &DwergDesktopV1) {
        if self.is_locked() {
            return;
        }
        if let Some(Question { serial, about, who, .. }) = self.access.questions.all.front() {
            let about = match about {
                About::Shortcuts => Wire::Shortcuts,
            };
            let id = who.id().cloned().unwrap_or_default();
            let vouched = matches!(who, Who::Vouched(_));
            let back = self.settings.keys.shortcuts(Action::RestoreShortcuts);
            to.question(*serial, about, id, vouched.into(), back.first().map(ToString::to_string).unwrap_or_default());
        }
    }

    fn withdraw(&mut self, about: About, surface: &WlSurface) {
        let all = &mut self.access.questions.all;
        let Some(at) = all.iter().position(|one| one.about == about && one.surface == *surface) else { return };
        if let Some(gone) = all.remove(at).filter(|gone| gone.serial != 0) {
            self.shell_desktops().for_each(|to| to.question_gone(gone.serial));
            self.ask_next();
        }
    }

    /// The surface that asked is gone.
    pub(crate) fn withdraw_for_the_dead(&mut self) {
        while let Some(gone) = self.access.questions.all.iter().find(|one| !one.surface.is_alive()) {
            let (about, surface) = (gone.about, gone.surface.clone());
            self.withdraw(about, &surface);
        }
    }

    /// The user has answered.
    pub(crate) fn answered(&mut self, serial: u32, yes: bool) {
        let all = &mut self.access.questions.all;
        let Some(Question { about, who, program, .. }) =
            all.pop_front_if(|first| first.serial == serial && serial != 0)
        else {
            return;
        };
        let clients = self.display.backend_handle();
        let is_there =
            |who: &Who| if let Who::Client(id) = who { clients.get_client_data(id.clone()).is_ok() } else { true };
        let Questions { answers, asked, .. } = &mut self.access.questions;
        if let Some(at) = asked.iter().position(|(of, _)| *of == program) {
            asked.remove(at);
        }
        answers.retain(|(_, who, _)| is_there(who));
        answers.push((about, who, yes));
        self.ask_next();
    }
}
