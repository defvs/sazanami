//! SPEC §7 album groups (edges with reasons, unknown authors) and the ranking of versions with its reasons, on
//! hand-made records signed by the entries.json test keys and other test identities.

#![allow(clippy::disallowed_methods, reason = "tests: plain files on the host")]

mod common;

use std::collections::BTreeSet;

use common::*;
use szn_model::conformance::{T0, TestIdentity};
use szn_model::*;
use szn_store::{AuthorClass, EdgeReason, Group, RankReason, RecordFacts};

/// The user (test key 1), followed f1 (test key 3) and f2, trusted t (by f1's `trust`), unknown u, blocked b (by
/// f2's `block`).
struct World {
    s: TestStore,
    me: TestIdentity,
    f1: TestIdentity,
    f2: TestIdentity,
    t: TestIdentity,
    u: TestIdentity,
    b: TestIdentity,
    ts: std::cell::Cell<u64>,
}

impl World {
    fn new() -> Self {
        let s = TestStore::new();
        let w =
            World { s, me: user(), f1: key3(), f2: ident(50), t: ident(51), u: ident(52), b: ident(53), ts: T0.into() };
        for i in [&w.me, &w.f1, &w.f2, &w.t, &w.u, &w.b] {
            w.s.add(&i.device_entry(T0));
        }
        w.s.set_identity(&w.me.key()).unwrap();
        w.s.set_follows(&[w.f1.key(), w.f2.key()]).unwrap();
        w.add(&w.f1, EntryBody::Trust(Trust { key: w.t.key(), note: None }));
        w.add(&w.f2, EntryBody::Block(Block { key: w.b.key(), reason: None }));
        w
    }

    /// Signs with the next timestamp and stores.
    fn add(&self, by: &TestIdentity, body: EntryBody) -> EntryId {
        self.ts.set(self.ts.get() + 1);
        self.s.add(&by.sign(self.ts.get(), body))
    }

    fn rec(&self, by: &TestIdentity, r: Release) -> EntryId {
        self.add(by, release(r))
    }

    fn note(&self, by: &TestIdentity, target: NoteTarget, kind: NoteKind, other: Option<NoteTarget>) -> EntryId {
        self.add(by, EntryBody::Note(Note { target, kind, text: None, fields: None, other }))
    }

    fn group(&self, id: EntryId) -> Group {
        self.s.group(&id).unwrap().unwrap()
    }
}

fn with_ids(mut r: Release, mb: Option<&str>, vgmdb: Option<&str>) -> Release {
    r.ids =
        Some(ReleaseIds { mb_release: mb.map(String::from), mb_release_group: None, vgmdb: vgmdb.map(String::from) });
    r
}

fn members(g: &Group) -> BTreeSet<EntryId> {
    g.members.iter().map(|m| m.entry).collect()
}

fn ids(v: &[EntryId]) -> BTreeSet<EntryId> {
    v.iter().copied().collect()
}

fn ids_v(v: &[VersionId]) -> BTreeSet<VersionId> {
    v.iter().copied().collect()
}

/// Whether the group has an edge between `x` and `y` for this reason.
fn has_edge(g: &Group, x: EntryId, y: EntryId, reason: &EdgeReason) -> bool {
    let (a, b) = if x < y { (x, y) } else { (y, x) };
    g.edges.iter().any(|e| e.a == a && e.b == b && &e.reason == reason)
}

const LBAS: &[u32] = &[0, 3000];

