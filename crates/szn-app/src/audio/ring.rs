//! The samples between the engine and the output: the engine writes them ahead, the output's callback takes them at
//! the device's pace. The engine counts frames taken to know the position; the callback fades in and out (pause,
//! seek, volume) so nothing clicks.

use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard};
use std::time::Instant;

/// A fade from silence to full gain (or back) takes this long.
const FADE_SECS: f32 = 0.005;

struct Inner {
    buf: Vec<f32>,
    head: usize,
    len: usize,
    /// Frames taken by the output since the ring was made.
    consumed: u64,
    /// Frames written since the ring was made.
    written: u64,
    /// The output may take samples (playing); when false it fades out and then takes none.
    run: bool,
    /// The frame where samples written after a flush start: the callback fades them in.
    restart_at: u64,
}

/// Samples at the output's rate and channels.
pub struct Ring {
    pub rate: u32,
    pub channels: usize,
    inner: Mutex<Inner>,
    /// The gain, as f32 bits.
    gain: AtomicU32,
    /// The consumer allowed to take samples (an output replaced by another stops taking).
    active: AtomicU64,
    /// When a consumer last ran, in ms since `born` (to find a device that stopped calling).
    last_fill: AtomicU64,
    born: Instant,
}

impl Ring {
    /// A ring holding `seconds` of samples.
    pub fn new(rate: u32, channels: usize, seconds: f64) -> Self {
        let frames = (f64::from(rate) * seconds).ceil() as usize;
        Self {
            rate,
            channels,
            inner: Mutex::new(Inner {
                buf: vec![0.0; frames.max(1) * channels],
                head: 0,
                len: 0,
                consumed: 0,
                written: 0,
                run: false,
                restart_at: 0,
            }),
            gain: AtomicU32::new(1f32.to_bits()),
            active: AtomicU64::new(0),
            last_fill: AtomicU64::new(0),
            born: Instant::now(),
        }
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Frames it holds at most.
    pub fn capacity(&self) -> usize {
        self.lock().buf.len() / self.channels
    }

    /// Frames that fit.
    pub fn space(&self) -> usize {
        let i = self.lock();
        (i.buf.len() - i.len) / self.channels
    }

    /// Frames written and not taken yet.
    pub fn queued(&self) -> usize {
        self.lock().len / self.channels
    }

    /// Appends whole frames (as many as fit; returns the frames written).
    pub fn write(&self, samples: &[f32]) -> usize {
        let mut i = self.lock();
        let cap = i.buf.len();
        let n = (samples.len() / self.channels).min((cap - i.len) / self.channels) * self.channels;
        let tail = (i.head + i.len) % cap;
        let first = n.min(cap - tail);
        i.buf[tail..tail + first].copy_from_slice(&samples[..first]);
        i.buf[..n - first].copy_from_slice(&samples[first..n]);
        i.len += n;
        i.written += (n / self.channels) as u64;
        n / self.channels
    }

    /// Throws away the samples not taken yet (while playing, all but a short fade out); the next ones fade in.
    pub fn flush(&self) {
        let ch = self.channels;
        let mut i = self.lock();
        let keep = if i.run { (i.len / ch).min((FADE_SECS * self.rate as f32).ceil() as usize) } else { 0 };
        let cap = i.buf.len();
        for f in 0..keep {
            let g = 1.0 - (f + 1) as f32 / keep as f32;
            for c in 0..ch {
                let at = (i.head + f * ch + c) % cap;
                i.buf[at] *= g;
            }
        }
        i.len = keep * ch;
        i.written = i.consumed + keep as u64;
        i.restart_at = i.written;
    }

    /// Drops the frames written after frame `at` (when not taken yet). Returns whether it could.
    pub fn truncate(&self, at: u64) -> bool {
        let mut i = self.lock();
        if at < i.consumed || at > i.written {
            return false;
        }
        let drop = (i.written - at) as usize * self.channels;
        i.len -= drop;
        i.written = at;
        true
    }

    /// Frames taken and written so far.
    pub fn counts(&self) -> (u64, u64) {
        let i = self.lock();
        (i.consumed, i.written)
    }

    pub fn set_run(&self, run: bool) {
        self.lock().run = run;
    }

    /// The gain from the volume slider's position (its cube: about 60 dB from 1 to 0.001).
    pub fn set_volume(&self, v: f64) {
        let v = v.clamp(0.0, 1.0) as f32;
        self.gain.store((v * v * v).to_bits(), Ordering::Relaxed);
    }

    /// Milliseconds since a consumer last ran.
    pub fn since_fill_ms(&self) -> u64 {
        let now = self.born.elapsed().as_millis() as u64;
        now.saturating_sub(self.last_fill.load(Ordering::Relaxed))
    }

    /// A consumer for a new output: the ones made before stop taking samples.
    pub fn consumer(self: &std::sync::Arc<Self>) -> Consumer {
        let id = self.active.fetch_add(1, Ordering::AcqRel) + 1;
        self.last_fill.store(self.born.elapsed().as_millis() as u64, Ordering::Relaxed);
        Consumer { ring: self.clone(), id, gain: 0.0 }
    }
}

/// What an output's callback holds.
pub struct Consumer {
    ring: std::sync::Arc<Ring>,
    id: u64,
    gain: f32,
}

impl Consumer {
    /// Fills `out` (interleaved, the ring's channels) with the next samples, or silence.
    pub fn fill(&mut self, out: &mut [f32]) {
        let r = &*self.ring;
        r.last_fill.store(r.born.elapsed().as_millis() as u64, Ordering::Relaxed);
        let ch = r.channels;
        let frames = out.len() / ch;
        if r.active.load(Ordering::Acquire) != self.id {
            out.fill(0.0);
            return;
        }
        let volume = f32::from_bits(r.gain.load(Ordering::Relaxed));
        let step = 1.0 / (FADE_SECS * r.rate as f32);
        let (run, took, fresh) = {
            let mut i = r.lock();
            let want = if i.run {
                frames
            } else {
                // Only what the fade out takes.
                ((self.gain / step).ceil() as usize).min(frames)
            };
            let take = want.min(i.len / ch);
            let n = take * ch;
            let cap = i.buf.len();
            let first = n.min(cap - i.head);
            out[..first].copy_from_slice(&i.buf[i.head..i.head + first]);
            out[first..n].copy_from_slice(&i.buf[..n - first]);
            i.head = (i.head + n) % cap;
            i.len -= n;
            let start = i.consumed;
            i.consumed += take as u64;
            let fresh = (i.restart_at >= start && i.restart_at < i.consumed).then(|| (i.restart_at - start) as usize);
            (i.run, take, fresh)
        };
        let target = if run { volume } else { 0.0 };
        for (k, f) in out[..took * ch].chunks_exact_mut(ch).enumerate() {
            if fresh == Some(k) {
                self.gain = 0.0;
            }
            if self.gain < target {
                self.gain = (self.gain + step).min(target);
            } else if self.gain > target {
                self.gain = (self.gain - step).max(target);
            }
            for s in f {
                *s *= self.gain;
            }
        }
        out[took * ch..].fill(0.0);
        if took < frames {
            // Silence in between: what follows fades in.
            self.gain = 0.0;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    #[test]
    fn takes_in_order_and_counts() {
        let r = Arc::new(Ring::new(1000, 2, 0.01));
        assert_eq!(r.space(), 10);
        let frames: Vec<f32> = (0..30).map(|i| i as f32).collect();
        assert_eq!(r.write(&frames), 10);
        let mut c = r.consumer();
        let mut out = vec![0f32; 8];
        r.set_run(true);
        c.fill(&mut out);
        assert_eq!(r.counts(), (4, 10));
        // Faded in over 5 frames (5 ms at 1000 Hz).
        assert_eq!(out[0], 0.0 * 0.2);
        assert!((out[7] - 7.0 * 0.8).abs() < 1e-5, "{out:?}");
        assert_eq!(r.write(&frames[20..]), 4);
        // More than it holds: the rest is silence.
        let mut out = vec![0f32; 24];
        c.fill(&mut out);
        assert_eq!(&out[..4], &[8.0, 9.0, 10.0, 11.0]);
        assert_eq!(&out[16..20], &[24.0, 25.0, 26.0, 27.0]);
        assert_eq!(&out[20..], &[0.0; 4]);
        assert_eq!(r.counts(), (14, 14));
    }

    #[test]
    fn pauses_with_a_fade_and_flushes() {
        let r = Arc::new(Ring::new(1000, 1, 1.0));
        r.write(&[1.0; 100]);
        let mut c = r.consumer();
        r.set_run(true);
        let mut out = vec![0f32; 10];
        c.fill(&mut out);
        assert_eq!(out[9], 1.0);
        r.set_run(false);
        c.fill(&mut out);
        // Five frames fade out, then silence; only those are taken.
        assert_eq!(r.counts().0, 15);
        assert!(out[0] > 0.0 && out[4].abs() < 1e-6 && out[9] == 0.0, "{out:?}");
        c.fill(&mut out);
        assert_eq!(r.counts().0, 15);
        // Paused: all is thrown away.
        r.flush();
        assert_eq!(r.queued(), 0);
        assert_eq!(r.counts(), (15, 15));
        // A consumer that was replaced takes nothing.
        let mut c2 = r.consumer();
        r.write(&[0.5; 10]);
        r.set_run(true);
        c.fill(&mut out);
        assert_eq!(r.queued(), 10);
        c2.fill(&mut out);
        assert_eq!(r.queued(), 0);
        assert!(r.truncate(25));
        assert!(!r.truncate(20));
    }

    #[test]
    fn a_flush_while_playing_fades_out_then_in() {
        let r = Arc::new(Ring::new(1000, 1, 1.0));
        r.write(&[1.0; 100]);
        let mut c = r.consumer();
        r.set_run(true);
        let mut out = vec![0f32; 10];
        c.fill(&mut out);
        r.flush();
        // Five frames kept, faded out.
        assert_eq!(r.counts(), (10, 15));
        r.write(&[1.0; 50]);
        c.fill(&mut out);
        let want = [0.8, 0.6, 0.4, 0.2, 0.0, 0.2, 0.4, 0.6, 0.8, 1.0];
        for (a, b) in out.iter().zip(want) {
            assert!((a - b).abs() < 1e-5, "{out:?}");
        }
    }

    #[test]
    fn volume_is_the_cube_of_the_slider() {
        let r = Arc::new(Ring::new(100, 1, 1.0));
        r.set_volume(0.5);
        r.write(&[1.0; 50]);
        r.set_run(true);
        let mut c = r.consumer();
        let mut out = vec![0f32; 50];
        c.fill(&mut out);
        assert!((out[49] - 0.125).abs() < 1e-6);
    }
}
