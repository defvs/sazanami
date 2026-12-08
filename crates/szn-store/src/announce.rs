//! What the node announces in the DHT (SPEC §8).

use std::collections::BTreeMap;

use szn_model::store::{Announce, AnnounceSource, FeedClass};
use szn_model::{PublicKey, Result, TocId, VersionId};

use crate::entries::{IN_SYNC_SET, PUBLIC, u};
use crate::trust::sets;
use crate::{Db, Store, b32, get_meta};

impl AnnounceSource for Store {
    /// - `mirror` in mirror mode;
    /// - `feed` for each of this node's identities and each replicated author (followed, or trusted) with entries
    ///   held;
    /// - `toc` for the TOCs of the visible records of this node's identities;
    /// - `version` for each version of a visible record by one of this node's identities or a trusted author with a
    ///   track held in a shared library folder or in the download store.
    fn announces(&self) -> Result<Vec<Announce>> {
        let g = self.reader_fresh()?;
        let conn = &g;
        let trust = sets(conn)?;
        let mut out = Vec::new();
        if get_meta(conn, "mirror")?.is_some_and(|v| v == [1]) {
            out.push(Announce::Mirror);
        }
        let mut holds = conn
            .prepare_cached(&format!("SELECT 1 FROM entries WHERE author = ?1 AND {IN_SYNC_SET} AND {PUBLIC} LIMIT 1"))
            .db()?;
        let mut replicated: Vec<&PublicKey> = trust.trusted.iter().chain(&trust.local).collect();
        replicated.sort();
        replicated.dedup();
        for a in replicated {
            if !holds.exists([a.0]).db()? {
                continue;
            }
            let class = if trust.is_local(a) {
                FeedClass::Own
            } else if trust.followed.contains(a) {
                FeedClass::Followed
            } else {
                FeedClass::Other
            };
            out.push(Announce::Feed { author: *a, class });
        }
        let mut tocs = std::collections::BTreeSet::new();
        for own in &trust.local {
            let mut st = conn
                .prepare_cached(
                    "SELECT DISTINCT t.toc FROM record_tocs t JOIN visible_records v ON v.entry = t.entry
                     WHERE v.author = ?1 AND v.grp IS NULL ORDER BY t.toc",
                )
                .db()?;
            let rows = st.query_map([own.0], |r| r.get::<_, Vec<u8>>(0)).db()?;
            for t in rows {
                tocs.insert(TocId(b32(&t.db()?)?));
            }
        }
        out.extend(tocs.into_iter().map(Announce::Toc));
        let mut st = conn
            .prepare_cached(
                "SELECT DISTINCT v.version, v.author, coalesce(u.last_used, 0) FROM visible_records v
                 JOIN record_tracks rt ON rt.entry = v.entry
                 LEFT JOIN version_use u ON u.version = v.version
                 WHERE v.grp IS NULL AND (EXISTS (SELECT 1 FROM held_tracks h WHERE h.pcm_id = rt.pcm_id)
                    OR EXISTS (SELECT 1 FROM track_locations l JOIN library_files f ON f.id = l.file
                               JOIN library_roots r ON r.id = f.root WHERE l.pcm_id = rt.pcm_id AND r.shared))",
            )
            .db()?;
        let rows =
            st.query_map([], |r| Ok((r.get::<_, Vec<u8>>(0)?, r.get::<_, Vec<u8>>(1)?, r.get::<_, i64>(2)?))).db()?;
        let mut versions = BTreeMap::new();
        for row in rows {
            let (v, author, used) = row.db()?;
            let author = PublicKey(b32(&author)?);
            if trust.is_trusted(&author) || trust.is_local(&author) {
                versions.insert(VersionId(b32(&v)?), u(used));
            }
        }
        out.extend(versions.into_iter().map(|(id, last_used_ms)| Announce::Version { id, last_used_ms }));
        Ok(out)
    }
}
