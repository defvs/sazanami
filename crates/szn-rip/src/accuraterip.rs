//! AccurateRip lookups: the disc's `dBAR` file from accuraterip.com, and the tracks' v1/v2 CRCs checked against it.
//!
//! The file is named by the disc IDs (SPEC §3, [`Toc::accuraterip_ids`] and [`Toc::cddb_id`]) and the number of
//! audio tracks. It holds one record per pressing: a header (track count u8, id1, id2 and the CDDB ID as u32 LE),
//! then per track its confidence (u8), CRC (u32 LE, v1 or v2) and the CRC of frame 450 (u32 LE, for offset finding,
//! not used here). Track `n` of the disc is entry `n - 1` of a record, data tracks included, as CUETools reads it.
//! A missing file (HTTP 404) means the disc is not in the database.

use std::sync::Mutex;
use std::time::{Duration, Instant};

use crate::toc::Toc;

/// The client name sent to the server: generic, nothing about the user.
const USER_AGENT: &str = "sazanami/0.1";
/// At most one request in this interval, as CUETools does.
const MIN_INTERVAL: Duration = Duration::from_millis(500);
/// A dBAR file is a few kB; anything over this is refused.
const MAX_BYTES: u64 = 1 << 20;

/// One track of a record.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ArEntry {
    /// How many submissions agree.
    pub confidence: u8,
    /// The track's CRC (v1 or v2).
    pub crc: u32,
    /// The CRC of frame 450, for offset finding.
    pub frame450: u32,
}

/// One record (pressing) of a dBAR file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ArRecord {
    /// AccurateRip disc ID 1.
    pub id1: u32,
    /// AccurateRip disc ID 2.
    pub id2: u32,
    /// CDDB disc ID.
    pub cddb: u32,
    /// Entry `n - 1` is track `n`.
    pub tracks: Vec<ArEntry>,
}

/// Why a lookup failed.
#[derive(Debug, thiserror::Error)]
pub enum ArError {
    /// The request failed (network, TLS, an HTTP status other than 200 and 404).
    #[error("AccurateRip request failed: {0}")]
    Http(String),
    /// The file ends inside a record.
    #[error("the AccurateRip file is truncated")]
    Truncated,
}

/// What the database says of a disc.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Lookup {
    /// The disc's records.
    Found(Vec<ArRecord>),
    /// The disc is not in the database.
    NotFound,
}

/// The result for one track.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TrackResult {
    /// Track number.
    pub n: u32,
    /// Confidence of the records whose CRC equals the track's v1 CRC.
    pub v1: u32,
    /// Confidence of the records whose CRC equals the track's v2 CRC.
    pub v2: u32,
    /// Confidence of every record that has this track.
    pub total: u32,
}

impl TrackResult {
    /// Whether a record matches the track (v1 or v2).
    pub fn accurate(&self) -> bool {
        self.v1 > 0 || self.v2 > 0
    }
}

/// The dBAR file's URL for a TOC.
pub fn url(toc: &Toc) -> String {
    let (id1, id2) = toc.accuraterip_ids();
    format!(
        "https://www.accuraterip.com/accuraterip/{:x}/{:x}/{:x}/dBAR-{:03}-{id1:08x}-{id2:08x}-{:08x}.bin",
        id1 & 0xF,
        id1 >> 4 & 0xF,
        id1 >> 8 & 0xF,
        toc.audio_tracks(),
        toc.cddb_id(),
    )
}

/// Parses a dBAR file.
pub fn parse(bytes: &[u8]) -> Result<Vec<ArRecord>, ArError> {
    let u32_at = |b: &[u8], i: usize| u32::from_le_bytes([b[i], b[i + 1], b[i + 2], b[i + 3]]);
    let mut out = Vec::new();
    let mut p = 0;
    while p < bytes.len() {
        let head = bytes.get(p..p + 13).ok_or(ArError::Truncated)?;
        let count = usize::from(head[0]);
        let body = bytes.get(p + 13..p + 13 + 9 * count).ok_or(ArError::Truncated)?;
        let tracks = body
            .as_chunks::<9>()
            .0
            .iter()
            .map(|t| ArEntry { confidence: t[0], crc: u32_at(t, 1), frame450: u32_at(t, 5) })
            .collect();
        out.push(ArRecord { id1: u32_at(head, 1), id2: u32_at(head, 5), cddb: u32_at(head, 9), tracks });
        p += 13 + 9 * count;
    }
    Ok(out)
}

