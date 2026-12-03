//! A track's bytes, fetched ahead of the reader on a thread of its own: a window of the WAV file kept in memory
//! from a little behind where the decoder reads to some seconds ahead of it. The decoder never waits on the network:
//! it takes what is there and comes back later.

use std::collections::VecDeque;
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use super::net::{Fail, Range, Source, TrackState};

/// The first request (the header and the first seconds, quickly).
const FIRST: u64 = 256 << 10;
/// Later requests.
const CHUNK: u64 = 1 << 20;
/// Bytes kept behind the reader, for short seeks back.
const BEHIND: u64 = 1 << 20;
/// How often the track's state is asked while it arrives.
const STATE_EVERY: Duration = Duration::from_secs(1);
/// How long a track the node does not know yet may take to appear (a preview just asked for).
const GRACE: Duration = Duration::from_secs(10);
/// How long the node may stay unreachable before the track fails.
const GIVE_UP: Duration = Duration::from_secs(20);
/// A preview the node has not been asked for in two minutes is removed: a track not fully here is read this often.
const KEEPALIVE: Duration = Duration::from_secs(60);

/// What the decoder gets.
#[derive(Debug, PartialEq, Eq)]
pub enum Have {
    /// All the bytes asked for.
    All,
    /// The bytes up to the end of the file (fewer than asked).
    Last,
    /// Not there yet.
    No,
}

struct Window {
    /// Cached bytes, contiguous: `chunks[0]` starts at `start`, the last one ends at `end`.
    chunks: VecDeque<Vec<u8>>,
    start: u64,
    end: u64,
    /// Where the decoder reads next.
    want: u64,
    /// Bytes to keep ahead of `want`.
    ahead: u64,
    /// The file's size, once known.
    size: Option<u64>,
    /// `end` is the end of the file.
    eof: bool,
    /// Bumped when the window moves; answers to older requests are dropped.
    epoch: u64,
    /// The node's last word on the track.
    info: Option<TrackState>,
    /// Ask the state again while the track arrives (for `buffered`).
    poll: bool,
    error: Option<String>,
    quit: bool,
    /// When a request was last made (the keepalive).
    asked: Instant,
}

struct Shared {
    w: Mutex<Window>,
    cv: Condvar,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, Window> {
        self.w.lock().unwrap_or_else(|e| e.into_inner())
    }
}

/// A track being fetched. Dropping it stops the fetching (after the request in flight, if any).
pub struct Remote {
    s: Arc<Shared>,
}

/// What the engine sees of a track's fetching.
#[derive(Clone, Debug, Default)]
pub struct Status {
    pub info: Option<TrackState>,
    pub error: Option<String>,
    pub size: Option<u64>,
}

impl Remote {
    /// Starts fetching `id` from its start, keeping `ahead` bytes ahead of the reader.
    pub fn new(source: Arc<dyn Source>, id: &str, ahead: u64) -> Self {
        let s = Arc::new(Shared {
            w: Mutex::new(Window {
                chunks: VecDeque::new(),
                start: 0,
                end: 0,
                want: 0,
                ahead,
                size: None,
                eof: false,
                epoch: 0,
                info: None,
                poll: false,
                error: None,
                quit: false,
                asked: Instant::now(),
            }),
            cv: Condvar::new(),
        });
        let (s2, id2) = (s.clone(), id.to_owned());
        let _ = std::thread::Builder::new().name("szn-audio-fetch".into()).spawn(move || run(source, &id2, &s2));
        Self { s }
    }

    /// Copies `[offset, offset + len)` into `out` (cleared first) when it is here.
    pub fn take(&self, offset: u64, len: u64, out: &mut Vec<u8>) -> Have {
        out.clear();
        let mut w = self.s.lock();
        if offset < w.start || offset > w.end {
            self.jump(&mut w, offset);
            return Have::No;
        }
        let stop = offset + len;
        let have = if stop <= w.end {
            Have::All
        } else if w.eof {
            Have::Last
        } else {
            if w.want != offset {
                w.want = offset;
                self.s.cv.notify_all();
            }
            return Have::No;
        };
        let stop = stop.min(w.end);
        let mut at = w.start;
        for c in &w.chunks {
            let c_end = at + c.len() as u64;
            if c_end > offset && at < stop {
                let from = offset.max(at) - at;
                let to = stop.min(c_end) - at;
                out.extend_from_slice(&c[from as usize..to as usize]);
            }
            at = c_end;
            if at >= stop {
                break;
            }
        }
        have
    }

