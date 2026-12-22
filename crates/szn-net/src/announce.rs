//! The announce budget and timing of SPEC §8.
//!
//! The budget is `announce_per_hour` provides per hour. Each kept key is provided again every 22 hours, so the
//! budget keeps `22 × announce_per_hour` keys; keys beyond that are dropped in the order of §8 (the mirror key, the
//! node's own feed, `toc` keys, `version` keys most recently used first, followed feeds, other feeds). Provides are
//! spread: a token bucket of `announce_per_hour / 12` (at least 1) refilled at `announce_per_hour` per hour, under a
//! hard cap of `announce_per_hour` in any sliding hour.

use std::cmp::Reverse;
use std::collections::{HashMap, HashSet, VecDeque};

use rusqlite::{Connection, params};
use szn_model::{Announce, FeedClass, Result};

use crate::keys::DhtKey;
use crate::limits::REPUBLISH;
use crate::records::db_err;

const HOUR_MS: u64 = 3_600_000;

/// Keys the budget can keep: each is provided once every 22 hours.
pub fn capacity(per_hour: u32) -> usize {
    per_hour as usize * (REPUBLISH.as_secs() / 3600) as usize
}

/// The §8 order: lower comes first, ties broken by key.
fn rank(a: &Announce) -> (u8, Reverse<u64>) {
    match a {
        Announce::Mirror => (0, Reverse(0)),
        Announce::Feed { class: FeedClass::Own, .. } => (1, Reverse(0)),
        Announce::Toc(_) => (2, Reverse(0)),
        Announce::Version { last_used_ms, .. } => (3, Reverse(*last_used_ms)),
        Announce::Feed { class: FeedClass::Followed, .. } => (4, Reverse(0)),
        Announce::Feed { class: FeedClass::Other, .. } => (5, Reverse(0)),
    }
}

/// Which keys the budget keeps and which it drops.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AnnouncePlan {
    /// Kept, in §8 order.
    pub kept: Vec<(DhtKey, Announce)>,
    /// Dropped, in §8 order.
    pub dropped: Vec<(DhtKey, Announce)>,
}

/// Orders the announces, merges duplicates (keeping the better rank) and splits them at the budget's capacity.
pub fn plan(announces: Vec<Announce>, per_hour: u32) -> AnnouncePlan {
    let mut best: HashMap<DhtKey, Announce> = HashMap::new();
    for a in announces {
        let k = DhtKey::of(&a);
        match best.get(&k) {
            Some(b) if rank(b) <= rank(&a) => {}
            _ => {
                best.insert(k, a);
            }
        }
    }
    let mut all: Vec<(DhtKey, Announce)> = best.into_iter().collect();
    all.sort_by(|(ka, a), (kb, b)| rank(a).cmp(&rank(b)).then(ka.cmp(kb)));
    let dropped = all.split_off(all.len().min(capacity(per_hour)));
    AnnouncePlan { kept: all, dropped }
}

/// What to do now.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Step {
    /// Keys to provide now, in order.
    pub provide: Vec<DhtKey>,
    /// Keys no longer announced: their local records are removed.
    pub stop: Vec<DhtKey>,
}

/// Timing of provides under the budget.
pub struct Announcer {
    per_hour: u32,
    window: VecDeque<u64>,
    tokens: f64,
    refilled_ms: Option<u64>,
    last: HashMap<DhtKey, u64>,
}

impl Announcer {
    /// An announcer whose keys were last provided at the times in `last` (Unix ms).
    pub fn new(per_hour: u32, last: HashMap<DhtKey, u64>) -> Self {
        Self { per_hour, window: VecDeque::new(), tokens: 0.0, refilled_ms: None, last }
    }

    /// Loads the last provide times from the node database.
    pub fn load(conn: &Connection, per_hour: u32) -> Result<Self> {
        let mut st = conn.prepare("SELECT key, last_ms FROM announced").map_err(db_err)?;
        let rows = st
            .query_map([], |r| Ok((r.get::<_, Vec<u8>>(0)?, r.get::<_, i64>(1)?)))
            .map_err(db_err)?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(db_err)?;
        let last = rows.into_iter().filter_map(|(k, t)| Some((DhtKey(k.try_into().ok()?), t as u64))).collect();
        Ok(Self::new(per_hour, last))
    }

