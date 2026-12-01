//! The ZIP reader used for releases and the analyzer's ZIP members: listing and reading an archive never panics.
#![no_main]

use std::io::Cursor;

use libfuzzer_sys::fuzz_target;
use szn_audio::zipread;

fuzz_target!(|data: &[u8]| {
    if let Ok(entries) = zipread::list(Cursor::new(data)) {
        let _ = entries.len();
        let _ = zipread::read_all(Cursor::new(data));
    }
});