#[test]
fn edges_and_their_reasons() {
    let w = World::new();
    let ra = cd("Album", &[1, 2], LBAS);
    let v12 = ver(&ra);
    let toc = ra.discs[0].cd.as_ref().unwrap().toc_id().unwrap();
    let a = w.rec(&w.me, ra);
    let b = w.rec(&w.t, cd("Album (t)", &[1, 2], LBAS));
    // Same TOC, other audio (another pressing or a rip with another offset).
    let c = w.rec(&w.f2, cd("Album (f2)", &[3, 4], LBAS));
    // A second group by MusicBrainz and VGMdb IDs.
    let d = w.rec(&w.t, with_ids(digital("Album hi-res", &[5, 6]), Some("mb-1"), None));
    let e = w.rec(&w.me, with_ids(digital("Album web", &[7, 8]), Some("mb-1"), Some("v-1")));
    let f = w.rec(&w.f1, with_ids(digital("Album other", &[9]), None, Some("v-1")));
    // A shared pcm_id never groups.
    let h = w.rec(&w.t, digital("Compilation", &[1, 99]));

    let g1 = w.group(a);
    assert_eq!(members(&g1), ids(&[a, b, c]));
    assert!(has_edge(&g1, a, b, &EdgeReason::Version(v12)));
    assert!(has_edge(&g1, a, b, &EdgeReason::Toc(toc)));
    assert!(has_edge(&g1, a, c, &EdgeReason::Toc(toc)));
    assert!(has_edge(&g1, b, c, &EdgeReason::Toc(toc)));
    assert_eq!(g1.edges.len(), 4);
    assert_eq!(w.group(c), g1, "the same group from any member");
    let g2 = w.group(d);
    assert_eq!(members(&g2), ids(&[d, e, f]));
    assert!(has_edge(&g2, d, e, &EdgeReason::MbRelease("mb-1".into())));
    assert!(has_edge(&g2, e, f, &EdgeReason::Vgmdb("v-1".into())));
    assert_eq!(g2.edges.len(), 2);
    assert_eq!(members(&w.group(h)), ids(&[h]));
    assert!(w.group(h).edges.is_empty());

    // A trusted key's `same_release` note joins the two groups (version target, entry other).
    let n = w.note(&w.t, NoteTarget::Version(v12), NoteKind::SameRelease, Some(NoteTarget::Entry(d)));
    let g = w.group(f);
    assert_eq!(members(&g), ids(&[a, b, c, d, e, f]));
    let sr = EdgeReason::SameRelease { note: n, by: w.t.key() };
    assert!(has_edge(&g, a, d, &sr) && has_edge(&g, b, d, &sr));
    // One by an unknown key does nothing; one naming a track joins nothing.
    w.note(&w.u, NoteTarget::Entry(h), NoteKind::SameRelease, Some(NoteTarget::Entry(a)));
    w.note(&w.me, NoteTarget::Track(PcmId([99; 32])), NoteKind::SameRelease, Some(NoteTarget::Entry(a)));
    assert_eq!(members(&w.group(h)), ids(&[h]));
    // Retracting the note splits the groups again.
    w.add(&w.t, EntryBody::Retract(Retract { entry: n }));
    assert_eq!(members(&w.group(a)), ids(&[a, b, c]));
    // A TOC note target joins every record of that TOC.
    w.note(&w.f1, NoteTarget::Toc(toc), NoteKind::SameRelease, Some(NoteTarget::Entry(h)));
    assert_eq!(members(&w.group(h)), ids(&[a, b, c, h]));

    // Records that are not visible take no part: a superseded record leaves the group, a retracted one too.
    let mut newer = cd("Album (t, fixed)", &[1, 2], LBAS);
    newer.supersedes = Some(b);
    let b2 = w.rec(&w.t, newer);
    assert_eq!(members(&w.group(a)), ids(&[a, b2, c, h]));
    assert!(w.s.group(&b).unwrap().is_none());
    w.add(&w.f2, EntryBody::Retract(Retract { entry: c }));
    assert_eq!(members(&w.group(a)), ids(&[a, b2, h]));
}

