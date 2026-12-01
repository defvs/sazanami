//! CD TOCs (SPEC §3): built from a log's TOC table (and a cue sheet for what the table cannot say), `toc_id`, track
//! boundaries and positions, and the disc IDs AccurateRip and CDDB use for lookups.

use szn_model::TocId;
use szn_model::audio::CdTrackPosition;
use szn_model::release::TocEntry;

use crate::log::TocRow;

/// Sectors between the end of the last audio track and a data track in a second session (enhanced CD): 11400, the
/// lead-out, lead-in and pregap of the second session. EAC's TOC table ends that audio track exactly 11400 sectors
/// before the data track starts.
pub const SESSION_GAP: u32 = 11_400;

/// Frames (4-byte stereo sample pairs) per CD sector.
pub const FRAMES_PER_SECTOR: u64 = 588;

/// A disc's TOC: every track, data tracks included, and the lead-out.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Toc {
    /// Tracks in order.
    pub entries: Vec<TocEntry>,
    /// Lead-out LBA.
    pub leadout: u32,
}

/// Why a TOC table cannot be used.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum TocError {
    /// No rows.
    #[error("the TOC is empty")]
    Empty,
    /// More than 99 tracks, a track number outside 1..=99, or numbers not increasing by one.
    #[error("track numbers are not 1..=99 in order")]
    Numbers,
    /// A track starts before the previous one ends, or ends before it starts.
    #[error("track positions overlap or go backwards")]
    Positions,
    /// No audio track.
    #[error("no audio track")]
    NoAudio,
}

impl Toc {
    /// The TOC of a log's TOC table. Data tracks are the numbers in `data` (from a cue sheet: `TRACK nn MODE1/2352`
    /// and the like) plus a last track that starts exactly [`SESSION_GAP`] sectors after the previous track's end
    /// (an enhanced CD, which EAC and XLD list that way). A data track first (mixed mode) cannot be seen in the table
    /// alone, so it is known only from `data`.
    pub fn from_rows(rows: &[TocRow], data: &[u32]) -> Result<Toc, TocError> {
        let (first, last) = (rows.first().ok_or(TocError::Empty)?, rows[rows.len() - 1]);
        if rows.len() > 99 || first.n == 0 || rows.windows(2).any(|w| w[1].n != w[0].n + 1) || last.n > 99 {
            return Err(TocError::Numbers);
        }
        if rows.iter().any(|r| r.end < r.start) || rows.windows(2).any(|w| w[1].start <= w[0].end) {
            return Err(TocError::Positions);
        }
        let session_data = rows.len() > 1 && rows[rows.len() - 2].end.checked_add(1 + SESSION_GAP) == Some(last.start);
        let entries: Vec<TocEntry> = rows
            .iter()
            .map(|r| TocEntry {
                n: r.n as u8,
                lba: r.start,
                audio: !data.contains(&r.n) && !(session_data && r.n == last.n),
            })
            .collect();
        if !entries.iter().any(|e| e.audio) {
            return Err(TocError::NoAudio);
        }
        Ok(Toc { entries, leadout: last.end + 1 })
    }

    /// The bytes `toc_id` hashes: `"SZT1" || u8 count || (u8 n, u32 LE lba, u8 audio)… || u32 LE leadout`.
    pub fn hashed(&self) -> Vec<u8> {
        let mut b = Vec::with_capacity(9 + 6 * self.entries.len());
        b.extend_from_slice(b"SZT1");
        b.push(self.entries.len() as u8);
        for e in &self.entries {
            b.push(e.n);
            b.extend_from_slice(&e.lba.to_le_bytes());
            b.push(u8::from(e.audio));
        }
        b.extend_from_slice(&self.leadout.to_le_bytes());
        b
    }

    /// `toc_id` (SPEC §3).
    pub fn toc_id(&self) -> TocId {
        TocId(*blake3::hash(&self.hashed()).as_bytes())
    }

    /// The lowest-numbered audio track.
    pub fn first_audio(&self) -> u8 {
        self.entries.iter().find(|e| e.audio).map_or(0, |e| e.n)
    }

    /// The highest-numbered audio track.
    pub fn last_audio(&self) -> u8 {
        self.entries.iter().rev().find(|e| e.audio).map_or(0, |e| e.n)
    }

    /// Number of audio tracks.
    pub fn audio_tracks(&self) -> usize {
        self.entries.iter().filter(|e| e.audio).count()
    }

    /// The entry of track `n`.
    pub fn entry(&self, n: u32) -> Option<&TocEntry> {
        self.entries.iter().find(|e| u32::from(e.n) == n)
    }

    /// Whether the disc has a hidden track one audio: track 1 is audio and its index 01 is above 0.
    pub fn has_htoa(&self) -> bool {
        self.entries.first().is_some_and(|e| e.n == 1 && e.audio && e.lba > 0)
    }

    /// The sectors `[start, end)` of audio track `n` (gaps appended to the previous track): to the next entry's LBA,
    /// or to the lead-out; the last audio track before a data track ends [`SESSION_GAP`] sectors before it. Track 0
    /// is the HTOA, `[0, lba of track 1)`.
    pub fn sectors(&self, n: u32) -> Option<(u32, u32)> {
        if n == 0 {
            return self.has_htoa().then(|| (0, self.entries[0].lba));
        }
        let i = self.entries.iter().position(|e| u32::from(e.n) == n)?;
        let e = &self.entries[i];
        if !e.audio {
            return None;
        }
        let end = match self.entries.get(i + 1) {
            None => self.leadout,
            Some(next) if !next.audio && u32::from(e.n) == u32::from(self.last_audio()) => {
                next.lba.checked_sub(SESSION_GAP)?
            }
            Some(next) => next.lba,
        };
        (end > e.lba).then_some((e.lba, end))
    }

