//! The engine's thread: takes the app's commands, keeps the output fed from the track's bytes, and tells the app what
//! it does.
//!
//! The track shown (`cur`) has its samples in the ring from frame `seg_at` on, starting at `base` seconds; the
//! position is what the output took since. A preloaded track (`next`) is decoded into the ring right after the last
//! frame of `cur` (`chained`), so it starts without a gap; when the output gets there, it becomes `cur`.

use std::sync::Arc;
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};

use super::convert::Convert;
use super::fetch::{Have, Remote};
use super::net::{Source, valid_id};
use super::output::{self, Choice, Output};
use super::wav::{self, Decoder, Format, HeaderError};
use super::{Cmd, Event, Notify, PlayState, Snapshot};

/// Seconds of samples ready before playing starts.
const START_SECS: f64 = 1.0;
/// After running dry, seconds of bytes here ahead of the decoder before playing goes on.
const REBUFFER_SECS: f64 = 3.0;
/// Bytes fetched ahead of the decoder: for the track playing, and for the next one.
const AHEAD_SECS: f64 = 20.0;
const AHEAD_MIN: u64 = 2 << 20;
const PRELOAD_SECS: f64 = 4.0;
const PRELOAD_MIN: u64 = 512 << 10;
/// Frames decoded at a time: a twentieth of a second.
const STEPS_PER_SEC: u64 = 20;
/// The output is closed after this long stopped, or paused.
const CLOSE_STOPPED: Duration = Duration::from_secs(5);
const CLOSE_PAUSED: Duration = Duration::from_secs(30);
/// A device that failed this recently is not tried again (the null sink takes its place).
const DEVICE_RETRY: Duration = Duration::from_secs(10);
const TICK_BUSY: Duration = Duration::from_millis(20);
const TICK_IDLE: Duration = Duration::from_millis(250);
/// The position is sent at most this often.
const SHOW_EVERY: Duration = Duration::from_millis(100);

/// A track and how far it is decoded.
struct Track {
    id: String,
    remote: Remote,
    /// The track shown (fetched further ahead, its state asked while it arrives) or the next one.
    current: bool,
    fmt: Option<Format>,
    dec: Option<Decoder>,
    /// Set while the track is fed into the ring (made for the output's rate and channels).
    conv: Option<Convert>,
    /// The next frame to decode.
    frame: u64,
    /// Decoded to its last frame (what the resampler held included).
    decoded: bool,
    /// The decoder waits for bytes.
    starved: bool,
    /// Samples for the ring that did not fit yet.
    pend: Vec<f32>,
    seg_at: u64,
    base: f64,
    /// The ring frame after its last one, once all are written.
    end_at: Option<u64>,
    /// Ran dry while playing: more bytes are wanted before playing goes on.
    dry: bool,
    error: Option<String>,
    buf: Vec<u8>,
    samples: Vec<f32>,
}

enum Step {
    More,
    Wait,
    Done,
}

impl Track {
    fn new(source: &Arc<dyn Source>, id: &str, current: bool) -> Self {
        let mut t = Self {
            id: id.to_owned(),
            remote: Remote::new(source.clone(), id, if current { AHEAD_MIN } else { PRELOAD_MIN }),
            current,
            fmt: None,
            dec: None,
            conv: None,
            frame: 0,
            decoded: false,
            starved: false,
            pend: Vec::new(),
            seg_at: 0,
            base: 0.0,
            end_at: None,
            dry: false,
            error: None,
            buf: Vec::new(),
            samples: Vec::new(),
        };
        t.set_current(current);
        t
    }

    fn set_current(&mut self, current: bool) {
        self.current = current;
        let (secs, min) = if current { (AHEAD_SECS, AHEAD_MIN) } else { (PRELOAD_SECS, PRELOAD_MIN) };
        let ahead = self.fmt.as_ref().map_or(min, |f| ((secs * f64::from(f.rate)) as u64 * f.block).max(min));
        self.remote.set_mode(ahead, current);
    }

    fn seconds(&self) -> f64 {
        match &self.fmt {
            Some(f) => f.seconds(),
            None => self.remote.status().info.map_or(0.0, |i| i.seconds),
        }
    }

