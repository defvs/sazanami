//! CD values of 44100/16/2 tracks (SPEC §3): CRC-32, CRC-32 without zero samples, AccurateRip v1 and v2.

use std::collections::VecDeque;

use szn_model::{AccurateRip, CdTrackPosition, CdValues};

/// Frames left out at the start of the first audio track and at the end of the last one.
const AR_SKIP: u64 = 2940;

/// Computes the CD values of one track from its sample bytes (`S` without header), fed in order in any pieces.
pub struct CdAccumulator {
    crc: crc32fast::Hasher,
    crc_skip: crc32fast::Hasher,
    position: Option<CdTrackPosition>,
    /// Frames seen so far (the last one is frame `i`, 1-based).
    i: u64,
    ar1: u32,
    ar2: u32,
    /// Contributions `(ar1 term, ar2 term)` of the last frames, kept for the last audio track.
    tail: VecDeque<(u32, u32)>,
    /// A byte left over between calls (sample bytes may be split anywhere).
    partial: Vec<u8>,
    skip_buf: Vec<u8>,
}

impl CdAccumulator {
    /// A new accumulator; `position` is `None` for track 0 or an unknown TOC (no AccurateRip values).
    pub fn new(position: Option<CdTrackPosition>) -> Self {
        Self {
            crc: crc32fast::Hasher::new(),
            crc_skip: crc32fast::Hasher::new(),
            position,
            i: 0,
            ar1: 0,
            ar2: 0,
            tail: VecDeque::new(),
            partial: Vec::new(),
            skip_buf: Vec::new(),
        }
    }

    /// Feeds sample bytes.
    pub fn update(&mut self, mut bytes: &[u8]) {
        self.crc.update(bytes);
        // Complete a frame left over from the previous call.
        if !self.partial.is_empty() {
            let need = 4 - self.partial.len();
            let take = need.min(bytes.len());
            self.partial.extend_from_slice(&bytes[..take]);
            bytes = &bytes[take..];
            if self.partial.len() < 4 {
                return;
            }
            let frame: [u8; 4] = self.partial[..4].try_into().unwrap();
            self.partial.clear();
            self.frames(&[frame]);
        }
        let (frames, rest) = bytes.as_chunks::<4>();
        self.frames(frames);
        self.partial.extend_from_slice(rest);
    }

    fn frames(&mut self, frames: &[[u8; 4]]) {
        self.skip_buf.clear();
        for f in frames {
            for s in [[f[0], f[1]], [f[2], f[3]]] {
                if s != [0, 0] {
                    self.skip_buf.extend_from_slice(&s);
                }
            }
        }
        self.crc_skip.update(&self.skip_buf);
        let Some(pos) = self.position else {
            self.i += frames.len() as u64;
            return;
        };
        let lo = if pos.first_audio { AR_SKIP } else { 1 };
        for f in frames {
            self.i += 1;
            if self.i < lo {
                continue;
            }
            let p = u64::from(u32::from_le_bytes(*f)) * self.i;
            let (c1, c2) = (p as u32, (p as u32).wrapping_add((p >> 32) as u32));
            self.ar1 = self.ar1.wrapping_add(c1);
            self.ar2 = self.ar2.wrapping_add(c2);
            if pos.last_audio {
                self.tail.push_back((c1, c2));
                if self.tail.len() as u64 > AR_SKIP {
                    self.tail.pop_front();
                }
            }
        }
    }

    /// The values. Bytes fed must make whole frames.
    pub fn finish(mut self) -> CdValues {
        debug_assert!(self.partial.is_empty(), "sample bytes are not whole frames");
        let ar = self.position.map(|position| {
            if position.last_audio {
                // Remove the last 2940 frames (those still in `tail`, which only holds frames ≥ lo).
                for (c1, c2) in self.tail.drain(..) {
                    self.ar1 = self.ar1.wrapping_sub(c1);
                    self.ar2 = self.ar2.wrapping_sub(c2);
                }
            }
            AccurateRip { position, ar1: self.ar1, ar2: self.ar2 }
        });
        CdValues { crc32: self.crc.finalize(), crc32_skip_zero: self.crc_skip.finalize(), ar }
    }
}

/// CD values of a whole track body in memory.
pub fn cd_values(body: &[u8], position: Option<CdTrackPosition>) -> CdValues {
    let mut acc = CdAccumulator::new(position);
    acc.update(body);
    acc.finish()
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use szn_vectors::{array, hash, lcg_samples, load, uint};

    /// The vector's body of one `cd.json` track.
    pub(crate) fn vector_body(t: &szn_vectors::Value) -> Vec<u8> {
        let g = &t["generator"];
        let frames = uint(&t["frames"]) as usize;
        let mut samples = lcg_samples(uint(&g["seed"]) as u32, frames * 2, 16);
        for (key, chans) in [("zero", &[0, 1][..]), ("zero_left", &[0][..]), ("zero_right", &[1][..])] {
            for r in array(&g[key]) {
                for f in uint(&r[0]) as usize..uint(&r[1]) as usize {
                    for &c in chans {
                        samples[f * 2 + c] = 0;
                    }
                }
            }
        }
        let mut b = Vec::new();
        crate::pcm::pack(&samples, 16, &mut b);
        b
    }

    #[test]
    fn cd_vectors() {
        let v = load("cd.json");
        for disc in array(&v["discs"]) {
            let mut image = CdAccumulator::new(None);
            for t in array(&disc["tracks"]) {
                let body = vector_body(t);
                assert_eq!(*blake3::hash(&body).as_bytes(), hash(&t["body_blake3"]));
                let position = CdTrackPosition {
                    first_audio: t["first_audio"].as_bool().unwrap(),
                    last_audio: t["last_audio"].as_bool().unwrap(),
                };
                // Fed in uneven pieces, to cross frame boundaries.
                let mut acc = CdAccumulator::new(Some(position));
                for chunk in body.chunks(1237) {
                    acc.update(chunk);
                }
                let got = acc.finish();
                assert_eq!(got, cd_values(&body, Some(position)));
                assert_eq!(u64::from(got.crc32), uint(&t["crc32"]));
                assert_eq!(u64::from(got.crc32_skip_zero), uint(&t["crc32_skip_zero"]));
                let ar = got.ar.unwrap();
                assert_eq!(u64::from(ar.ar1), uint(&t["ar1"]), "ar1 of track {}", t["n"]);
                assert_eq!(u64::from(ar.ar2), uint(&t["ar2"]), "ar2 of track {}", t["n"]);
                assert_eq!(cd_values(&body, None).ar, None);
                image.update(&body);
            }
            let image = image.finish();
            assert_eq!(u64::from(image.crc32), uint(&disc["image_crc32"]));
            assert_eq!(u64::from(image.crc32_skip_zero), uint(&disc["image_crc32_skip_zero"]));
        }
    }

    #[test]
    fn short_tracks() {
        // Shorter than the skipped frames: nothing is summed.
        let body = vec![1u8; 4 * 1000];
        let both = CdTrackPosition { first_audio: true, last_audio: true };
        let v = cd_values(&body, Some(both));
        assert_eq!(v.ar.unwrap().ar1, 0);
        assert_eq!(v.ar.unwrap().ar2, 0);
        let last = CdTrackPosition { first_audio: false, last_audio: true };
        assert_eq!(cd_values(&body, Some(last)).ar.unwrap().ar1, 0);
    }
}
