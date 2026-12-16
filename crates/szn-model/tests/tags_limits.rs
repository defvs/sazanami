//! The limits on tags snapshot blobs (SPEC §5): their size and their number of CBOR items.

#![allow(clippy::disallowed_methods, reason = "tests: plain files on the host")]

use szn_model::{TAGS_SNAPSHOT_ITEMS, TAGS_SNAPSHOT_MAX, TagsFile, TagsSnapshot};

fn file(comments: Vec<Vec<u8>>) -> TagsFile {
    TagsFile {
        path: Some("01.flac".into()),
        disc: None,
        n: None,
        vendor: b"reference libFLAC 1.4.3 20230623".to_vec(),
        comments,
        pictures: Vec::new(),
        cuesheet: None,
    }
}

/// Security review M6: a tags snapshot blob over the size limit is refused before it is decoded, and one of many tiny
/// items (16 MiB of them took 31 times their size in memory) stops at the item limit, before their memory is taken;
/// a snapshot of large comments up to the size limit, and one of many files, are read.
#[test]
fn snapshot_size_and_items_are_capped() {
    let over = vec![0u8; TAGS_SNAPSHOT_MAX as usize + 1];
    let e = TagsSnapshot::from_cbor(&over).unwrap_err().to_string();
    assert!(e.contains("over the limit"), "{e}");

    // An array of empty arrays filling the size limit: refused for its items.
    let n = TAGS_SNAPSHOT_MAX as usize - 5;
    let mut bomb = Vec::with_capacity(n + 5);
    bomb.push(0x9a);
    bomb.extend_from_slice(&(n as u32).to_be_bytes());
    bomb.resize(n + 5, 0x80);
    let e = TagsSnapshot::from_cbor(&bomb).unwrap_err().to_string();
    assert!(e.contains("CBOR items"), "{e}");

    // Large comments (a picture kept as text, lyrics) up to the size limit are read.
    let big = TagsSnapshot { v: 1, files: vec![file(vec![[b"LYRICS=".as_slice(), &vec![b'a'; 15 << 20]].concat()])] };
    let b = big.to_cbor();
    assert!(b.len() as u64 <= TAGS_SNAPSHOT_MAX);
    assert_eq!(TagsSnapshot::from_cbor(&b).unwrap(), big);

    // A box set of 2,000 files with 30 comments each is far below the item limit.
    let comments: Vec<Vec<u8>> = (0..30).map(|i| format!("COMMENT{i}=value").into_bytes()).collect();
    let many = TagsSnapshot { v: 1, files: (0..2000).map(|_| file(comments.clone())).collect() };
    const { assert!(2000 * (30 + 11) < TAGS_SNAPSHOT_ITEMS) };
    assert_eq!(TagsSnapshot::from_cbor(&many.to_cbor()).unwrap(), many);
}