    /// Reads the header once its bytes are here. Returns whether the format is known.
    fn read_header(&mut self) -> bool {
        if self.fmt.is_some() {
            return true;
        }
        if self.error.is_some() {
            return false;
        }
        let size = self.remote.status().size;
        for want in [4096, wav::HEADER_MAX] {
            let want = size.map_or(want, |s| want.min(s).max(1));
            let have = self.remote.take(0, want, &mut self.buf);
            if have == Have::No {
                return false;
            }
            match wav::parse(&self.buf, size) {
                Ok(f) => {
                    match Decoder::new(&f) {
                        Ok(d) => self.dec = Some(d),
                        Err(e) => {
                            self.error = Some(cannot_play(&e));
                            return false;
                        }
                    }
                    self.fmt = Some(f);
                    self.set_current(self.current);
                    return true;
                }
                Err(HeaderError::Short) if have == Have::All && want < wav::HEADER_MAX => {}
                Err(HeaderError::Short) => {
                    self.error = Some(cannot_play("the file is cut short"));
                    return false;
                }
                Err(HeaderError::Bad(m)) => {
                    self.error = Some(cannot_play(&m));
                    return false;
                }
            }
        }
        false
    }

    /// Starts feeding the ring (`rate`, `channels`) from `at` seconds, at ring frame `seg_at`.
    fn begin(&mut self, rate: u32, channels: usize, at: f64, seg_at: u64) {
        let Some(f) = &self.fmt else { return };
        let frame = ((at.max(0.0) * f64::from(f.rate)).round() as u64).min(f.frames);
        self.frame = frame;
        self.base = frame as f64 / f64::from(f.rate);
        self.seg_at = seg_at;
        self.end_at = None;
        self.decoded = false;
        self.starved = false;
        self.dry = false;
        self.pend.clear();
        self.conv = Some(Convert::new(f.rate, rate, f.channels, channels));
        self.remote.seek(f.offset(frame));
    }

    /// No longer fed into the ring.
    fn unfeed(&mut self) {
        self.conv = None;
        self.pend.clear();
        self.decoded = false;
        self.end_at = None;
    }

    /// Decodes the next frames into `pend`.
    fn step(&mut self) -> Step {
        let Track { fmt: Some(f), dec: Some(dec), conv: Some(conv), .. } = self else { return Step::Wait };
        if self.decoded {
            return Step::Done;
        }
        if self.frame >= f.frames {
            conv.finish(&mut self.pend);
            self.decoded = true;
            return Step::Done;
        }
        let n = (u64::from(f.rate) / STEPS_PER_SEC).max(1).min(f.frames - self.frame);
        let have = self.remote.take(f.offset(self.frame), n * f.block, &mut self.buf);
        if have == Have::No {
            self.starved = true;
            return Step::Wait;
        }
        let got = self.buf.len() as u64 / f.block;
        if have == Have::Last && got < n {
            // The file ends before its header said.
            f.frames = self.frame + got;
        }
        if got == 0 {
            return Step::More;
        }
        self.starved = false;
        self.samples.clear();
        if let Err(e) = dec.decode(&self.buf, self.frame, &mut self.samples) {
            self.error = Some(cannot_play(&e));
            return Step::Wait;
        }
        conv.push(&self.samples, &mut self.pend);
        self.frame += got;
        self.remote.advance(f.offset(self.frame));
        Step::More
    }

    /// Whether enough bytes are here ahead of the decoder to play on after running dry (or all of them).
    fn enough_ahead(&self) -> bool {
        let Some(f) = &self.fmt else { return false };
        let complete = self.remote.status().info.is_some_and(|i| i.complete());
        let need = (REBUFFER_SECS * f64::from(f.rate)) as u64 * f.block;
        complete || self.remote.at_end() || self.remote.ahead_of(f.offset(self.frame)) >= need
    }
}

fn cannot_play(why: &str) -> String {
    format!("This track cannot be played ({why}).")
}

