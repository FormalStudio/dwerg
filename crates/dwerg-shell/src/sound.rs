//! The sound devices in use, for every part of the shell that shows or changes them.

use std::time::Instant;

use dwerg_services::audio::{self, Audio, Command, Device, Event, Playing, Way, Wish};
use dwerg_ui::gpui::{App, AppContext, Context, Entity};

type Send = Box<dyn Fn(Command, &mut Context<Sound>)>;

/// How loud the speakers and the microphone are.
pub struct Sound {
    known: audio::Sound,
    send: Send,
}

impl Sound {
    /// Follows PipeWire, for as long as the shell runs.
    pub fn start(cx: &mut App) -> Entity<Self> {
        let audio = Audio::default();
        let sends = audio.clone();
        let sound = cx.new(|_| Self::new(move |command, _| sends.send(command)));
        let Some(socket) = audio::socket(|name| std::env::var_os(name)) else {
            tracing::warn!("no sound: the session has no XDG_RUNTIME_DIR");
            return sound;
        };
        sound.update(cx, |_, cx| {
            cx.spawn(async move |sound, cx| {
                let hear = |event| {
                    sound.update(cx, |sound, cx| sound.hear(event, cx)).ok();
                };
                let Err(error) = audio.follow(&socket, hear).await;
                tracing::error!("no sound: {error}");
            })
            .detach();
        });
        sound
    }

    /// Without any device until it hears of one. `send` is given what is to be done.
    pub fn new(send: impl Fn(Command, &mut Context<Self>) + 'static) -> Self {
        Self { known: audio::Sound::default(), send: Box::new(send) }
    }

    /// Takes in what is told of the devices.
    pub fn hear(&mut self, event: Event, cx: &mut Context<Self>) {
        self.known.hear(event);
        cx.notify();
    }

    /// The device in use, or nothing when there is none.
    pub fn device(&self, way: Way) -> Option<Device> {
        self.known.device(way, Instant::now())
    }

    /// All that is known of it, for what needs more than the devices in use.
    pub fn known(&self) -> &audio::Sound {
        &self.known
    }

    /// Changes the device in use, and says what it is from now on.
    pub fn change(&mut self, way: Way, wish: Wish, most: f64, cx: &mut Context<Self>) -> Option<Device> {
        let (device, commands) = self.known.change(way, wish, most, Instant::now())?;
        commands.into_iter().for_each(|command| (self.send)(command, cx));
        cx.notify();
        Some(device)
    }

    /// The apps whose sound is played, each with how loud it is.
    pub fn playing(&self) -> Vec<Playing> {
        self.known.playing(Instant::now())
    }

    /// Changes how loud one of them is.
    pub fn change_app(&mut self, app: u32, wish: Wish, cx: &mut Context<Self>) {
        let commands = self.known.change_app(app, wish, Instant::now());
        commands.into_iter().for_each(|command| (self.send)(command, cx));
        cx.notify();
    }

    /// Has the sound go to this device, or come from it.
    pub fn use_device(&mut self, way: Way, device: u32, cx: &mut Context<Self>) {
        if let Some(command) = self.known.use_device(way, device) {
            (self.send)(command, cx);
        }
    }
}
