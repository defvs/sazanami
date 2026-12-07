//! The player engine: plays a track the node serves as WAV (`/api/play`), fetched on worker threads, decoded with
//! symphonia and sent to the audio device through cpal, or to a null sink at real time when there is none.

mod convert;
mod engine;
mod fetch;
#[cfg(test)]
mod http_tests;
pub mod net;
pub mod output;
mod ring;
#[cfg(test)]
pub mod testing;
mod wav;

use std::sync::Arc;
use std::sync::mpsc::{Sender, channel};

/// What the engine is doing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlayState {
    Stopped,
    Buffering,
    Playing,
    Paused,
}

impl PlayState {
    /// The name QML sees.
    pub fn name(self) -> &'static str {
        match self {
            PlayState::Stopped => "stopped",
            PlayState::Buffering => "buffering",
            PlayState::Playing => "playing",
            PlayState::Paused => "paused",
        }
    }
}

/// The engine's state as QML shows it.
#[derive(Clone, Debug, PartialEq)]
pub struct Snapshot {
    pub state: PlayState,
    pub position: f64,
    pub duration: f64,
    pub buffered: f64,
    pub has_output: bool,
    pub output_name: String,
    pub error: String,
}

/// News from the engine.
#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    Changed(Snapshot),
    Ended,
    Failed(String),
}

/// Where the engine's news go.
pub type Notify = Box<dyn Fn(Event) + Send + 'static>;

enum Cmd {
    Open(String),
    Play,
    Pause,
    Seek(f64),
    Stop,
    Preload(String),
    Volume(f64),
}

/// The engine: a handle to its thread.
pub struct Engine {
    tx: Sender<Cmd>,
}

impl Engine {
    /// Starts the engine's thread: tracks come from `source`, samples go to `output`, news go to `notify`.
    pub fn start(source: Arc<dyn net::Source>, output: output::Choice, notify: Notify) -> Self {
        let (tx, rx) = channel::<Cmd>();
        let _ =
            std::thread::Builder::new().name("szn-audio".into()).spawn(move || engine::run(source, output, notify, rx));
        Self { tx }
    }

    fn send(&self, c: Cmd) {
        let _ = self.tx.send(c);
    }

    pub fn open(&self, pcm_id: &str) {
        self.send(Cmd::Open(pcm_id.to_owned()));
    }

    pub fn play(&self) {
        self.send(Cmd::Play);
    }

    pub fn pause(&self) {
        self.send(Cmd::Pause);
    }

    pub fn seek(&self, seconds: f64) {
        self.send(Cmd::Seek(seconds));
    }

    pub fn stop(&self) {
        self.send(Cmd::Stop);
    }

    pub fn preload(&self, pcm_id: &str) {
        self.send(Cmd::Preload(pcm_id.to_owned()));
    }

    pub fn set_volume(&self, v: f64) {
        self.send(Cmd::Volume(v));
    }
}
