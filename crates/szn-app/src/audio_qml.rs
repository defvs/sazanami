//! `Audio`, the QML singleton of the player engine: properties QML binds to, calls that go to the engine's thread,
//! and the engine's news coming back to the GUI thread.

#[cxx_qt::bridge]
pub mod qobject {
    unsafe extern "C++" {
        include!("cxx-qt-lib/qstring.h");
        type QString = cxx_qt_lib::QString;
    }

    extern "RustQt" {
        #[qobject]
        #[qml_element]
        #[qml_singleton]
        /// `stopped`, `buffering`, `playing` or `paused`.
        #[qproperty(QString, state, READ, NOTIFY)]
        /// Seconds into the track.
        #[qproperty(f64, position, READ, NOTIFY)]
        /// The track's length in seconds (0 when unknown).
        #[qproperty(f64, duration, READ, NOTIFY)]
        /// The part of the track the node has ready, 0 to 1.
        #[qproperty(f64, buffered, READ, NOTIFY)]
        /// 0 to 1, the slider's position (the gain is its cube).
        #[qproperty(f64, volume)]
        /// False when no audio device plays: the track then goes to a null sink at real time.
        #[qproperty(bool, has_output, cxx_name = "hasOutput", READ, NOTIFY)]
        /// The audio device's name (empty without one).
        #[qproperty(QString, output_name, cxx_name = "outputName", READ, NOTIFY)]
        /// Why the last track stopped playing, empty when it did not fail.
        #[qproperty(QString, error, READ, NOTIFY)]
        type Audio = super::AudioRust;

        /// Stops what plays and plays this track (`pcm_id`, hex) from the start, buffering first when needed.
        #[qinvokable]
        fn open(self: Pin<&mut Audio>, pcm_id: &QString);

        /// Plays on (after `pause`, or from the start after the end).
        #[qinvokable]
        fn play(self: Pin<&mut Audio>);

        #[qinvokable]
        fn pause(self: Pin<&mut Audio>);

        /// Moves to `seconds` into the track.
        #[qinvokable]
        fn seek(self: Pin<&mut Audio>, seconds: f64);

        /// Stops and forgets the track.
        #[qinvokable]
        fn stop(self: Pin<&mut Audio>);

        /// The next track: fetched ahead, and played right after the current one without a gap (`""`: none).
        #[qinvokable]
        fn preload(self: Pin<&mut Audio>, pcm_id: &QString);

        /// The track played to its end.
        #[qsignal]
        fn ended(self: Pin<&mut Audio>);

        /// The track could not be played; `error` holds the same message.
        #[qsignal]
        fn failed(self: Pin<&mut Audio>, message: QString);
    }

    impl cxx_qt::Threading for Audio {}
    impl cxx_qt::Initialize for Audio {}
}

use std::pin::Pin;

use cxx_qt::{CxxQtType, Threading};
use cxx_qt_lib::QString;

use crate::audio::{Engine, Event, Snapshot};

/// The Rust side of `Audio`.
pub struct AudioRust {
    state: QString,
    position: f64,
    duration: f64,
    buffered: f64,
    volume: f64,
    has_output: bool,
    output_name: QString,
    error: QString,
    engine: Option<Engine>,
}

impl Default for AudioRust {
    fn default() -> Self {
        Self {
            state: QString::from("stopped"),
            position: 0.0,
            duration: 0.0,
            buffered: 0.0,
            volume: 1.0,
            has_output: false,
            output_name: QString::default(),
            error: QString::default(),
            engine: None,
        }
    }
}

impl qobject::Audio {
    fn engine(&self) -> Option<&Engine> {
        self.rust().engine.as_ref()
    }

    fn open(self: Pin<&mut Self>, pcm_id: &QString) {
        if let Some(e) = self.engine() {
            e.open(&pcm_id.to_string());
        }
    }

    fn play(self: Pin<&mut Self>) {
        if let Some(e) = self.engine() {
            e.play();
        }
    }

    fn pause(self: Pin<&mut Self>) {
        if let Some(e) = self.engine() {
            e.pause();
        }
    }

    fn seek(self: Pin<&mut Self>, seconds: f64) {
        if let Some(e) = self.engine() {
            e.seek(seconds);
        }
    }

    fn stop(self: Pin<&mut Self>) {
        if let Some(e) = self.engine() {
            e.stop();
        }
    }

    fn preload(self: Pin<&mut Self>, pcm_id: &QString) {
        if let Some(e) = self.engine() {
            e.preload(&pcm_id.to_string());
        }
    }

    /// Takes in what the engine reports.
    fn apply(mut self: Pin<&mut Self>, ev: Event) {
        match ev {
            Event::Changed(s) => self.show(&s),
            Event::Ended => self.ended(),
            Event::Failed(m) => {
                self.as_mut().set_text(Text::Error, &m);
                self.failed(QString::from(&m));
            }
        }
    }

    fn show(mut self: Pin<&mut Self>, s: &Snapshot) {
        self.as_mut().set_text(Text::State, s.state.name());
        self.as_mut().set_real(Real::Position, s.position);
        self.as_mut().set_real(Real::Duration, s.duration);
        self.as_mut().set_real(Real::Buffered, s.buffered);
        if self.rust().has_output != s.has_output {
            self.as_mut().rust_mut().has_output = s.has_output;
            self.as_mut().has_output_changed();
        }
        self.as_mut().set_text(Text::OutputName, &s.output_name);
        self.as_mut().set_text(Text::Error, &s.error);
    }

    fn set_real(mut self: Pin<&mut Self>, which: Real, v: f64) {
        let mut r = self.as_mut().rust_mut();
        let slot = match which {
            Real::Position => &mut r.position,
            Real::Duration => &mut r.duration,
            Real::Buffered => &mut r.buffered,
        };
        if *slot == v {
            return;
        }
        *slot = v;
        match which {
            Real::Position => self.position_changed(),
            Real::Duration => self.duration_changed(),
            Real::Buffered => self.buffered_changed(),
        }
    }

    fn set_text(mut self: Pin<&mut Self>, which: Text, v: &str) {
        let mut r = self.as_mut().rust_mut();
        let slot = match which {
            Text::State => &mut r.state,
            Text::OutputName => &mut r.output_name,
            Text::Error => &mut r.error,
        };
        if slot.to_string() == v {
            return;
        }
        *slot = QString::from(v);
        match which {
            Text::State => self.state_changed(),
            Text::OutputName => self.output_name_changed(),
            Text::Error => self.error_changed(),
        }
    }
}

#[derive(Clone, Copy)]
enum Real {
    Position,
    Duration,
    Buffered,
}

#[derive(Clone, Copy)]
enum Text {
    State,
    OutputName,
    Error,
}

impl cxx_qt::Initialize for qobject::Audio {
    fn initialize(mut self: Pin<&mut Self>) {
        let thread = self.qt_thread();
        let engine = Engine::start(
            crate::audio::net::source(),
            crate::audio::output::choice(),
            Box::new(move |ev| {
                let _ = thread.queue(move |a| a.apply(ev));
            }),
        );
        engine.set_volume(*self.volume());
        self.as_mut().rust_mut().engine = Some(engine);
        self.as_mut()
            .on_volume_changed(|a| {
                let v = *a.volume();
                if let Some(e) = a.engine() {
                    e.set_volume(v);
                }
            })
            .release();
    }
}
