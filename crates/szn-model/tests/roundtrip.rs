//! Property tests: random entries survive encode → decode → encode unchanged, random CBOR values round-trip through
//! the strict decoder, and any bytes the strict decoder accepts re-encode to themselves.

#![allow(clippy::disallowed_methods, reason = "tests: plain files on the host")]

use std::collections::BTreeMap;

use proptest::collection::{btree_map, vec};
use proptest::option;
use proptest::prelude::*;
use szn_model::cbor::{self, Value};
use szn_model::*;

fn b32() -> impl Strategy<Value = [u8; 32]> {
    any::<[u8; 32]>()
}

fn txt() -> impl Strategy<Value = String> {
    prop_oneof![".{0,12}", "[a-zA-Z0-9 ]{0,40}", Just(String::new())]
}

fn otxt() -> impl Strategy<Value = Option<String>> {
    option::of(txt())
}

fn key() -> impl Strategy<Value = PublicKey> {
    b32().prop_map(PublicKey)
}

fn target() -> impl Strategy<Value = NoteTarget> {
    prop_oneof![
        b32().prop_map(|b| NoteTarget::Entry(EntryId(b))),
        b32().prop_map(|b| NoteTarget::Version(VersionId(b))),
        b32().prop_map(|b| NoteTarget::Track(PcmId(b))),
        b32().prop_map(|b| NoteTarget::Toc(TocId(b))),
    ]
}

fn note() -> BoxedStrategy<Note> {
    let kind = prop_oneof![
        Just(NoteKind::Preferred),
        Just(NoteKind::BadRip),
        Just(NoteKind::Metadata),
        Just(NoteKind::SameRelease),
        Just(NoteKind::Comment),
    ];
    let fields = option::of(btree_map("[A-Z]{1,12}", txt(), 0..4));
    (target(), kind, otxt(), fields, option::of(target()))
        .prop_map(|(target, kind, text, fields, other)| Note { target, kind, text, fields, other })
        .boxed()
}

fn track() -> BoxedStrategy<Track> {
    let cd = (option::of(any::<u32>()), option::of(any::<u32>()), option::of(any::<u32>()), option::of(any::<u32>()));
    let orig = option::of((any::<u64>(), b32()).prop_map(|(size, blake3)| OrigFile { size, blake3 }));
    ((any::<u32>(), b32(), any::<u32>(), any::<u16>(), any::<u16>(), any::<u64>()), (otxt(), otxt(), otxt(), orig), cd)
        .prop_map(|((n, p, rate, bits, channels, frames), (title, artist, path, orig), (a, b, c, d))| Track {
            n,
            pcm_id: PcmId(p),
            rate,
            bits,
            channels,
            frames,
            title,
            artist,
            path,
            orig,
            crc32: a,
            crc32_skip_zero: b,
            ar1: c,
            ar2: d,
        })
        .boxed()
}

fn cd_disc() -> BoxedStrategy<CdDisc> {
    let toc =
        vec((any::<u8>(), any::<u32>(), any::<bool>()).prop_map(|(n, lba, audio)| TocEntry { n, lba, audio }), 0..5);
    let layout = prop_oneof![Just(DiscLayout::Tracks), Just(DiscLayout::Image)];
    (toc, any::<u32>(), layout, otxt(), otxt(), option::of(any::<i32>()), otxt())
        .prop_map(|(toc, leadout, layout, software, drive, read_offset, gap_mode)| CdDisc {
            toc,
            leadout,
            layout,
            software,
            drive,
            read_offset,
            gap_mode,
        })
        .boxed()
}

fn release() -> BoxedStrategy<Release> {
    let kind = prop_oneof![
        Just(ReleaseKind::Cd),
        Just(ReleaseKind::Digital),
        Just(ReleaseKind::Vinyl),
        Just(ReleaseKind::Cassette),
        Just(ReleaseKind::Other),
    ];
    let role = prop_oneof![
        Just(FileRole::Log),
        Just(FileRole::Cue),
        Just(FileRole::Playlist),
        Just(FileRole::Cover),
        Just(FileRole::Scan),
        Just(FileRole::Booklet),
        Just(FileRole::Tags),
        Just(FileRole::Thumb),
        Just(FileRole::Other),
    ];
    let file = (otxt(), role, option::of(any::<u32>()), b32(), any::<u64>())
        .prop_map(|(path, role, disc, b, size)| ReleaseFile { path, role, disc, blob: BlobHash(b), size });
    let disc =
        (any::<u32>(), option::of(cd_disc()), vec(track(), 0..3)).prop_map(|(n, cd, tracks)| Disc { n, cd, tracks });
    let ids = option::of((otxt(), otxt(), otxt()).prop_map(|(a, b, c)| ReleaseIds {
        mb_release: a,
        mb_release_group: b,
        vgmdb: c,
    }));
    let digital = option::of((txt(), otxt(), any::<bool>()).prop_map(|(store, url, as_downloaded)| Digital {
        store,
        url,
        as_downloaded,
    }));
    let container = option::of((txt(), otxt()).prop_map(|(zip, root)| Container { zip, root }));
    (
        (kind, txt(), container, txt(), txt(), otxt(), otxt()),
        (otxt(), otxt(), otxt(), otxt(), ids, otxt(), otxt()),
        (digital, vec(disc, 0..3), vec(file, 0..4), option::of(b32())),
    )
        .prop_map(
            |(
                (kind, folder, container, title, artist, title_latin, artist_latin),
                (catalog, event, label, date, ids, claimed_ripper, comment),
                (digital, discs, files, supersedes),
            )| Release {
                kind,
                folder,
                container,
                title,
                artist,
                title_latin,
                artist_latin,
                catalog,
                event,
                label,
                date,
                ids,
                claimed_ripper,
                comment,
                digital,
                discs,
                files,
                supersedes: supersedes.map(EntryId),
            },
        )
        .boxed()
}

