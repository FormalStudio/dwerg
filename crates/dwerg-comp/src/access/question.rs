//! What an app may do only after the user has said yes: the question, which the shell shows, and the answer.

use std::{collections::VecDeque, time::Duration};

use dwerg_anim::Time;
use dwerg_protocol::server::dwerg_desktop_v1::{Answer, DwergDesktopV1, Question as Wire};
use dwerg_settings::Action;
use smithay::reexports::wayland_server::{Client, Resource, backend::ClientId, protocol::wl_surface::WlSurface};

use super::{Grants, Kind, Program, app_of, sandboxed_as};
use crate::{State, state::ClientState};

/// How often the user is asked for one program in [`A_WHILE`] without saying yes. One that says another id each time or
/// connects anew could fill the screen with questions otherwise.
const MOST_ASKED: usize = 3;
/// The same for what an app may see. The user begins that in the app, and can think better of it a few times.
const MOST_SHARES_ASKED: usize = 10;
const A_WHILE: Duration = Duration::from_secs(600);

/// What is asked.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum About {
    /// To have all keys, those of the desktop too.
    Shortcuts,
    /// To draw over others, and to see which game runs.
    Overlays,
    /// To see what the user chooses, for a share of this number.
    Share(u32),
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
    client: ClientId,
    /// What it is asked for, when that is not the whole app.
    surface: Option<WlSurface>,
}

/// What the user said.
enum Said {
    Yes,
    No,
    /// Nothing yet, but not in this run of the app, whose clients these are.
    Closed(Vec<ClientId>),
}

/// The questions, and what was answered in this session.
#[derive(Default)]
pub(crate) struct Questions {
    last: u32,
    /// The first one is open.
    all: VecDeque<Question>,
    /// The settings come before these.
    answers: Vec<(About, Who, Said)>,
    /// The programs that asked in the last while and have no yes, each as often as it did.
    asked: Vec<(Program, Time)>,
    /// Who was not asked about last, since that was too often.
    refused: Option<Who>,
    /// The connections of apps in a sandbox.
    sandboxed: Vec<(String, ClientId)>,
}

impl State {
    /// Whether the user lets the app of a surface do this. One who has not said gets the question.
    pub(crate) fn is_allowed(&mut self, about: About, surface: &WlSurface) -> bool {
        let Some((who, client)) = self.who(surface).zip(surface.client()) else { return false };
        // It records a shortcut while it has them, which the user has just asked it to.
        let kind = client.get_data::<ClientState>().map(|data| &data.kind);
        if about == About::Shortcuts && matches!(kind, Some(Kind::App(program)) if program.is_settings()) {
            return true;
        }
        self.said(about, &who).unwrap_or_else(|| {
            self.ask_about(about, who, &client, Some(surface));
            false
        })
    }

    /// Whether the user has let the app of a surface do this. Nobody is asked.
    pub(crate) fn has_yes(&self, about: About, surface: &WlSurface) -> bool {
        self.who(surface).is_some_and(|who| self.said(about, &who) == Some(true))
    }

    /// Asks whether a sandboxed app may have the globals for overlays, unless the user has said so already. Any other
    /// app has them.
    pub(crate) fn ask_about_overlays(&mut self, client: &Client) {
        let Some(who) = sandboxed_as(client).filter(|id| !id.is_empty()).map(Who::Vouched) else { return };
        if self.said(About::Overlays, &who).is_none() {
            self.ask_about(About::Overlays, who, client, None);
        }
    }

    /// What the user has said of this, in the settings or to a question.
    fn said(&self, about: About, who: &Who) -> Option<bool> {
        let set = who.id().and_then(|id| self.settings.apps.get(id)).and_then(|app| match about {
            About::Shortcuts => app.all_keys,
            About::Overlays => app.overlays,
            About::Share(_) => None,
        });
        let mut answers = self.access.questions.answers.iter();
        let answer = answers.find(|(of, by, _)| (*of, by) == (about, who)).map(|(.., said)| said);
        set.or_else(|| match answer? {
            Said::Yes => Some(true),
            Said::No => Some(false),
            Said::Closed(run) => run.iter().any(|client| self.is_connected(client)).then_some(false),
        })
    }