#[test]
fn unknown_and_blocked_authors() {
    let w = World::new();
    let a = w.rec(&w.me, cd("Album", &[1, 2], LBAS));
    let b = w.rec(&w.t, cd("Album (t)", &[1, 2], LBAS));
    let low = a.min(b);
    let d = w.rec(&w.t, with_ids(digital("Album hi-res", &[5, 6]), Some("mb-1"), None));
    // An unknown record of the same version joins through one edge to the first trusted match (lowest ID).
    let u1 = w.rec(&w.u, cd("Album (u)", &[1, 2], LBAS));
    // Matching two groups (a TOC of the first, the MusicBrainz ID of the second): joins only the first (rule 2
    // comes before rule 3).
    let u2 = w.rec(&w.u, with_ids(cd("Album (u, other rip)", &[60, 61], LBAS), Some("mb-1"), None));
    // Matching nothing trusted: a group of its own, even with another untrusted record of the same version.
    let u3 = w.rec(&w.u, digital("Lonely", &[70, 71]));
    let b1 = w.rec(&w.b, digital("Lonely (b)", &[70, 71]));

    let g = w.group(a);
    assert_eq!(members(&g), ids(&[a, b, u1, u2]));
    let m = |id| g.members.iter().find(|m| m.entry == id).unwrap().clone();
    assert!(m(u1).attached && m(u2).attached && !m(a).attached);
    assert_eq!(m(u1).class, AuthorClass::Unknown);
    assert_eq!(m(a).class, AuthorClass::Own);
    assert_eq!(m(b).class, AuthorClass::Trusted);
    let attached: Vec<_> = g.edges.iter().filter(|e| e.a == u1 || e.b == u1).collect();
    assert_eq!(attached.len(), 1, "one edge");
    assert!(has_edge(&g, u1, low, &EdgeReason::Version(ver(&cd("", &[1, 2], LBAS)))));
    let u2_edges: Vec<_> = g.edges.iter().filter(|e| e.a == u2 || e.b == u2).collect();
    assert_eq!(u2_edges.len(), 1);
    assert!(matches!(u2_edges[0].reason, EdgeReason::Toc(_)));
    // The group seen from the unknown record is the same.
    assert_eq!(w.group(u1), g);
    assert_eq!(members(&w.group(d)), ids(&[d]), "the second group does not get u2");
    assert_eq!(members(&w.group(u3)), ids(&[u3]));
    assert_eq!(members(&w.group(b1)), ids(&[b1]));
    assert_eq!(w.group(b1).members[0].class, AuthorClass::Blocked);
    // A blocked author's record joins like an unknown one's (shown, never used).
    let b2 = w.rec(&w.b, cd("Album (b)", &[1, 2], LBAS));
    let g = w.group(a);
    assert!(members(&g).contains(&b2));
    // Ranking counts only trusted authors.
    let v = g.ranking.iter().find(|r| r.records.contains(&a)).unwrap();
    assert_eq!(v.trusted_authors, 2);
    assert_eq!(ids(&v.records), ids(&[a, b, u1, b2]));
    // Following the unknown author makes its record a full member.
    w.s.follow(&w.u.key()).unwrap();
    let g = w.group(a);
    assert!(!g.members.iter().find(|m| m.entry == u1).unwrap().attached);
    assert_eq!(members(&g), ids(&[a, b, u1, u2, b2, d]), "u2's MusicBrainz ID now joins the second group too");
}