fn body() -> BoxedStrategy<EntryBody> {
    prop_oneof![
        (key(), otxt()).prop_map(|(key, label)| EntryBody::Device(Device { key, label })),
        (key(), option::of(vec(b32(), 0..4)), option::of(b32())).prop_map(|(key, keep, blob)| EntryBody::Revoke(
            Revoke { key, keep: keep.map(|k| k.into_iter().map(EntryId).collect()), keep_blob: blob.map(BlobHash) }
        )),
        (txt(), otxt(), option::of(b32())).prop_map(|(name, about, avatar)| EntryBody::Profile(Profile {
            name,
            about,
            avatar: avatar.map(BlobHash)
        })),
        release().prop_map(|r| EntryBody::Release(Box::new(r))),
        (key(), otxt()).prop_map(|(key, note)| EntryBody::Trust(Trust { key, note })),
        key().prop_map(|key| EntryBody::Untrust(KeyTarget { key })),
        (key(), otxt()).prop_map(|(key, reason)| EntryBody::Block(Block { key, reason })),
        key().prop_map(|key| EntryBody::Unblock(KeyTarget { key })),
        note().prop_map(EntryBody::Note),
        b32().prop_map(|b| EntryBody::Retract(Retract { entry: EntryId(b) })),
    ]
    .boxed()
}

fn entry() -> BoxedStrategy<Entry> {
    (key(), key(), any::<u64>(), body())
        .prop_map(|(author, signer, ts, body)| Entry { v: 1, author, signer, ts, body })
        .boxed()
}

fn value() -> impl Strategy<Value = Value> {
    let leaf = prop_oneof![
        any::<u64>().prop_map(Value::Uint),
        any::<u64>().prop_map(Value::Nint),
        vec(any::<u8>(), 0..40).prop_map(Value::Bytes),
        ".{0,20}".prop_map(Value::Text),
        any::<bool>().prop_map(Value::Bool),
    ];
    leaf.prop_recursive(6, 64, 6, |inner| {
        prop_oneof![
            vec(inner.clone(), 0..6).prop_map(Value::Array),
            btree_map(".{0,8}", inner, 0..6).prop_map(|m: BTreeMap<String, Value>| Value::Map(m.into_iter().collect())),
        ]
    })
}

/// Map keys in the order the strict decoder returns them: by their encodings.
fn sorted(v: Value) -> Value {
    match v {
        Value::Array(a) => Value::Array(a.into_iter().map(sorted).collect()),
        Value::Map(mut m) => {
            m.sort_by(|(a, _), (b, _)| a.len().cmp(&b.len()).then_with(|| a.cmp(b)));
            Value::Map(m.into_iter().map(|(k, v)| (k, sorted(v))).collect())
        }
        v => v,
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(2000))]

    #[test]
    fn entries_round_trip(e in entry()) {
        let bytes = e.encode().unwrap();
        let back = decode_entry(&bytes).unwrap();
        prop_assert_eq!(&back, &e);
        prop_assert_eq!(back.encode().unwrap(), bytes);
    }

    #[test]
    fn values_round_trip(v in value()) {
        let bytes = cbor::encode(&v);
        let back = cbor::decode_strict(&bytes).unwrap();
        prop_assert_eq!(&back, &sorted(v));
        prop_assert_eq!(cbor::encode(&back), bytes);
    }

    #[test]
    fn accepted_bytes_re_encode(v in value(), cut in any::<prop::sample::Index>(), byte in any::<u8>()) {
        // Mutated encodings: whatever the strict decoder accepts is canonical.
        let mut bytes = cbor::encode(&v);
        let i = cut.index(bytes.len());
        bytes[i] = byte;
        if let Ok(back) = cbor::decode_strict(&bytes) {
            prop_assert_eq!(cbor::encode(&back), bytes);
        }
    }

    #[test]
    fn tags_and_keep_lists_round_trip(ids in vec(b32(), 0..20), comments in vec(vec(any::<u8>(), 0..30), 0..5)) {
        let ids: Vec<EntryId> = ids.into_iter().map(EntryId).collect();
        let keep = codec::encode_keep_list(&ids);
        prop_assert_eq!(codec::decode_keep_list(&keep).unwrap(), ids);
        let tags = TagsSnapshot { v: 1, files: vec![TagsFile {
            path: Some("a.flac".into()), disc: None, n: Some(1), vendor: vec![1, 2], comments,
            pictures: vec![], cuesheet: Some(vec![0; 3]),
        }] };
        let b = tags.to_cbor();
        prop_assert_eq!(TagsSnapshot::from_cbor(&b).unwrap().to_cbor(), b);
    }
}
