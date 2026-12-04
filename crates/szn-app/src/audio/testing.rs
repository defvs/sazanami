//! For tests: tracks in memory, served as `/api/play` serves them (held: all at once; arriving at a set pace, what
//! has not arrived waited for a moment and then "not yet"; failed), WAV files to play, and an engine playing into a
//! null sink that keeps what it took.

use std::collections::HashMap;
use std::sync::mpsc::{Receiver, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use super::net::{Fail, Range, Source, TrackState};
use super::output::{Choice, NullOpts};
use super::wav;
use super::{Engine, Event, PlayState, Snapshot};

enum Kind {
    Held,
    Arriving { bytes_per_sec: f64, from: Instant },
    Failed(String),
}

struct Entry {
    data: Arc<Vec<u8>>,
    kind: Kind,
    not_yet: u64,
}

pub struct MemSource {
    tracks: Mutex<HashMap<String, Entry>>,
    /// How long a range request waits for bytes not arrived yet (the node: 5 s).
    pub wait: Duration,
}

impl MemSource {
    pub fn new() -> Arc<Self> {
        Arc::new(Self { tracks: Mutex::new(HashMap::new()), wait: Duration::from_millis(200) })
    }

    fn add(&self, id: &str, data: Vec<u8>, kind: Kind) {
        let e = Entry { data: Arc::new(data), kind, not_yet: 0 };
        self.tracks.lock().unwrap().insert(id.to_owned(), e);
    }

    pub fn add_held(&self, id: &str, data: Vec<u8>) {
        self.add(id, data, Kind::Held);
    }

    /// Bytes arrive at `bytes_per_sec`, starting `delay_ms` from now.
    pub fn add_arriving(&self, id: &str, data: Vec<u8>, bytes_per_sec: f64, delay_ms: u64) {
        let from = Instant::now() + Duration::from_millis(delay_ms);
        self.add(id, data, Kind::Arriving { bytes_per_sec, from });
    }

    pub fn add_failed(&self, id: &str, msg: &str) {
        self.add(id, Vec::new(), Kind::Failed(msg.to_owned()));
    }

    /// How many range requests found nothing arrived yet.
    pub fn not_yet(&self, id: &str) -> u64 {
        self.tracks.lock().unwrap().get(id).map_or(0, |e| e.not_yet)
    }

    fn ready(e: &Entry) -> u64 {
        let size = e.data.len() as u64;
        match &e.kind {
            Kind::Held => size,
            Kind::Arriving { bytes_per_sec, from } => {
                let secs = Instant::now().saturating_duration_since(*from).as_secs_f64();
                ((secs * bytes_per_sec) as u64).min(size)
            }
            Kind::Failed(_) => 0,
        }
    }
}

impl Source for MemSource {
    fn state(&self, pcm_id: &str) -> Result<TrackState, Fail> {
        let t = self.tracks.lock().unwrap();
        let Some(e) = t.get(pcm_id) else {
            return Ok(TrackState { state: "none".into(), ..Default::default() });
        };
        let size = e.data.len() as u64;
        let ready = Self::ready(e);
        let seconds = 0.0;
        Ok(match &e.kind {
            Kind::Held => TrackState { held: true, size, ready, seconds, state: "held".into(), error: String::new() },
            Kind::Arriving { .. } => TrackState {
                held: false,
                size,
                ready,
                seconds,
                state: if ready == 0 { "waiting" } else { "arriving" }.into(),
                error: String::new(),
            },
            Kind::Failed(m) => TrackState { state: "failed".into(), error: m.clone(), ..Default::default() },
        })
    }

    fn range(&self, pcm_id: &str, offset: u64, len: u64) -> Result<Range, Fail> {
        let give_up = Instant::now() + self.wait;
        loop {
            {
                let mut t = self.tracks.lock().unwrap();
                let Some(e) = t.get_mut(pcm_id) else { return Err(Fail::Refused(404, "Unknown track.".into())) };
                if let Kind::Failed(m) = &e.kind {
                    return Err(Fail::Refused(500, m.clone()));
                }
                let size = e.data.len() as u64;
                if offset >= size {
                    return Ok(Range::End);
                }
                let ready = Self::ready(e);
                if ready > offset {
                    let end = (offset + len).min(ready);
                    return Ok(Range::Bytes(e.data[offset as usize..end as usize].to_vec()));
                }
                if Instant::now() >= give_up {
                    e.not_yet += 1;
                    return Ok(Range::NotYet);
                }
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}

pub fn id(c: char) -> String {
    std::iter::repeat_n(c, 64).collect()
}

/// A WAV file of stereo 16-bit samples that never repeat in a way a test could mistake.
pub fn noise_wav(rate: u32, secs: f64, seed: i32) -> Vec<u8> {
    let n = (f64::from(rate) * secs) as i32 * 2;
    let samples: Vec<i32> = (0..n).map(|i| ((i.wrapping_mul(7919) + seed * 31) % 20_000) - 10_000).collect();
    wav::write(rate, 16, 2, &samples)
}

/// A WAV file of a tone.
pub fn tone_wav(rate: u32, bits: u16, channels: u16, secs: f64, freq: f64, amp: f64) -> Vec<u8> {
    let frames = (f64::from(rate) * secs) as usize;
    let max = f64::from((1i32 << (bits - 1)) - 1);
    let mut samples = Vec::with_capacity(frames * usize::from(channels));
    for i in 0..frames {
        let v = (amp * (2.0 * std::f64::consts::PI * freq * i as f64 / f64::from(rate)).sin() * max).round() as i32;
        for _ in 0..channels {
            samples.push(v);
        }
    }
    wav::write(rate, bits, channels, &samples)
}

/// The samples of a WAV file, as the decoder gives them.
pub fn decoded(file: &[u8]) -> Vec<f32> {
    let f = wav::parse(file, Some(file.len() as u64)).unwrap();
    let mut d = wav::Decoder::new(&f).unwrap();
    let mut out = Vec::new();
    d.decode(&file[f.data_start as usize..], 0, &mut out).unwrap();
    out
}

pub struct Harness {
    pub engine: Engine,
    rx: Receiver<Event>,
    pub last: Snapshot,
    pub events: Vec<Event>,
    pub record: Arc<Mutex<Vec<f32>>>,
}

impl Harness {
    pub fn start(source: Arc<dyn Source>, speed: f64, rate: Option<u32>) -> Self {
        Self::start_with(source, NullOpts { speed, rate, ..Default::default() })
    }

    /// Plays into a null sink set up as `opts` says (what it takes kept).
    pub fn start_with(source: Arc<dyn Source>, mut opts: NullOpts) -> Self {
        let record = Arc::new(Mutex::new(Vec::new()));
        opts.record = Some(record.clone());
        let (tx, rx) = channel();
        let choice = Choice::Null(opts);
        let engine = Engine::start(
            source,
            choice,
            Box::new(move |e| {
                let _ = tx.send(e);
            }),
        );
        let last = Snapshot {
            state: PlayState::Stopped,
            position: 0.0,
            duration: 0.0,
            buffered: 0.0,
            has_output: true,
            output_name: "?".into(),
            error: String::new(),
        };
        Self { engine, rx, last, events: Vec::new(), record }
    }

    /// Takes the engine's news until `f` holds.
    pub fn until(&mut self, secs: f64, mut f: impl FnMut(&Snapshot, &[Event]) -> bool) {
        let end = Instant::now() + Duration::from_secs_f64(secs);
        loop {
            if f(&self.last, &self.events) {
                return;
            }
            let left = end.saturating_duration_since(Instant::now());
            assert!(!left.is_zero(), "timed out: {:?}; states {:?}", self.last, self.states());
            if let Ok(e) = self.rx.recv_timeout(left.min(Duration::from_millis(20))) {
                if let Event::Changed(s) = &e {
                    self.last = s.clone();
                }
                self.events.push(e);
            }
        }
    }

    /// Takes the news for a while.
    pub fn wait(&mut self, secs: f64) {
        let end = Instant::now() + Duration::from_secs_f64(secs);
        self.until(secs + 1.0, |_, _| Instant::now() >= end);
    }

    /// The states shown, in order, each once in a row.
    pub fn states(&self) -> Vec<PlayState> {
        let mut v: Vec<PlayState> = Vec::new();
        for e in &self.events {
            if let Event::Changed(s) = e
                && v.last() != Some(&s.state)
            {
                v.push(s.state);
            }
        }
        v
    }

    /// The samples the null sink took, from the first that is not silent.
    pub fn played(&self) -> Vec<f32> {
        let r = self.record.lock().unwrap();
        let first = r.iter().position(|s| *s != 0.0).unwrap_or(r.len()) & !1;
        let last = r.iter().rposition(|s| *s != 0.0).map_or(0, |i| (i | 1) + 1);
        r[first..last.max(first)].to_vec()
    }

    /// The samples played, without the silences of buffering.
    pub fn played_without_gaps(&self) -> Vec<f32> {
        let p = self.played();
        let mut out = Vec::with_capacity(p.len());
        let mut zeros = 0;
        for f in p.as_chunks::<2>().0 {
            if *f == [0.0, 0.0] {
                zeros += 1;
                continue;
            }
            if zeros > 0 && zeros < 4 {
                out.extend(std::iter::repeat_n(0.0, zeros * 2));
            }
            zeros = 0;
            out.extend_from_slice(f);
        }
        out
    }
}

pub fn ended(n: usize) -> impl FnMut(&Snapshot, &[Event]) -> bool {
    move |_, ev| ev.iter().filter(|e| matches!(e, Event::Ended)).count() >= n
}

/// Checks `got` is `want` (after the first 5 ms, which fade in), sample for sample.
pub fn same_samples(got: &[f32], want: &[f32], rate: u32) {
    let skip = (rate as usize / 200 + 2) * 2;
    assert!(got.len() >= want.len() - 4, "{} samples played of {}", got.len(), want.len());
    for i in skip..want.len() {
        assert!(got[i] == want[i], "sample {i}: {} vs {}", got[i], want[i]);
    }
}