#[test]
fn ranking_order_and_reasons() {
    let w = World::new();
    // Seven versions of one disc, all joined by the TOC.
    let r = |n: u8| cd(&format!("V{n}"), &[n * 2, n * 2 + 1], LBAS);
    let v: Vec<VersionId> = (0..8).map(|n| ver(&r(n))).collect();
    let v1_me = w.rec(&w.me, r(1));
    let _v1_t = w.rec(&w.t, r(1)); // V1: two trusted authors.
    let v2 = w.rec(&w.f2, r(2)); // V2: verified by AccurateRip.
    w.s.set_record_facts(&v2, RecordFacts { accurate_rip: true, ar_unknown: false, log_score: None }).unwrap();
    let v3 = w.rec(&w.t, r(3)); // V3: log score 90.
    w.s.set_record_facts(&v3, RecordFacts { accurate_rip: false, ar_unknown: false, log_score: Some(90) }).unwrap();
    let v7 = w.rec(&w.f1, r(7)); // V7: log score 80.
    w.s.set_record_facts(&v7, RecordFacts { accurate_rip: false, ar_unknown: false, log_score: Some(80) }).unwrap();
    let v4 = w.rec(&w.f2, r(4)); // V4: a followed key's bad_rip.
    let bad = w.note(&w.f1, NoteTarget::Entry(v4), NoteKind::BadRip, None);
    let v5 = w.rec(&w.u, r(5)); // V5: unknown author claiming a perfect log: not used.
    w.s.set_record_facts(&v5, RecordFacts { accurate_rip: true, ar_unknown: false, log_score: Some(100) }).unwrap();
    let _v6 = w.rec(&w.t, r(6)); // V6: a followed key's preferred.
    let pref = w.note(&w.f2, NoteTarget::Version(v[6]), NoteKind::Preferred, None);

    let order = |g: &Group| g.ranking.iter().map(|x| x.version).collect::<Vec<_>>();
    let g = w.group(v1_me);
    assert_eq!(order(&g), [v[6], v[2], v[1], v[3], v[7], v[5], v[4]]);
    let reasons = |g: &Group, n: usize| g.ranking.iter().find(|x| x.version == v[n]).unwrap().reasons.clone();
    assert_eq!(reasons(&g, 6), [RankReason::Preferred { by: w.f2.key(), note: pref }, RankReason::TrustedAuthors(1)]);
    assert_eq!(reasons(&g, 2), [RankReason::Verified { from_audio: false }, RankReason::TrustedAuthors(1)]);
    assert_eq!(reasons(&g, 1), [RankReason::TrustedAuthors(2)]);
    assert_eq!(reasons(&g, 3), [RankReason::TrustedAuthors(1), RankReason::LogScore { score: 90, from_audio: false }]);
    assert_eq!(reasons(&g, 5), [RankReason::TrustedAuthors(0)]);
    assert_eq!(reasons(&g, 4), [RankReason::BadRip { by: w.f1.key(), note: bad }, RankReason::TrustedAuthors(1)]);
    assert!(g.ranking.last().unwrap().flagged);

    // Conflicts: f1 (higher priority) says bad_rip on V6, f2 said preferred: f1 wins.
    let bad6 = w.note(&w.f1, NoteTarget::Track(PcmId([12; 32])), NoteKind::BadRip, None);
    let g = w.group(v1_me);
    assert!(g.ranking.iter().find(|x| x.version == v[6]).unwrap().flagged);
    assert_eq!(ids_v(&order(&g)[5..]), ids_v(&[v[4], v[6]]), "two flagged at the bottom");
    assert_eq!(reasons(&g, 6)[0], RankReason::BadRip { by: w.f1.key(), note: bad6 });
    // The user (first in priority) prefers V6: the user wins.
    let mine = w.note(&w.me, NoteTarget::Version(v[6]), NoteKind::Preferred, None);
    let g = w.group(v1_me);
    assert_eq!(order(&g)[0], v[6]);
    assert_eq!(reasons(&g, 6)[0], RankReason::Preferred { by: w.me.key(), note: mine });
    // Per key, only its latest note counts: f1 now prefers V4.
    let later = w.note(&w.f1, NoteTarget::Version(v[4]), NoteKind::Preferred, None);
    let g = w.group(v1_me);
    assert_eq!(ids_v(&order(&g)[..2]), ids_v(&[v[6], v[4]]), "two preferred at the top");
    assert_eq!(reasons(&g, 4)[0], RankReason::Preferred { by: w.f1.key(), note: later });
    // Retracting it brings the older bad_rip back.
    w.add(&w.f1, EntryBody::Retract(Retract { entry: later }));
    assert_eq!(*order(&w.group(v1_me)).last().unwrap(), v[4]);
    // Notes from a trusted, not followed, key are never applied.
    w.note(&w.t, NoteTarget::Version(v[5]), NoteKind::Preferred, None);
    assert_eq!(order(&w.group(v1_me))[1..4], [v[2], v[1], v[3]]);

    // The user's own audio replaces the records' claims: V3 verified from audio, V2 no longer.
    w.s.set_version_facts(&v[3], Some(RecordFacts { accurate_rip: true, ar_unknown: false, log_score: Some(70) }))
        .unwrap();
    w.s.set_version_facts(&v[2], Some(RecordFacts { accurate_rip: false, ar_unknown: false, log_score: None }))
        .unwrap();
    let g = w.group(v1_me);
    assert_eq!(order(&g)[1..5], [v[3], v[1], v[7], v[2]]);
    assert_eq!(
        reasons(&g, 3),
        [
            RankReason::Verified { from_audio: true },
            RankReason::TrustedAuthors(1),
            RankReason::LogScore { score: 70, from_audio: true }
        ]
    );
    w.s.set_version_facts(&v[2], None).unwrap();
    assert_eq!(order(&w.group(v1_me))[1..3], [v[3], v[2]], "both verified, one author each: the log score decides");
}

// DATA-9.
/// An AccurateRip result the node could not get is stored as not known yet: it reads back as such and ranks as not
/// verified, the record is listed to be asked again, and only a result not known yet is set later.
#[test]
fn accuraterip_not_known_yet() {
    let w = World::new();
    let r = |n: u8| cd(&format!("V{n}"), &[n * 2, n * 2 + 1], LBAS);
    let (a, b) = (w.rec(&w.me, r(1)), w.rec(&w.f1, r(2)));
    let facts = |accurate_rip, ar_unknown| RecordFacts { accurate_rip, ar_unknown, log_score: Some(90) };
    w.s.set_record_facts(&a, facts(false, true)).unwrap();
    w.s.set_record_facts(&b, facts(false, false)).unwrap();
    let stored = |id: EntryId, n: u8| w.s.facts_of(&id, &ver(&r(n))).unwrap().unwrap();
    assert_eq!(stored(a, 1), facts(false, true));
    let verified = |n: u8| w.group(a).ranking.iter().find(|x| x.version == ver(&r(n))).unwrap().verified;
    assert!(!verified(1));
    let authors = [w.me.key(), w.f1.key()];
    assert_eq!(w.s.records_ar_unknown(&authors, 10).unwrap(), [a]);

    w.s.set_record_ar(&a, true).unwrap();
    w.s.set_record_ar(&b, true).unwrap();
    assert_eq!(stored(a, 1), facts(true, false));
    assert_eq!(stored(b, 2), facts(false, false), "a known result is left as it is");
    assert!(verified(1));
    assert!(w.s.records_ar_unknown(&authors, 10).unwrap().is_empty());
    w.s.set_record_ar(&a, false).unwrap();
    assert_eq!(stored(a, 1), facts(true, false));

    // The node's own audio, the same way.
    w.s.set_version_facts(&ver(&r(1)), Some(facts(false, true))).unwrap();
    assert_eq!(w.s.facts_of(&EntryId([9; 32]), &ver(&r(1))).unwrap(), Some(facts(false, true)));
    assert!(!verified(1));
}