    /// The decoder has read up to `offset`: bytes well behind it can go, and fetching goes on ahead of it.
    pub fn advance(&self, offset: u64) {
        let mut w = self.s.lock();
        if offset < w.start || offset > w.end {
            self.jump(&mut w, offset);
            return;
        }
        w.want = offset;
        while let Some(first) = w.chunks.front() {
            let len = first.len() as u64;
            if w.start + len + BEHIND > offset || w.chunks.len() == 1 {
                break;
            }
            w.start += len;
            w.chunks.pop_front();
        }
        self.s.cv.notify_all();
    }

    /// The reader moves to `offset` (kept when it is in the window, else fetched from there).
    pub fn seek(&self, offset: u64) {
        let mut w = self.s.lock();
        if offset < w.start || offset > w.end {
            self.jump(&mut w, offset);
        } else {
            w.want = offset;
            self.s.cv.notify_all();
        }
    }

    fn jump(&self, w: &mut Window, offset: u64) {
        w.chunks.clear();
        w.start = offset;
        w.end = offset;
        w.want = offset;
        w.eof = w.size.is_some_and(|s| offset >= s);
        w.epoch += 1;
        self.s.cv.notify_all();
    }

    /// How far ahead to fetch, and whether to keep asking the track's state (the track shown) or not (preloaded).
    pub fn set_mode(&self, ahead: u64, poll: bool) {
        let mut w = self.s.lock();
        w.ahead = ahead;
        w.poll = poll;
        self.s.cv.notify_all();
    }

    pub fn status(&self) -> Status {
        let w = self.s.lock();
        Status { info: w.info.clone(), error: w.error.clone(), size: w.size }
    }

    /// Bytes here from the reader's position on.
    pub fn ahead_of(&self, offset: u64) -> u64 {
        let w = self.s.lock();
        if offset < w.start { 0 } else { w.end.saturating_sub(offset) }
    }

    /// Whether the end of the file is in the window.
    pub fn at_end(&self) -> bool {
        self.s.lock().eof
    }
}

impl Drop for Remote {
    fn drop(&mut self) {
        self.s.lock().quit = true;
        self.s.cv.notify_all();
    }
}

enum Job {
    State,
    Range { epoch: u64, offset: u64, len: u64 },
    Keepalive,
}

/// The fetching thread.
fn run(source: Arc<dyn Source>, id: &str, s: &Shared) {
    let born = Instant::now();
    let mut state_at: Option<Instant> = None;
    let mut retry_at = Instant::now();
    let mut unreachable_since: Option<Instant> = None;
    let mut failures = 0u32;
    loop {
        let job = {
            let mut w = s.lock();
            loop {
                if w.quit {
                    return;
                }
                let now = Instant::now();
                let complete = w.info.as_ref().is_some_and(TrackState::complete);
                let arriving = !complete && w.error.is_none();
                // A preview, even complete, is removed when not read for a while; a held track is not.
                let previewed = !w.info.as_ref().is_some_and(|i| i.held || i.state == "held") && w.error.is_none();
                let state_due = match state_at {
                    None => true,
                    Some(t) => w.poll && arriving && now >= t + STATE_EVERY,
                };
                if state_due && now >= retry_at {
                    break Job::State;
                }
                if w.error.is_none() && !w.eof && w.end < w.want + w.ahead && now >= retry_at {
                    let first = w.end == 0;
                    let mut len = if first { FIRST } else { CHUNK };
                    if let Some(size) = w.size {
                        len = len.min(size.saturating_sub(w.end)).max(1);
                    }
                    break Job::Range { epoch: w.epoch, offset: w.end, len };
                }
                if previewed && now >= w.asked + KEEPALIVE {
                    break Job::Keepalive;
                }
                // Sleep until something is due or the reader moves.
                let mut until = w.asked + KEEPALIVE;
                if let Some(t) = state_at
                    && w.poll
                    && arriving
                {
                    until = until.min(t + STATE_EVERY);
                }
                if retry_at > now {
                    until = until.min(retry_at);
                }
                let wait = until.saturating_duration_since(now).max(Duration::from_millis(5));
                w = s.cv.wait_timeout(w, wait).unwrap_or_else(|e| e.into_inner()).0;
            }
        };
        match job {
            Job::State => {
                let r = source.state(id);
                state_at = Some(Instant::now());
                let mut w = s.lock();
                w.asked = Instant::now();
                match r {
                    Ok(info) => {
                        unreachable_since = None;
                        failures = 0;
                        if info.size > 0 {
                            w.size = Some(info.size);
                            if w.end >= info.size {
                                w.eof = true;
                            }
                        }
                        match info.state.as_str() {
                            "failed" => {
                                let e =
                                    if info.error.is_empty() { "The track could not be fetched." } else { &info.error };
                                w.error = Some(e.to_owned());
                            }
                            "none" if born.elapsed() > GRACE && w.end == w.start => {
                                w.error = Some("The node does not have this track.".to_owned());
                            }
                            _ => {}
                        }
                        w.info = Some(info);
                    }
                    Err(f) => note_failure(&mut w, &f, born, &mut unreachable_since, &mut failures, &mut retry_at),
                }
            }
            Job::Keepalive => {
                let _ = source.range(id, 0, 1);
                s.lock().asked = Instant::now();
            }
            Job::Range { epoch, offset, len } => {
                let t0 = Instant::now();
                let r = source.range(id, offset, len);
                let mut w = s.lock();
                w.asked = Instant::now();
                if w.epoch != epoch || w.end != offset {
                    continue;
                }
                match r {
                    Ok(Range::Bytes(b)) => {
                        unreachable_since = None;
                        failures = 0;
                        let got = b.len() as u64;
                        w.end += got;
                        w.chunks.push_back(b);
                        if w.size.is_some_and(|sz| w.end >= sz) {
                            w.eof = true;
                        }
                        // Bytes arriving in dribs: do not ask again at once for each new one.
                        if got < len && !w.eof {
                            retry_at = Instant::now() + Duration::from_millis(100);
                        }
                    }
                    Ok(Range::NotYet) => {
                        unreachable_since = None;
                        // The node waits before answering 204; one that does not is not asked again at once.
                        if t0.elapsed() < Duration::from_millis(500) {
                            retry_at = Instant::now() + Duration::from_millis(500);
                        }
                    }
                    Ok(Range::End) => {
                        w.eof = true;
                        if w.size.is_none_or(|sz| sz > w.end) {
                            w.size = Some(w.end);
                        }
                    }
                    Err(f) => note_failure(&mut w, &f, born, &mut unreachable_since, &mut failures, &mut retry_at),
                }
                s.cv.notify_all();
            }
        }
    }
}

