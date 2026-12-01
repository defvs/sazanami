//! FLAC metadata and tags (SPEC §5): reading the blocks of a FLAC header and the tags snapshot from them never
//! panics, and a snapshot written back into a FLAC header reads back the same.
#![no_main]

use libfuzzer_sys::fuzz_target;
use szn_audio::flacmeta::{self, Keep, PictureBlock, VorbisComment};
use szn_audio::tags::{from_flac, to_flac_blocks};

fuzz_target!(|data: &[u8]| {
    let _ = VorbisComment::parse(data);
    let _ = PictureBlock::parse(data);
    let Ok(meta) = flacmeta::read_meta(&mut &data[..], Keep::All) else { return };
    let Ok(tags) = from_flac(&meta) else { return };
    let blocks = to_flac_blocks(&tags.file, &tags.pictures).expect("a snapshot read from a file re-embeds");
    let Ok(header) = flacmeta::write_header(&meta.streaminfo_raw, &blocks) else { return };
    let again = flacmeta::read_meta(&mut &header[..], Keep::All).expect("a written header reads back");
    assert_eq!(from_flac(&again).expect("re-embedded tags read back"), tags);
});