/// Another identity of the node counts as followed in groups and ranking (SPEC §6, §7), right after the main one:
/// its records are trusted authors, its `same_release` notes join groups, and its notes apply over every followed
/// key's but the main identity's.
#[test]
fn other_identity_of_the_node() {
    let w = World::new();
    let group = ident(54);
    w.s.add(&group.device_entry(T0));
    w.s.add_identity(&group.key()).unwrap();
    let r = |n: u8| cd(&format!("V{n}"), &[n * 2 + 10, n * 2 + 11], LBAS);
    let v: Vec<VersionId> = (0..3).map(|n| ver(&r(n))).collect();
    let v0 = w.rec(&group, r(0));
    let _v1 = w.rec(&w.f1, r(1));
    let _v2 = w.rec(&w.f1, r(2));
    let g = w.group(v0);
    assert_eq!(g.members.iter().find(|m| m.entry == v0).unwrap().class, AuthorClass::Followed);
    assert!(!g.members.iter().any(|m| m.attached));
    let reasons = |g: &Group, n: usize| g.ranking.iter().find(|x| x.version == v[n]).unwrap().reasons.clone();
    assert_eq!(reasons(&g, 0), [RankReason::TrustedAuthors(1)]);

    // A `same_release` note by the group joins another album.
    let other = w.rec(&w.t, digital("Album web", &[40, 41]));
    let sr = w.note(&group, NoteTarget::Version(v[0]), NoteKind::SameRelease, Some(NoteTarget::Entry(other)));
    let g = w.group(v0);
    assert!(members(&g).contains(&other));
    assert!(g.edges.iter().any(|e| e.reason == EdgeReason::SameRelease { note: sr, by: group.key() }));

    // The group's notes beat f1's, the main identity's beat the group's.
    w.note(&w.f1, NoteTarget::Version(v[1]), NoteKind::Preferred, None);
    let bad = w.note(&group, NoteTarget::Version(v[1]), NoteKind::BadRip, None);
    let pref = w.note(&group, NoteTarget::Version(v[2]), NoteKind::Preferred, None);
    let g = w.group(v0);
    assert_eq!(g.ranking[0].version, v[2]);
    assert_eq!(reasons(&g, 2)[0], RankReason::Preferred { by: group.key(), note: pref });
    assert_eq!(g.ranking.last().unwrap().version, v[1]);
    assert_eq!(reasons(&g, 1)[0], RankReason::BadRip { by: group.key(), note: bad });
    let mine = w.note(&w.me, NoteTarget::Version(v[1]), NoteKind::Preferred, None);
    let g = w.group(v0);
    assert_eq!(reasons(&g, 1)[0], RankReason::Preferred { by: w.me.key(), note: mine });
}

#[test]
fn note_decisions_and_views() {
    let w = World::new();
    let a = w.rec(&w.me, cd("Album", &[1, 2], LBAS));
    let va = ver(&cd("", &[1, 2], LBAS));
    let n = w.note(&w.f2, NoteTarget::Entry(a), NoteKind::BadRip, None);
    let d = w.s.note_decisions(&[va, VersionId([0; 32])]).unwrap();
    assert_eq!(d.len(), 1);
    assert_eq!(d[&va], (w.f2.key(), n, true));
    // A non-visible record has no group.
    assert!(w.s.group(&n).unwrap().is_none());
    assert!(w.s.group(&EntryId([1; 32])).unwrap().is_none());
    assert_eq!(w.s.active_registers(&w.f1.key(), false).unwrap(), [w.t.key()]);
    assert_eq!(w.s.active_registers(&w.f2.key(), true).unwrap(), [w.b.key()]);
}
