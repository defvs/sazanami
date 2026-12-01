//! The receiver's side of `PieceAudio` (SPEC §9): nothing panics or runs past the frame limits, and whatever it
//! accepts is exactly the piece's length. The first bytes choose the track's format and the piece; the rest is the
//! FLAC stream.
#![no_main]

use libfuzzer_sys::fuzz_target;
use szn_audio::pieces::FlacPieceDecoder;
use szn_model::{PcmFormat, PcmId, PieceAudio, PieceDecoder, TrackShape};

fuzz_target!(|data: &[u8]| {
    if data.len() < 8 {
        return;
    }
    let bits = if data[0] & 1 == 0 { 16 } else { 24 };
    let channels = 1 + u16::from(data[0] >> 1 & 1);
    let rate = [44100, 48000, 96000, 8000][usize::from(data[0] >> 2 & 3)];
    let format = PcmFormat { rate, bits, channels };
    let frames = u64::from(u32::from_le_bytes(data[1..5].try_into().unwrap()) & 0x3f_ffff);
    let k = u32::from(data[5] & 3);
    let first_frame = u64::from(u16::from_le_bytes([data[6], data[7]])) * 16;
    let shape = TrackShape { pcm_id: PcmId([0; 32]), format, frames };
    let piece = PieceAudio { first_frame, flac: data[8..].to_vec() };
    if let Ok(bytes) = FlacPieceDecoder.decode_piece(&shape, k, &piece) {
        let b0 = u64::from(k) << 20;
        let want = shape.s_len().min(b0 + (1 << 20)) - b0;
        assert_eq!(bytes.len() as u64, want);
    }
});