    /// Saves the stops of a step. Its provides are saved once made ([`Announcer::made`]): the step counts them as
    /// provided in memory (for the budget), but a key not yet provided when the node stops is due again after it
    /// starts.
    pub fn save(conn: &Connection, step: &Step) -> Result<()> {
        // One transaction: a step can hold thousands of keys.
        let tx = conn.unchecked_transaction().map_err(db_err)?;
        for k in &step.stop {
            tx.execute("DELETE FROM announced WHERE key = ?1", [k.0.as_slice()]).map_err(db_err)?;
        }
        tx.commit().map_err(db_err)
    }

    /// Saves that the provides of `keys` were made, each at the time of the step that started it (nothing for a key
    /// stopped or forgotten since).
    pub fn made(&self, conn: &Connection, keys: &[DhtKey]) -> Result<()> {
        let tx = conn.unchecked_transaction().map_err(db_err)?;
        for k in keys {
            let Some(t) = self.last.get(k) else { continue };
            tx.execute(
                "INSERT INTO announced (key, last_ms) VALUES (?1, ?2)
                 ON CONFLICT (key) DO UPDATE SET last_ms = excluded.last_ms",
                params![k.0.as_slice(), *t as i64],
            )
            .map_err(db_err)?;
        }
        tx.commit().map_err(db_err)
    }

    /// Forgets that `k` was provided (its provide reached no peer), so that the next step provides it again.
    pub fn forget(&mut self, conn: &Connection, k: &DhtKey) -> Result<()> {
        self.last.remove(k);
        conn.execute("DELETE FROM announced WHERE key = ?1", [k.0.as_slice()]).map_err(db_err)?;
        Ok(())
    }

    fn burst(&self) -> f64 {
        (self.per_hour / 12).max(1) as f64
    }

    /// When each key was last provided.
    pub fn last(&self) -> &HashMap<DhtKey, u64> {
        &self.last
    }

