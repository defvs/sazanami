//! ZIP member name decoding: names split on `\n`, the first byte of each saying whether the UTF-8 flag is set. Every
//! accepted name must give clean components; decoded names also go through the personal-data scan.

#![no_main]

use libfuzzer_sys::fuzz_target;
use szn_rip::personal;
use szn_rip::zipname::{RawName, decode_names};

fuzz_target!(|data: &[u8]| {
    let names: Vec<RawName> = data
        .split(|&b| b == b'\n')
        .map(|n| match n.split_first() {
            Some((&f, rest)) => RawName { raw: rest, utf8: f & 1 == 1 },
            None => RawName { raw: n, utf8: false },
        })
        .collect();
    let a = decode_names(&names);
    assert_eq!(a.names.len(), names.len());
    for (n, r) in a.names.iter().zip(&names) {
        match n {
            Ok(m) => {
                assert_eq!(m.raw, r.raw);
                assert!(!m.components.is_empty());
                for c in &m.components {
                    assert!(!c.is_empty() && c != "." && c != "..", "{c:?}");
                    assert!(!c.contains(['/', '\\', '\0']), "{c:?}");
                }
                let _ = personal::scan_line(&m.path());
            }
            Err(refused) => {
                let _ = personal::scan_line(&refused.shown);
            }
        }
    }
});