fn note_failure(
    w: &mut Window,
    f: &Fail,
    born: Instant,
    since: &mut Option<Instant>,
    failures: &mut u32,
    retry_at: &mut Instant,
) {
    match f {
        Fail::Unreachable(_) => {
            let first = *since.get_or_insert_with(Instant::now);
            *failures += 1;
            if first.elapsed() > GIVE_UP {
                w.error = Some("The node does not answer.".to_owned());
            }
            let backoff = Duration::from_millis(250 << (*failures).min(4));
            *retry_at = Instant::now() + backoff;
        }
        Fail::Refused(404, _) if born.elapsed() <= GRACE => {
            *retry_at = Instant::now() + Duration::from_millis(500);
        }
        Fail::Refused(_, m) => w.error = Some(m.clone()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::testing::MemSource;

    fn wait_for(mut f: impl FnMut() -> bool) {
        let end = Instant::now() + Duration::from_secs(10);
        while !f() {
            assert!(Instant::now() < end, "timed out");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn fetches_ahead_and_drops_behind() {
        let data: Vec<u8> = (0..5_000_000u32).map(|i| (i % 251) as u8).collect();
        let src = MemSource::new();
        src.add_held("a", data.clone());
        let r = Remote::new(src.clone(), "a", 2 << 20);
        let mut out = Vec::new();
        wait_for(|| r.take(0, 1000, &mut out) == Have::All);
        assert_eq!(out, data[..1000]);
        // Ahead of the reader by about 2 MiB, not the whole file.
        wait_for(|| r.ahead_of(0) >= 2 << 20);
        assert!(r.ahead_of(0) < 4 << 20);
        r.advance(3_000_000);
        wait_for(|| r.take(3_000_000, 70_000, &mut out) == Have::All);
        assert_eq!(out, data[3_000_000..3_070_000]);
        // The end: the last bytes, fewer than asked.
        r.seek(4_999_000);
        wait_for(|| r.take(4_999_000, 5000, &mut out) == Have::Last);
        assert_eq!(out, data[4_999_000..]);
        assert!(r.at_end());
    }

    #[test]
    fn waits_for_bytes_that_arrive_slowly() {
        let data: Vec<u8> = (0..400_000u32).map(|i| (i % 7) as u8).collect();
        let src = MemSource::new();
        src.add_arriving("b", data.clone(), 2_000_000.0, 0);
        let r = Remote::new(src.clone(), "b", 1 << 20);
        r.set_mode(1 << 20, true);
        let mut out = Vec::new();
        wait_for(|| r.take(390_000, 10_000, &mut out) != Have::No);
        assert_eq!(out, data[390_000..]);
        wait_for(|| r.status().info.is_some_and(|i| i.complete()));
    }

    #[test]
    fn a_failed_track_reports_its_error() {
        let src = MemSource::new();
        src.add_failed("c", "no peer has it");
        let r = Remote::new(src.clone(), "c", 1 << 20);
        wait_for(|| r.status().error.is_some());
        assert_eq!(r.status().error.as_deref(), Some("no peer has it"));
    }
}