    fn is_connected(&self, client: &ClientId) -> bool {
        self.display.backend_handle().get_client_data(client.clone()).is_ok()
    }

    fn ask_about(&mut self, about: About, who: Who, client: &Client, surface: Option<&WlSurface>) {
        let Some(program) = client.get_data::<ClientState>().and_then(|data| data.kind.program()).cloned() else {
            return;
        };
        if self.access.questions.all.iter().any(|one| (one.about, &one.who) == (about, &who)) {
            return;
        }
        self.put_question(
            Question { serial: 0, about, who, program, client: client.id(), surface: surface.cloned() },
            MOST_ASKED,
        );
    }

    /// Asks what an app may be shown. False when it has asked too often. Its portal asks for all of them, so an app counts
    /// by its id and those without one count together.
    pub(crate) fn ask_about_share(&mut self, number: u32, app_id: String, client: &Client) -> bool {
        let program = Program { unit: Some(format!("portal:{app_id}")), ..Program::default() };
        let who = if app_id.is_empty() { Who::Client(client.id()) } else { Who::Vouched(app_id) };
        let (about, client) = (About::Share(number), client.id());
        self.put_question(Question { serial: 0, about, who, program, client, surface: None }, MOST_SHARES_ASKED)
    }

    /// Asks this when it is its turn, unless its program has been asked about so often without a yes.
    fn put_question(&mut self, question: Question, most: usize) -> bool {
        let now = self.now();
        let Questions { all, asked, refused, .. } = &mut self.access.questions;
        let Question { about, who, program, .. } = &question;
        asked.retain(|(_, at)| now - *at < A_WHILE);
        if asked.iter().filter(|(of, _)| of == program).count() >= most {
            if refused.as_ref() != Some(who) {
                tracing::warn!(?about, ?who, ?program, "the user is not asked, since this program has asked too often");
                *refused = Some(who.clone());
            }
            return false;
        }
        asked.push((program.clone(), now));
        all.push_back(question);
        self.ask_next();
        true
    }

