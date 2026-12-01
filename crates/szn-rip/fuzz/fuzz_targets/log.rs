//! EAC and XLD logs (one entry point): parsing, scoring, the TOC built from each session, and the personal-data scan
//! of the decoded text.

#![no_main]

use libfuzzer_sys::fuzz_target;
use szn_rip::log::{self, score};
use szn_rip::personal;
use szn_rip::toc::Toc;

fuzz_target!(|data: &[u8]| {
    let l = log::parse(data);
    let _ = score::score(&l);
    let _ = (l.has_checksum(), l.combined());
    for s in &l.sessions {
        let _ = s.settings.gaps_appended_to_previous();
        if let Ok(t) = Toc::from_rows(&s.toc, &[1, 2, 99]) {
            let _ = (t.toc_id(), t.accuraterip_ids(), t.cddb_id(), t.image_frames(), t.has_htoa());
            for n in 0..=100 {
                let _ = (t.position(n), t.frames(n), t.sectors(n));
            }
        }
    }
    let _ = personal::scan_text("x.log", &l.decoded.text);
});
