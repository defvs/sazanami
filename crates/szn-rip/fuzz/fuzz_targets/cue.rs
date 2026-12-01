//! Cue sheets, as text and as a FLAC CUESHEET block, and the file-name matching the importer uses.

#![no_main]

use libfuzzer_sys::fuzz_target;
use szn_rip::cue::{self, CueSheet};

fuzz_target!(|data: &[u8]| {
    for c in [Some(CueSheet::parse(data)), CueSheet::from_flac_block(data)].into_iter().flatten() {
        let _ = (c.image_slices(), c.track_files(), c.data_tracks(), c.is_image(), c.rem("DATE"));
        for t in &c.tracks {
            let _ = (t.audio(), t.start(), t.index0());
        }
        for f in &c.files {
            let _ = cue::match_file(&f.name, &["01 - a.flac", "a.flac", "曲.wav"]);
        }
    }
});
