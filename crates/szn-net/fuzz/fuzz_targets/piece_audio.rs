//! The `PieceAudio` receiver (§9 steps 3–4 and the check against the outboard), after the FLAC decoder.
//!
//! Mode 0: any track shape a record may give, any piece, `first_frame` and samples: `cut` never panics.
//! Mode 1: a real track; the samples are taken from its `S` around piece k with fuzzed bounds and corrupted bytes.
//! A piece that `cut` accepts verifies against the outboard exactly when no byte of the piece was corrupted.

#![no_main]

use std::sync::OnceLock;

use libfuzzer_sys::fuzz_target;
use szn_model::{PcmFormat, PcmId, TrackShape};
use szn_net::{outboard, pieces};

struct Track {
    shape: TrackShape,
    s: Vec<u8>,
    ob: Vec<u8>,
}

fn track() -> &'static Track {
    static T: OnceLock<Track> = OnceLock::new();
    T.get_or_init(|| {
        let format = PcmFormat::CD;
        let frames = 300_000u64;
        let mut s = pieces::s_header(&format).to_vec();
        let mut x = 0x9E37_79B9_7F4A_7C15u64;
        while s.len() < (16 + frames * 4) as usize {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            s.push(x as u8);
        }
        let (root, ob) = outboard::create(&s);
        Track { shape: TrackShape { pcm_id: PcmId(root), format, frames }, s, ob }
    })
}

fn u32_at(d: &[u8], i: usize) -> u32 {
    d.get(i..i + 4).map_or(0, |b| u32::from_le_bytes(b.try_into().unwrap()))
}

fn u64_at(d: &[u8], i: usize) -> u64 {
    d.get(i..i + 8).map_or(0, |b| u64::from_le_bytes(b.try_into().unwrap()))
}

fuzz_target!(|data: &[u8]| {
    let Some((&mode, d)) = data.split_first() else { return };
    if mode % 2 == 0 {
        if d.len() < 24 {
            return;
        }
        let format =
            PcmFormat { rate: u32_at(d, 0), bits: [0, 8, 16, 24, 32][d[4] as usize % 5], channels: (d[5] % 4) as u16 };
        let shape = TrackShape { pcm_id: PcmId([0; 32]), format, frames: u64_at(d, 6) >> (d[14] % 64) };
        if pieces::check_shape(&shape).is_err() {
            return;
        }
        let k = u32_at(d, 15) % 64;
        let first_frame = u64_at(d, 19) >> (d[23] % 64);
        let _ = pieces::cut(&shape, k, first_frame, &d[24.min(d.len())..]);
        return;
    }
    let t = track();
    if d.len() < 10 {
        return;
    }
    let k = d[0] as u32 % 3;
    let fs = t.shape.format.frame_size();
    let Some(p) = pieces::TrackPiece::new(&t.shape, k) else {
        assert!(pieces::cut(&t.shape, k, 0, &[]).is_err());
        return;
    };
    let before = u32_at(d, 1) as u64 % 70_000;
    let after = u32_at(d, 5) as u64 % 70_000;
    let first = p.f0.saturating_sub(before);
    let end = (p.f1 + after).min(t.shape.frames);
    let mut samples = t.s[(16 + first * fs) as usize..(16 + end * fs) as usize].to_vec();
    if d[9] & 1 == 1 && !samples.is_empty() {
        // A ragged tail.
        samples.pop();
    }
    // Bytes flipped an odd number of times end up corrupted.
    let mut flipped = std::collections::BTreeSet::new();
    for c in d[10..].as_chunks::<4>().0 {
        if samples.is_empty() {
            break;
        }
        let i = u32::from_le_bytes(*c) as usize % samples.len();
        if !flipped.remove(&i) {
            flipped.insert(i);
        }
    }
    let mut corrupted = false;
    for i in flipped {
        samples[i] ^= 0x5A;
        let at = 16 + first * fs + i as u64;
        corrupted |= (p.b0..p.b1).contains(&at);
    }
    match pieces::cut(&t.shape, k, first, &samples) {
        Ok(bytes) => {
            assert_eq!(bytes.len() as u64, p.len());
            let ok = outboard::verify_piece(&t.shape.pcm_id.0, t.shape.s_len(), &t.ob, k, &bytes).is_ok();
            assert_eq!(ok, !corrupted);
        }
        Err(_) => {
            let frames = samples.len() as u64 / fs;
            let in_bounds = (samples.len() as u64).is_multiple_of(fs)
                && first <= p.f0
                && first + 65_535 >= p.f0
                && first + frames >= p.f1
                && first + frames <= p.f1 + 65_535;
            assert!(!in_bounds, "a stream within the bounds was refused");
        }
    }
});
