//! Audio for Sazanami (Phase A1).
//!
//! Decoding of files and ZIP members, the canonical PCM stream `S` and `pcm_id` (SPEC §2), the CD checksums (§3),
//! pieces and outboards (§4), FLAC encoding and frame pass-through, the materialised track cache, tags snapshots,
//! thumbnails, and the rebuild writer (§10). It implements the `PieceSource`, `PieceDecoder` and `OutboardStore`
//! traits of `szn-model` for the user's library.