    /// The provides and stops due at `now` for `plan`.
    pub fn step(&mut self, plan: &AnnouncePlan, now: u64) -> Step {
        // Refill.
        let burst = self.burst();
        match self.refilled_ms {
            None => self.tokens = burst,
            Some(t) => {
                let add = now.saturating_sub(t) as f64 * self.per_hour as f64 / HOUR_MS as f64;
                self.tokens = (self.tokens + add).min(burst);
            }
        }
        self.refilled_ms = Some(now);
        while self.window.front().is_some_and(|t| *t + HOUR_MS <= now) {
            self.window.pop_front();
        }
        let kept: HashSet<DhtKey> = plan.kept.iter().map(|(k, _)| *k).collect();
        let mut step = Step::default();
        let mut stop: Vec<DhtKey> = self.last.keys().filter(|k| !kept.contains(k)).copied().collect();
        stop.sort();
        for k in &stop {
            self.last.remove(k);
        }
        step.stop = stop;
        let republish = REPUBLISH.as_millis() as u64;
        // Never-provided keys first, then the longest-unprovided; both in §8 order within.
        let mut due: Vec<(usize, DhtKey, u64)> = plan
            .kept
            .iter()
            .enumerate()
            .filter_map(|(i, (k, _))| match self.last.get(k) {
                None => Some((i, *k, 0)),
                Some(t) if now >= t + republish => Some((i, *k, *t)),
                Some(_) => None,
            })
            .collect();
        due.sort_by_key(|(i, _, t)| (*t != 0, *t, *i));
        for (_, k, _) in due {
            if self.tokens < 1.0 || self.window.len() >= self.per_hour as usize {
                break;
            }
            self.tokens -= 1.0;
            self.window.push_back(now);
            self.last.insert(k, now);
            step.provide.push(k);
        }
        step
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use szn_model::{PublicKey, TocId, VersionId};

    fn mixed() -> Vec<Announce> {
        let mut v = Vec::new();
        for i in 0..5u8 {
            v.push(Announce::Feed { author: PublicKey([100 + i; 32]), class: FeedClass::Other });
        }
        for i in 0..8u8 {
            v.push(Announce::Feed { author: PublicKey([80 + i; 32]), class: FeedClass::Followed });
        }
        for i in 0..30u8 {
            v.push(Announce::Version { id: VersionId([i; 32]), last_used_ms: 1000 + i as u64 * 7 % 30 });
        }
        for i in 0..5u8 {
            v.push(Announce::Toc(TocId([50 + i; 32])));
        }
        v.push(Announce::Feed { author: PublicKey([1; 32]), class: FeedClass::Own });
        v.push(Announce::Mirror);
        // A duplicate key with a worse rank is merged.
        v.push(Announce::Feed { author: PublicKey([1; 32]), class: FeedClass::Other });
        v
    }

    #[test]
    fn plan_order_and_drops() {
        assert_eq!(capacity(2), 44);
        let p = plan(mixed(), 2);
        assert_eq!(p.kept.len(), 44);
        assert_eq!(p.dropped.len(), 6);
        assert_eq!(p.kept[0].1, Announce::Mirror);
        assert!(matches!(p.kept[1].1, Announce::Feed { class: FeedClass::Own, .. }));
        assert!(p.kept[2..7].iter().all(|(_, a)| matches!(a, Announce::Toc(_))));
        let versions: Vec<u64> = p.kept[7..37]
            .iter()
            .map(|(_, a)| match a {
                Announce::Version { last_used_ms, .. } => *last_used_ms,
                other => panic!("{other:?}"),
            })
            .collect();
        assert!(versions.windows(2).all(|w| w[0] >= w[1]), "most recently used first");
        assert!(p.kept[37..].iter().all(|(_, a)| matches!(a, Announce::Feed { class: FeedClass::Followed, .. })));
        // Dropped: the last followed feed, then every other feed.
        assert!(matches!(p.dropped[0].1, Announce::Feed { class: FeedClass::Followed, .. }));
        assert!(p.dropped[1..].iter().all(|(_, a)| matches!(a, Announce::Feed { class: FeedClass::Other, .. })));
        // Budget large enough: nothing dropped. Budget 0: everything dropped.
        assert!(plan(mixed(), 300).dropped.is_empty());
        assert_eq!(plan(mixed(), 0).kept.len(), 0);
    }

    #[test]
    fn rate_spread_and_republish() {
        let per_hour = 12;
        let p = plan(mixed(), per_hour);
        assert_eq!(p.kept.len(), 50);
        let mut a = Announcer::new(per_hour, HashMap::new());
        let start = 1_796_126_400_000u64;
        let mut provides: Vec<(u64, DhtKey)> = Vec::new();
        // Simulate 50 hours with a step a minute.
        for minute in 0..50 * 60 {
            let now = start + minute * 60_000;
            let s = a.step(&p, now);
            assert!(s.stop.is_empty());
            provides.extend(s.provide.into_iter().map(|k| (now, k)));
        }
        // Never more than 12 in any hour.
        for (i, (t, _)) in provides.iter().enumerate() {
            let in_hour = provides[i..].iter().take_while(|(u, _)| *u < t + HOUR_MS).count();
            assert!(in_hour <= 12, "{in_hour} provides in the hour from {t}");
        }
        // Spread: one at the start (burst 1), then one every 5 minutes.
        assert!(provides.windows(2).all(|w| w[1].0 - w[0].0 >= 5 * 60_000));
        // Every kept key was provided, the first ones in §8 order, and each again 22 hours (or a little more) later.
        let first: Vec<DhtKey> = provides.iter().take(50).map(|(_, k)| *k).collect();
        assert_eq!(first, p.kept.iter().map(|(k, _)| *k).collect::<Vec<_>>());
        for (k, _) in &p.kept {
            let times: Vec<u64> = provides.iter().filter(|(_, q)| q == k).map(|(t, _)| *t).collect();
            assert!(times.len() >= 2, "{k:?} provided {} times", times.len());
            for w in times.windows(2) {
                assert!(w[1] - w[0] >= REPUBLISH.as_millis() as u64);
                assert!(w[1] - w[0] <= REPUBLISH.as_millis() as u64 + 6 * HOUR_MS);
            }
        }
    }

    #[test]
    fn drops_stop_and_persist() {
        let dir = tempfile::tempdir().unwrap();
        let conn = crate::records::open_db(&dir.path().join("net.sqlite")).unwrap();
        let mut a = Announcer::load(&conn, 300).unwrap();
        let now = 1_796_126_400_000u64;
        let p = plan(mixed(), 300);
        let s = a.step(&p, now);
        assert_eq!(s.provide.len(), 25, "burst of 300 / 12");
        Announcer::save(&conn, &s).unwrap();
        a.made(&conn, &s.provide).unwrap();
        // The budget shrinks to 1 key per hour, 22 keys: the others are stopped, in key order.
        let small = plan(mixed(), 1);
        let s2 = a.step(&small, now + 1000);
        let kept: HashSet<DhtKey> = small.kept.iter().map(|(k, _)| *k).collect();
        assert!(s2.stop.iter().all(|k| !kept.contains(k)));
        assert_eq!(s2.stop.len(), 25 - s.provide.iter().filter(|k| kept.contains(k)).count());
        Announcer::save(&conn, &s2).unwrap();
        // A restart keeps the times: nothing provided again before 22 hours.
        let mut b = Announcer::load(&conn, 1).unwrap();
        assert_eq!(b.last().len(), a.last().len());
        let s3 = b.step(&small, now + 2000);
        assert!(s3.provide.iter().all(|k| !a.last().contains_key(k)));
    }

    /// A key whose provide reached no peer is forgotten, in memory and on disk, and is due again at the next step.
    #[test]
    fn forget_provides_again() {
        let dir = tempfile::tempdir().unwrap();
        let conn = crate::records::open_db(&dir.path().join("net.sqlite")).unwrap();
        let mut a = Announcer::load(&conn, 300).unwrap();
        let now = 1_796_126_400_000u64;
        let p = plan(mixed(), 300);
        let s = a.step(&p, now);
        Announcer::save(&conn, &s).unwrap();
        a.made(&conn, &s.provide).unwrap();
        let missed = s.provide[3];
        a.forget(&conn, &missed).unwrap();
        assert!(!a.last().contains_key(&missed));
        assert!(!Announcer::load(&conn, 300).unwrap().last().contains_key(&missed));
        // An hour later the bucket is full again: the forgotten key is provided first, as it ranks before the keys
        // never provided.
        let s2 = a.step(&p, now + HOUR_MS);
        assert_eq!(s2.provide[0], missed);
        assert!(s2.provide[1..].iter().all(|k| !s.provide.contains(k)));
    }

    /// A step counts its keys as provided at once for the budget, but saves a key only when its provide is made: a
    /// key still queued or running when the node stops is due again after it starts.
    #[test]
    fn unmade_provides_are_due_after_a_restart() {
        let dir = tempfile::tempdir().unwrap();
        let conn = crate::records::open_db(&dir.path().join("net.sqlite")).unwrap();
        let mut a = Announcer::load(&conn, 300).unwrap();
        let now = 1_796_126_400_000u64;
        let p = plan(mixed(), 300);
        let s = a.step(&p, now);
        Announcer::save(&conn, &s).unwrap();
        let (made, queued) = s.provide.split_at(10);
        a.made(&conn, made).unwrap();
        assert_eq!(a.last().len(), 25, "the budget counts every key of the step");
        let mut b = Announcer::load(&conn, 300).unwrap();
        assert_eq!(b.last().len(), 10);
        assert_eq!(b.last().get(&made[0]), Some(&now));
        let s2 = b.step(&p, now + 2000);
        assert!(queued.iter().all(|k| s2.provide.contains(k)), "the keys not provided at the stop are due");
        assert!(made.iter().all(|k| !s2.provide.contains(k)));
    }
}