/// The engine's state, on its thread.
struct Run {
    source: Arc<dyn Source>,
    choice: Choice,
    notify: Notify,
    out: Option<Output>,
    /// The rate asked when the output was opened.
    out_asked: u32,
    device_failed: Option<Instant>,
    volume: f64,
    cur: Option<Track>,
    next: Option<Track>,
    /// `next` is fed into the ring after `cur`.
    chained: bool,
    /// `cur` began by itself when the one before ended: opening it changes nothing.
    continued: bool,
    want_play: bool,
    /// The output takes samples.
    running: bool,
    /// `cur` played to its end (and nothing came after it).
    ended: bool,
    /// `cur` must start feeding again from `held_pos`.
    restart: bool,
    /// The samples in the ring are to go (a new track, a seek).
    flush: bool,
    /// A new track was opened: the output may be opened again at its rate.
    fresh: bool,
    /// The position while `cur` has no samples in the ring.
    held_pos: f64,
    has_output: bool,
    output_name: String,
    error: String,
    idle_since: Option<Instant>,
    shown: Option<Snapshot>,
    shown_at: Instant,
    last_tick: Instant,
}

/// The engine's thread: runs until the app drops its handle.
pub(super) fn run(source: Arc<dyn Source>, choice: Choice, notify: Notify, rx: Receiver<Cmd>) {
    let probe = output::probe(&choice);
    let mut e = Run {
        source,
        choice,
        notify,
        out: None,
        out_asked: 0,
        device_failed: None,
        volume: 1.0,
        cur: None,
        next: None,
        chained: false,
        continued: false,
        want_play: false,
        running: false,
        ended: false,
        restart: false,
        flush: false,
        fresh: false,
        held_pos: 0.0,
        has_output: probe.is_some(),
        output_name: probe.unwrap_or_default(),
        error: String::new(),
        idle_since: None,
        shown: None,
        shown_at: Instant::now(),
        last_tick: Instant::now(),
    };
    e.publish(true);
    loop {
        let got = if e.cur.is_none() && e.next.is_none() && e.out.is_none() {
            rx.recv().map_err(|_| RecvTimeoutError::Disconnected)
        } else {
            rx.recv_timeout(if e.busy() { TICK_BUSY } else { TICK_IDLE })
        };
        match got {
            Ok(c) => {
                e.command(c);
                while let Ok(c) = rx.try_recv() {
                    e.command(c);
                }
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return,
        }
        e.tick();
    }
}

impl Run {
    fn busy(&self) -> bool {
        self.cur.as_ref().is_some_and(|c| {
            c.error.is_none()
                && !self.ended
                && (self.want_play || c.fmt.is_none() || (self.restart && self.out.is_some()))
        })
    }

    fn command(&mut self, c: Cmd) {
        self.check_end();
        match c {
            Cmd::Open(id) => self.open(&id),
            Cmd::Play => self.play(),
            Cmd::Pause => {
                if self.cur.is_some() && !self.ended {
                    self.want_play = false;
                }
            }
            Cmd::Seek(t) => self.seek(t),
            Cmd::Stop => self.stop(),
            Cmd::Preload(id) => self.preload(&id),
            Cmd::Volume(v) => {
                if v.is_finite() {
                    self.volume = v.clamp(0.0, 1.0);
                    if let Some(o) = &self.out {
                        o.ring.set_volume(self.volume);
                    }
                }
            }
        }
    }

    fn open(&mut self, id: &str) {
        if self.continued && self.cur.as_ref().is_some_and(|c| c.id == id) {
            // It already plays (it began when the track before it ended).
            self.continued = false;
            self.want_play = true;
            return;
        }
        if !valid_id(id) {
            self.stop();
            self.fail("This is not a track.".to_owned());
            return;
        }
        self.continued = false;
        self.ended = false;
        self.error.clear();
        self.want_play = true;
        self.restart = true;
        self.flush = true;
        self.fresh = true;
        self.held_pos = 0.0;
        self.unchain();
        let keep = self.cur.take().filter(|c| c.id == id && c.error.is_none());
        let mut t = match keep {
            Some(c) => c,
            None => match self.next.take() {
                Some(n) if n.id == id && n.error.is_none() => n,
                other => {
                    self.next = other;
                    Track::new(&self.source, id, true)
                }
            },
        };
        t.unfeed();
        t.set_current(true);
        self.cur = Some(t);
    }

    fn play(&mut self) {
        if self.cur.is_none() {
            return;
        }
        if self.ended {
            self.ended = false;
            self.held_pos = 0.0;
            self.restart = true;
            self.flush = true;
        }
        self.want_play = true;
    }

    fn seek(&mut self, t: f64) {
        let Some(c) = &self.cur else { return };
        if !t.is_finite() {
            return;
        }
        let mut t = t.max(0.0);
        if c.fmt.is_some() {
            t = t.min(c.seconds());
        }
        self.held_pos = t;
        self.ended = false;
        self.restart = true;
        self.flush = true;
    }

    fn stop(&mut self) {
        self.cur = None;
        self.next = None;
        self.chained = false;
        self.continued = false;
        self.want_play = false;
        self.ended = false;
        self.restart = false;
        self.flush = false;
        self.held_pos = 0.0;
        if let Some(o) = &self.out {
            o.ring.flush();
        }
        self.set_running(false);
    }

    fn preload(&mut self, id: &str) {
        if self.next.as_ref().is_some_and(|n| n.id == id && n.error.is_none()) {
            return;
        }
        if self.chained {
            // Its first samples follow the current track's in the ring: they go.
            if let (Some(o), Some(end)) = (&self.out, self.cur.as_ref().and_then(|c| c.end_at)) {
                o.ring.truncate(end);
            }
            self.chained = false;
        }
        self.next = valid_id(id).then(|| Track::new(&self.source, id, false));
    }

    /// The next track is no longer fed after the current one.
    fn unchain(&mut self) {
        if self.chained {
            if let Some(n) = &mut self.next {
                n.unfeed();
            }
            self.chained = false;
        }
    }

    fn set_running(&mut self, run: bool) {
        self.running = run;
        if let Some(o) = &self.out {
            o.ring.set_run(run);
        }
    }

    fn fail(&mut self, msg: String) {
        self.cur = None;
        self.unchain();
        self.continued = false;
        self.want_play = false;
        self.ended = false;
        self.restart = false;
        self.flush = false;
        if let Some(o) = &self.out {
            o.ring.flush();
        }
        self.set_running(false);
        self.error = msg.clone();
        self.publish(true);
        (self.notify)(Event::Failed(msg));
    }

    /// When the output played the last frame of the current track: the next one becomes current, or playing ends.
    fn check_end(&mut self) {
        if self.restart || self.ended {
            return;
        }
        let (Some(o), Some(c)) = (&self.out, &self.cur) else { return };
        let Some(end) = c.end_at else { return };
        if o.ring.counts().0 < end {
            return;
        }
        let chained = std::mem::take(&mut self.chained);
        if chained && let Some(mut n) = self.next.take() {
            n.set_current(true);
            self.cur = Some(n);
            self.continued = true;
        } else if let Some(mut n) = self.next.take().filter(|n| n.error.is_none()) {
            // It was not ready in time: it starts as if opened.
            n.set_current(true);
            self.cur = Some(n);
            self.continued = true;
            self.restart = true;
            self.flush = true;
            self.fresh = true;
            self.held_pos = 0.0;
        } else {
            self.ended = true;
            self.want_play = false;
            self.set_running(false);
        }
        self.publish(true);
        (self.notify)(Event::Ended);
    }

    fn tick(&mut self) {
        let now = Instant::now();
        let woke_late = now.duration_since(self.last_tick) > Duration::from_secs(1);
        self.last_tick = now;

        // A device that failed or stopped asking for samples: the null sink takes its place.
        if !woke_late && self.out.as_ref().is_some_and(|o| o.failed(self.running)) {
            self.held_pos = self.position();
            self.out = None;
            self.running = false;
            self.unchain();
            self.device_failed = Some(now);
            if self.cur.is_some() && !self.ended {
                self.restart = true;
            }
        }

        self.check_end();

        // Headers, and errors.
        if let Some(c) = &mut self.cur {
            c.read_header();
            if c.error.is_none()
                && !c.decoded
                && (c.fmt.is_none() || c.starved)
                && let Some(e) = c.remote.status().error
            {
                c.error = Some(e);
            }
            if let Some(e) = c.error.clone() {
                self.fail(e);
            }
        }
        if let Some(n) = &mut self.next {
            n.read_header();
            if n.error.is_none()
                && let Some(e) = n.remote.status().error
            {
                n.error = Some(e);
            }
        }

        self.retry_device(now);
        self.ensure_output();

        if self.flush {
            self.flush = false;
            if let Some(o) = &self.out {
                o.ring.flush();
            }
            self.set_running(false);
            self.unchain();
        }
        if self.restart
            && let (Some(o), Some(c)) = (&self.out, &mut self.cur)
            && c.fmt.is_some()
        {
            let ring = &o.ring;
            c.begin(ring.rate, ring.channels, self.held_pos, ring.counts().1);
            self.restart = false;
        }

        self.feed();
        self.control();
        self.close_when_idle(now);
        self.publish(false);
    }

    /// Opens the output when samples are wanted, again at a new track's rate.
    fn ensure_output(&mut self) {
        let Some(rate) = self.cur.as_ref().and_then(|c| c.fmt.as_ref()).map(|f| f.rate) else { return };
        if self.ended {
            return;
        }
        if self.fresh {
            self.fresh = false;
            let reopen = self.out.as_ref().is_some_and(|o| match &self.choice {
                Choice::Device => !o.is_device() || self.out_asked != rate,
                Choice::Null(n) => n.rate.is_none() && o.ring.rate != rate,
            });
            if reopen {
                self.out = None;
                self.running = false;
                self.unchain();
                self.restart = true;
            }
        }
        if self.out.is_none() && self.want_play {
            let device = self.device_failed.is_none_or(|t| t.elapsed() > DEVICE_RETRY);
            let o = Output::open(&self.choice, rate, device);
            o.ring.set_volume(self.volume);
            self.has_output = o.is_device();
            self.output_name = o.name.clone();
            self.out_asked = rate;
            self.out = Some(o);
            self.running = false;
            self.unchain();
            self.restart = true;
            self.flush = false;
        }
    }

    /// While the null sink plays in place of a device that failed: the device again every `DEVICE_RETRY`, from where
    /// the track is, once it opens.
    fn retry_device(&mut self, now: Instant) {
        let Some(failed) = self.device_failed else { return };
        if now.duration_since(failed) <= DEVICE_RETRY || !self.want_play || self.ended {
            return;
        }
        if self.out.as_ref().is_none_or(Output::is_device) {
            return;
        }
        let Some(rate) = self.cur.as_ref().and_then(|c| c.fmt.as_ref()).map(|f| f.rate) else { return };
        let Some(o) = Output::device(&self.choice, rate) else {
            self.device_failed = Some(now);
            return;
        };
        self.held_pos = self.position();
        o.ring.set_volume(self.volume);
        self.has_output = true;
        self.output_name = o.name.clone();
        self.out_asked = rate;
        self.out = Some(o);
        self.running = false;
        self.unchain();
        self.restart = true;
        self.flush = false;
        self.device_failed = None;
    }

    /// Decodes into the ring while it has room.
    fn feed(&mut self) {
        if self.restart {
            return;
        }
        let Some(o) = &self.out else { return };
        let ring = o.ring.clone();
        loop {
            let t = if self.chained { self.next.as_mut() } else { self.cur.as_mut() };
            let Some(t) = t.filter(|t| t.conv.is_some() && t.error.is_none()) else { break };
            if !t.pend.is_empty() {
                let n = ring.write(&t.pend);
                t.pend.drain(..n * ring.channels);
                if !t.pend.is_empty() {
                    break;
                }
                continue;
            }
            if t.decoded {
                if self.chained {
                    break;
                }
                if t.end_at.is_none() {
                    t.end_at = Some(ring.counts().1);
                }
                // The next track follows, once its header is read.
                let end = t.end_at.unwrap_or_default();
                let Some(n) = self.next.as_mut().filter(|n| n.error.is_none()) else { break };
                if !n.read_header() {
                    break;
                }
                n.begin(ring.rate, ring.channels, 0.0, end);
                self.chained = true;
                continue;
            }
            if ring.space() == 0 {
                break;
            }
            match t.step() {
                Step::More | Step::Done => {}
                Step::Wait => break,
            }
        }
    }

    /// Starts and stops the output taking samples: playing once enough are ready, buffering when they run out.
    fn control(&mut self) {
        let Some(o) = &self.out else {
            self.running = false;
            return;
        };
        let ring = o.ring.clone();
        let go = self.want_play
            && !self.ended
            && !self.restart
            && self.cur.as_ref().is_some_and(|c| c.conv.is_some() && c.error.is_none());
        if !go {
            if self.running {
                self.set_running(false);
            }
            return;
        }
        let feeding = if self.chained { self.next.as_mut() } else { self.cur.as_mut() };
        let Some(t) = feeding else { return };
        let all_in = t.decoded && t.pend.is_empty();
        let queued = ring.queued();
        if self.running {
            if queued == 0 && !all_in {
                t.dry = true;
                self.set_running(false);
            }
        } else {
            let start = (START_SECS * f64::from(ring.rate)) as usize;
            if all_in || (queued >= start.min(ring.capacity() * 9 / 10) && (!t.dry || t.enough_ahead())) {
                t.dry = false;
                self.set_running(true);
            }
        }
    }

    /// Closes the output a while after playing stopped (paused: after longer).
    fn close_when_idle(&mut self, now: Instant) {
        let idle = self.cur.is_none() || self.ended || !self.want_play;
        if !idle {
            self.idle_since = None;
            return;
        }
        let since = *self.idle_since.get_or_insert(now);
        let paused = self.cur.is_some() && !self.ended;
        let limit = if paused { CLOSE_PAUSED } else { CLOSE_STOPPED };
        if self.out.is_some() && now.duration_since(since) >= limit {
            self.held_pos = self.position();
            self.out = None;
            self.running = false;
            self.unchain();
            if paused {
                self.restart = true;
            }
        }
    }

    fn position(&self) -> f64 {
        let Some(c) = &self.cur else { return 0.0 };
        if self.ended {
            return 0.0;
        }
        let (Some(o), Some(f)) = (&self.out, &c.fmt) else { return self.held_pos };
        if self.restart || c.conv.is_none() {
            return self.held_pos;
        }
        let consumed = o.ring.counts().0;
        (c.base + consumed.saturating_sub(c.seg_at) as f64 / f64::from(o.ring.rate)).min(f.seconds())
    }

    fn snapshot(&self) -> Snapshot {
        let state = match &self.cur {
            None => PlayState::Stopped,
            Some(_) if self.ended => PlayState::Stopped,
            Some(_) if !self.want_play => PlayState::Paused,
            Some(_) if self.running => PlayState::Playing,
            Some(_) => PlayState::Buffering,
        };
        let (duration, buffered) = match &self.cur {
            Some(c) => (c.seconds(), c.remote.status().info.map_or(0.0, |i| i.fraction())),
            None => (0.0, 0.0),
        };
        Snapshot {
            state,
            position: self.position(),
            duration,
            buffered,
            has_output: self.has_output,
            output_name: self.output_name.clone(),
            error: self.error.clone(),
        }
    }

    /// Sends the state when it changed (the position alone: at most every `SHOW_EVERY`).
    fn publish(&mut self, force: bool) {
        let s = self.snapshot();
        let Some(last) = &self.shown else {
            self.send(s);
            return;
        };
        if *last == s {
            return;
        }
        let only_moved = Snapshot { position: s.position, buffered: s.buffered, ..last.clone() } == s;
        if only_moved && !force && self.shown_at.elapsed() < SHOW_EVERY {
            return;
        }
        self.send(s);
    }

    fn send(&mut self, s: Snapshot) {
        self.shown = Some(s.clone());
        self.shown_at = Instant::now();
        (self.notify)(Event::Changed(s));
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod hunt_qt {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicU8, Ordering};

    use crate::audio::PlayState;
    use crate::audio::output::NullOpts;
    use crate::audio::testing::{Harness, MemSource, id, noise_wav};

    /// A device that fails while a track plays is not tried again until the next track (or a pause of 30 s): the rest
    /// of the track goes to the null sink, silent, even once a device is there again (headphones plugged back, or
    /// the system's default device now the speakers).
    #[test]
    fn hunt_qt_device_back_mid_track_is_used_again() {
        let src = MemSource::new();
        src.add_held(&id('a'), noise_wav(44_100, 60.0, 7));
        let gone = Arc::new(AtomicU8::new(0));
        // About real time: DEVICE_RETRY is wall-clock (60 s of track: about 30 s here).
        let opts = NullOpts { speed: 2.0, fake_device: Some(gone.clone()), ..Default::default() };
        let mut h = Harness::start_with(src, opts);
        h.engine.open(&id('a'));
        h.until(5.0, |s, _| s.state == PlayState::Playing && s.position > 0.5 && s.has_output);
        gone.store(1, Ordering::Relaxed);
        h.until(5.0, |s, _| !s.has_output);
        // A device is there again.
        gone.store(0, Ordering::Relaxed);
        // Well past DEVICE_RETRY (10 s), the track still playing.
        h.until(20.0, |s, _| s.has_output);
        assert_eq!(h.last.state, PlayState::Playing);
    }
}