    /// Frames of audio track `n` (track 0 for the HTOA).
    pub fn frames(&self, n: u32) -> Option<u64> {
        self.sectors(n).map(|(s, e)| u64::from(e - s) * FRAMES_PER_SECTOR)
    }

    /// The AccurateRip position of audio track `n`; `None` for track 0 and data tracks.
    pub fn position(&self, n: u32) -> Option<CdTrackPosition> {
        let e = self.entry(n).filter(|e| e.audio && n > 0)?;
        Some(CdTrackPosition { first_audio: e.n == self.first_audio(), last_audio: e.n == self.last_audio() })
    }

    /// The image length in frames: from LBA 0 (track 0 included) to the end of the last audio track, for an image
    /// that holds every audio track. Mixed-mode discs (data first) have no such image.
    pub fn image_frames(&self) -> Option<u64> {
        let last = self.sectors(u32::from(self.last_audio()))?.1;
        self.entries[0].audio.then(|| u64::from(last) * FRAMES_PER_SECTOR)
    }

    /// AccurateRip's disc IDs `(id1, id2)`, as CUETools computes them: over the audio tracks' LBAs and the lead-out.
    pub fn accuraterip_ids(&self) -> (u32, u32) {
        let (mut id1, mut id2, mut k) = (0u32, 0u32, 0u32);
        for e in self.entries.iter().filter(|e| e.audio) {
            k += 1;
            id1 = id1.wrapping_add(e.lba);
            id2 = id2.wrapping_add(e.lba.max(1).wrapping_mul(k));
        }
        k += 1;
        id1 = id1.wrapping_add(self.leadout);
        id2 = id2.wrapping_add(self.leadout.max(1).wrapping_mul(k));
        (id1, id2)
    }

    /// The CDDB (freedb) disc ID, over every track, data tracks included, as CUETools computes it.
    pub fn cddb_id(&self) -> u32 {
        fn digits(mut n: u32) -> u32 {
            let mut s = 0;
            while n > 0 {
                s += n % 10;
                n /= 10;
            }
            s
        }
        let sum: u32 = self.entries.iter().map(|e| digits(e.lba / 75 + 2)).sum();
        let secs = self.leadout / 75 - self.entries[0].lba / 75;
        ((sum % 255) << 24).wrapping_add(secs << 8).wrapping_add(self.entries.len() as u32)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rows(t: &[(u32, u32, u32)]) -> Vec<TocRow> {
        t.iter().map(|&(n, start, end)| TocRow { n, start, end }).collect()
    }

    #[test]
    fn enhanced_cd_from_the_table() {
        // en_4.log of the OPS fixtures: track 11 starts 11400 sectors after track 10 ends.
        assert_eq!(Toc::from_rows(&rows(&[(0, 1, 2)]), &[]), Err(TocError::Numbers));
        assert!(Toc::from_rows(&rows(&[(9, 1, 2)]), &[]).is_ok(), "a disc may start at another track number");
        let t = Toc::from_rows(&rows(&[(1, 0, 157149), (2, 157150, 195423), (3, 206824, 236720)]), &[]).unwrap();
        assert_eq!(t.entries.iter().map(|e| e.audio).collect::<Vec<_>>(), [true, true, false]);
        assert_eq!((t.leadout, t.first_audio(), t.last_audio()), (236721, 1, 2));
        assert_eq!(t.sectors(2), Some((157150, 195424)));
        assert_eq!(t.sectors(3), None);
        assert_eq!(t.position(2), Some(CdTrackPosition { first_audio: false, last_audio: true }));
        let t = Toc::from_rows(&rows(&[(1, 0, 157149), (2, 157150, 195423), (3, 195424, 236720)]), &[]).unwrap();
        assert!(t.entries.iter().all(|e| e.audio));
    }

    #[test]
    fn rejected_tables() {
        assert_eq!(Toc::from_rows(&[], &[]), Err(TocError::Empty));
        assert_eq!(Toc::from_rows(&rows(&[(1, 0, 10), (3, 11, 20)]), &[]), Err(TocError::Numbers));
        assert_eq!(Toc::from_rows(&rows(&[(1, 0, 10), (2, 10, 20)]), &[]), Err(TocError::Positions));
        assert_eq!(Toc::from_rows(&rows(&[(1, 5, 4)]), &[]), Err(TocError::Positions));
        assert_eq!(Toc::from_rows(&rows(&[(1, 0, 10)]), &[1]), Err(TocError::NoAudio));
    }

    #[test]
    fn htoa() {
        let t = Toc::from_rows(&rows(&[(1, 35, 12281), (2, 12282, 26496)]), &[]).unwrap();
        assert!(t.has_htoa());
        assert_eq!(t.sectors(0), Some((0, 35)));
        assert_eq!(t.frames(0), Some(35 * 588));
        assert_eq!(t.position(0), None);
        assert_eq!(t.image_frames(), Some(26497 * 588));
    }
}