/// Checks tracks, given as `(n, ar1, ar2)`, against the records. A record CRC of zero matches nothing.
pub fn check(records: &[ArRecord], tracks: &[(u32, u32, u32)]) -> Vec<TrackResult> {
    tracks
        .iter()
        .map(|&(n, ar1, ar2)| {
            let mut r = TrackResult { n, v1: 0, v2: 0, total: 0 };
            let entries = records.iter().filter_map(|rec| rec.tracks.get((n as usize).checked_sub(1)?));
            for e in entries {
                let c = u32::from(e.confidence);
                r.total += c;
                if e.crc != 0 && e.crc == ar1 {
                    r.v1 += c;
                }
                if e.crc != 0 && e.crc == ar2 {
                    r.v2 += c;
                }
            }
            r
        })
        .collect()
}

static LAST: Mutex<Option<Instant>> = Mutex::new(None);

/// Looks a disc up on accuraterip.com.
pub fn lookup(toc: &Toc) -> Result<Lookup, ArError> {
    let url = url(toc);
    let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(t) = *last {
        std::thread::sleep(MIN_INTERVAL.saturating_sub(t.elapsed()));
    }
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .user_agent(USER_AGENT)
        .timeout_global(Some(Duration::from_secs(30)))
        .http_status_as_error(false)
        .build()
        .into();
    let res = agent.get(&url).call();
    *last = Some(Instant::now());
    let mut res = res.map_err(|e| ArError::Http(e.to_string()))?;
    match res.status().as_u16() {
        200 => {
            let body = res
                .body_mut()
                .with_config()
                .limit(MAX_BYTES)
                .read_to_vec()
                .map_err(|e| ArError::Http(e.to_string()))?;
            Ok(Lookup::Found(parse(&body)?))
        }
        404 => Ok(Lookup::NotFound),
        s => Err(ArError::Http(format!("HTTP status {s}"))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use szn_model::release::TocEntry;

    fn record(ids: (u32, u32, u32), tracks: &[(u8, u32)]) -> Vec<u8> {
        let mut b = vec![tracks.len() as u8];
        for v in [ids.0, ids.1, ids.2] {
            b.extend_from_slice(&v.to_le_bytes());
        }
        for &(c, crc) in tracks {
            b.push(c);
            b.extend_from_slice(&crc.to_le_bytes());
            b.extend_from_slice(&0xAAAA_AAAAu32.to_le_bytes());
        }
        b
    }

    #[test]
    fn url_names_the_disc() {
        let toc = Toc {
            entries: vec![
                TocEntry { n: 1, lba: 0, audio: true },
                TocEntry { n: 2, lba: 10_000, audio: true },
                TocEntry { n: 3, lba: 40_000, audio: false },
            ],
            leadout: 50_000,
        };
        let (id1, id2) = toc.accuraterip_ids();
        // id1 = 0 + 10000 + leadout; id2 = 1·1 + 10000·2 + 50000·3.
        assert_eq!((id1, id2), (60_000, 170_001));
        let u = url(&toc);
        assert_eq!(
            u,
            format!(
                "https://www.accuraterip.com/accuraterip/0/6/a/dBAR-002-0000ea60-00029811-{:08x}.bin",
                toc.cddb_id()
            )
        );
    }

    #[test]
    fn parse_and_check() {
        let mut b = record((1, 2, 3), &[(10, 0x1111), (10, 0x2222), (10, 0)]);
        b.extend(record((1, 2, 3), &[(4, 0x1112), (4, 0x2222)]));
        let recs = parse(&b).unwrap();
        assert_eq!(recs.len(), 2);
        assert_eq!((recs[0].id1, recs[0].id2, recs[0].cddb), (1, 2, 3));
        assert_eq!(recs[1].tracks[0], ArEntry { confidence: 4, crc: 0x1112, frame450: 0xAAAA_AAAA });
        let r = check(&recs, &[(1, 0x1111, 0x1112), (2, 0x9999, 0x2222), (3, 0, 0), (4, 1, 2), (0, 1, 2)]);
        assert_eq!(r[0], TrackResult { n: 1, v1: 10, v2: 4, total: 14 });
        assert_eq!(r[1], TrackResult { n: 2, v1: 0, v2: 14, total: 14 });
        // A zero CRC in a record matches nothing; tracks past a record's end and track 0 have no entries.
        assert_eq!((r[2].accurate(), r[2].total), (false, 10));
        assert_eq!((r[3].total, r[4].total), (0, 0));
        assert!(r[0].accurate() && r[1].accurate());
        assert!(parse(&[]).unwrap().is_empty());
        for cut in [1, 13, b.len() - 1] {
            assert!(matches!(parse(&b[..cut]), Err(ArError::Truncated)), "{cut}");
        }
    }
}