    /// The share that the open question is about, when it has this serial.
    pub(crate) fn question_of_share(&self, serial: u32) -> Option<u32> {
        let open = self.access.questions.all.front().filter(|first| first.serial == serial && serial != 0)?;
        if let About::Share(number) = open.about { Some(number) } else { None }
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

    /// Asks the first one there can be a question about now, if none is open.
    fn ask_next(&mut self) {
        let layout = self.desktop.layout();
        let Questions { last, all, .. } = &mut self.access.questions;
        if all.is_empty() || all.iter().any(|one| one.serial != 0) {
            return;
        }
        // An app may ask for overlays at any moment, also in the middle of a game.
        let plays = layout.used().any(|window| window.state.fullscreen && layout.is_over_panel(window.id));
        let next = all.iter().position(|one| one.about != About::Overlays || !plays);
        if let Some(mut next) = next.and_then(|at| all.remove(at)) {
            *last += 1;
            next.serial = *last;
            all.push_front(next);
            self.shell_desktops().for_each(|to| self.send_question(to));
        }
    }

    /// The open question, for a shell that hears of it now. None in the lock, which asks again when it ends.
    pub(crate) fn send_question(&self, to: &DwergDesktopV1) {
        if self.is_locked() {
            return;
        }
        let open = self.access.questions.all.front().filter(|first| first.serial != 0);
        if let Some(Question { serial, about, who, .. }) = open {
            let about = match about {
                About::Share(number) => return self.send_share_question(to, *serial, *number),
                About::Shortcuts => Wire::Shortcuts,
                About::Overlays => Wire::Overlays,
            };
            let id = who.id().cloned().unwrap_or_default();
            let vouched = matches!(who, Who::Vouched(_));
            let back = self.settings.keys.shortcuts(Action::RestoreShortcuts);
            to.question(*serial, about, id, vouched.into(), back.first().map(ToString::to_string).unwrap_or_default());
        }
    }

    fn withdraw(&mut self, at: usize) {
        if let Some(gone) = self.access.questions.all.remove(at).filter(|gone| gone.serial != 0) {
            self.shell_desktops().for_each(|to| to.question_gone(gone.serial));
            self.ask_next();
        }
    }

    /// Withdraws what was asked for something that is gone, and asks what had to wait. Once for each turn of the event
    /// loop.
    pub(crate) fn look_at_questions(&mut self) {
        let clients = self.display.backend_handle();
        let is_gone = |state: &Self, one: &Question| match (one.about, &one.surface) {
            (About::Share(number), _) => !state.has_share(number),
            (_, Some(surface)) => !surface.is_alive(),
            _ => clients.get_client_data(one.client.clone()).is_err(),
        };
        while let Some(at) = self.access.questions.all.iter().position(|one| is_gone(self, one)) {
            self.withdraw(at);
        }
        self.ask_next();
    }

    /// The user has answered.
    pub(crate) fn answered(&mut self, serial: u32, answer: Answer) {
        let all = &mut self.access.questions.all;
        let Some(Question { about, who, program, client, .. }) =
            all.pop_front_if(|first| first.serial == serial && serial != 0)
        else {
            return;
        };
        let asked = &mut self.access.questions.asked;
        if answer == Answer::Allow
            && let Some(at) = asked.iter().position(|(of, _)| *of == program)
        {
            asked.remove(at);
        }
        if let About::Share(number) = about {
            self.share_answered(number, answer);
            return self.ask_next();
        }
        let mut answers = std::mem::take(&mut self.access.questions.answers);
        answers.retain(|(_, who, _)| if let Who::Client(id) = who { self.is_connected(id) } else { true });
        // There is one before only of a question that was closed.
        let before = answers.extract_if(.., |(of, by, _)| (*of, &*by) == (about, &who)).count();
        let said = match answer {
            Answer::Allow => Said::Yes,
            Answer::Closed if before == 0 => Said::Closed(self.run_of(client)),
            _ => Said::No,
        };
        answers.push((about, who, said));
        self.access.questions.answers = answers;
        self.grant();
        self.ask_next();
    }

    /// A client has connected.
    pub(crate) fn remember_client(&mut self, client: ClientId, kind: &Kind) {
        let mut all = std::mem::take(&mut self.access.questions.sandboxed);
        all.retain(|(_, client)| self.is_connected(client));
        all.extend(app_of(kind).filter(|id| !id.is_empty()).map(|id| (id, client)));
        self.access.questions.sandboxed = all;
    }

    /// The clients that end with the app of this one. Of those in a sandbox all are known.
    fn run_of(&self, client: ClientId) -> Vec<ClientId> {
        let all = &self.access.questions.sandboxed;
        let Some((app, _)) = all.iter().find(|(_, own)| *own == client) else { return vec![client] };
        all.iter().filter(|(of, _)| of == app).map(|(_, client)| client.clone()).collect()
    }

    /// Lets clients have what the settings and the answers say.
    pub(crate) fn grant(&mut self) {
        let answers = self.access.questions.answers.iter();
        let asked = answers.filter_map(|(_, who, _)| if let Who::Vouched(id) = who { Some(id) } else { None });
        let mut overlays: Vec<_> = self.settings.apps.keys().chain(asked).cloned().collect();
        overlays.retain(|id| self.said(About::Overlays, &Who::Vouched(id.clone())) == Some(true));
        let programs = self.settings.privacy.allowed_programs.clone();
        let at_lock = self.settings.privacy.allowed_at_lock.clone();
        let saw_lock = self.captures_of_lock();
        self.access.set_grants(&self.display, Grants { programs, at_lock, overlays });
        self.end_captures_of_lock(saw_lock);
    }
}
