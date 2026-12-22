//! A bound on what the compressed frames of an ID3v2 tag inflate to. lofty inflates a compressed frame to its end,
//! however far that is: a few kilobytes of a crafted file could take gigabytes of memory.

use std::borrow::Cow;
use std::io::Read;

use flate2::read::ZlibDecoder;
use szn_model::Result;

use super::id3keep::resync;
use crate::enc;

/// The most a frame stored in `stored` bytes may inflate to: 64 times as much, and 16 MiB whatever its size. The
/// text and pictures of real tags do not pack tighter than that.
pub(crate) fn limit(stored: usize) -> u64 {
    (stored as u64).saturating_mul(64).max(16 << 20)
}

/// Fails when lofty, reading the ID3v2 tag `tag`, could inflate a frame past [`limit`] of its stored size, or the
/// tag's frames together past [`limit`] of the tag's size. lofty's way through the frames is not followed: every
/// place where a frame header with the compression flag could be is tried, in the tag as stored and with its
/// unsynchronisation undone, and in what a CHAP or CTOC frame (which holds frames) inflates to.
pub(crate) fn check(tag: &[u8]) -> Result<()> {
    // ID3v2.2 has no compressed frames.
    if tag.len() < 10 || &tag[..3] != b"ID3" || !(3..=4).contains(&tag[3]) {
        return Ok(());
    }
    let v4 = tag[3] == 4;
    let body = &tag[10..];
    // An ID3v2.4 tag's unsynchronisation flag holds for each of its frames, as stored.
    let mut ways = vec![(Cow::Borrowed(body), v4 && tag[5] & 0x80 != 0)];
    if body.windows(2).any(|w| w == [0xFF, 0]) {
        ways.push((Cow::Owned(resync(body)), false));
    }
    for (bytes, unsync_all) in ways {
        // lofty reads the tag one of these ways; each may take as much.
        let mut budget = limit(tag.len());
        let mut work = vec![(bytes, unsync_all)];
        while let Some((b, unsync_all)) = work.pop() {
            for i in 0..(b.len() + 1).saturating_sub(10) {
                let h = &b[i..i + 10];
                let id_char = |x: &u8| x.is_ascii_uppercase() || x.is_ascii_digit();
                // ID3v2.3 tags may hold ID3v2.2 IDs, ended by a NUL.
                if !(h[..4].iter().all(id_char) || (!v4 && h[..3].iter().all(id_char) && h[3] == 0)) {
                    continue;
                }
                let f = h[9];
                let (compressed, encrypted, group, unsync) = match v4 {
                    true => (f & 0x08 != 0, f & 0x04 != 0, f & 0x40 != 0, unsync_all || f & 0x02 != 0),
                    false => (f & 0x80 != 0, f & 0x40 != 0, f & 0x20 != 0, false),
                };
                // lofty reads only as much of an encrypted frame as is stored.
                if !compressed || encrypted {
                    continue;
                }
                // The size as stored (lofty reads an ID3v2.4 one as synchsafe, which is never more).
                let stored = u32::from_be_bytes([h[4], h[5], h[6], h[7]]) as usize;
                let from = i + 10 + usize::from(group) + 4;
                let to = (i + 10).saturating_add(stored).min(b.len());
                if from >= to {
                    continue;
                }
                let data = if unsync { Cow::Owned(resync(&b[from..to])) } else { Cow::Borrowed(&b[from..to]) };
                let most = limit(stored);
                let nested = &h[..4] == b"CHAP" || &h[..4] == b"CTOC";
                let mut kept = Vec::new();
                let n = inflate(&data, most.min(budget), nested.then_some(&mut kept));
                if n > most {
                    return Err(enc(format!("tags: an ID3v2 frame inflates to more than {most} bytes")));
                }
                if n > budget {
                    let all = limit(tag.len());
                    return Err(enc(format!("tags: the ID3v2 tag's frames inflate to more than {all} bytes")));
                }
                budget -= n;
                if nested && kept.len() >= 10 {
                    work.push((Cow::Owned(kept), false));
                }
            }
        }
    }
    Ok(())
}

/// How many bytes the zlib stream `data` inflates to, counting no further than past `most` (an error ends it, as
/// lofty would have held what came before it); what they are, in `keep`.
fn inflate(data: &[u8], most: u64, mut keep: Option<&mut Vec<u8>>) -> u64 {
    let mut d = ZlibDecoder::new(data);
    let mut buf = vec![0u8; 1 << 16];
    let mut n = 0u64;
    while n <= most {
        match d.read(&mut buf) {
            Ok(0) | Err(_) => break,
            Ok(k) => {
                n += k as u64;
                if let Some(v) = keep.as_mut() {
                    v.extend_from_slice(&buf[..k]);
                }
            }
        }
    }
    n
}

#[cfg(test)]
mod tests {
    use std::io::Write;

    use flate2::Compression;
    use flate2::write::ZlibEncoder;

    use super::*;

    const MIB: usize = 1 << 20;

    fn ss(n: usize) -> [u8; 4] {
        [(n >> 21) as u8 & 0x7F, (n >> 14) as u8 & 0x7F, (n >> 7) as u8 & 0x7F, n as u8 & 0x7F]
    }

    /// A PRIV frame stored compressed (ID3v2.4, with its data length indicator) whose data is `n` zero bytes.
    fn priv_zeros(n: usize) -> Vec<u8> {
        let mut z = ZlibEncoder::new(Vec::new(), Compression::best());
        z.write_all(b"hunt\0").unwrap();
        z.write_all(&vec![0; n]).unwrap();
        let packed = z.finish().unwrap();
        let mut f = b"PRIV".to_vec();
        f.extend(ss(4 + packed.len()));
        f.extend([0, 0x09]);
        f.extend(ss(5 + n));
        f.extend(packed);
        f
    }

    fn tag(frames: &[Vec<u8>]) -> Vec<u8> {
        let body = frames.concat();
        let mut t = b"ID3\x04\0\0".to_vec();
        t.extend(ss(body.len()));
        t.extend(body);
        t
    }

    #[test]
    fn frames_inflate_within_a_bound() {
        let lost = |t: &Vec<u8>| super::super::id3keep::lost(std::slice::from_ref(t), std::slice::from_ref(t), &[]);
        // Within the bound: lofty reads the tag.
        let ok = tag(&[priv_zeros(MIB)]);
        assert!(check(&ok).is_ok());
        assert!(crate::tags::parse_id3_bytes(&ok).unwrap().is_some());
        assert!(lost(&ok).is_empty());

        // One frame past 16 MiB, from a few KiB: not read, and lost to the keep check.
        let one = tag(&[priv_zeros(17 * MIB)]);
        assert!(one.len() < 64 * 1024);
        let e = check(&one).unwrap_err().to_string();
        assert!(e.contains("an ID3v2 frame inflates to more than"), "{e}");
        assert!(crate::tags::parse_id3_bytes(&one).is_err());
        assert_eq!(lost(&one).len(), 1);

        // Three frames each within the bound, together past it.
        let three = tag(&[priv_zeros(7 * MIB), priv_zeros(7 * MIB), priv_zeros(7 * MIB)]);
        let e = check(&three).unwrap_err().to_string();
        assert!(e.contains("frames inflate to more than"), "{e}");
        assert_eq!(lost(&three).len(), 1);
    }
}
