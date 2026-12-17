//! SPEC §11 search: FTS5 trigram `MATCH` for queries of 3 or more characters after normalisation, `LIKE` for
//! shorter ones; Japanese in hiragana or katakana, full- or half-width; Latin titles; the order by author class.
//!
//! The titles here are made up. `owner_sample_titles` also reads the track names of the ZIPs in
//! /workspace/sazanami/samples in place (nothing from them is committed) and skips when they are absent.

#![allow(clippy::disallowed_methods, reason = "tests: plain files on the host")]

mod common;

use std::path::Path;

use common::*;
use szn_model::conformance::{T0, TestIdentity, id_of, test_release};
use szn_model::search::normalise;
use szn_model::*;
use szn_store::AuthorClass;

fn titled(album: &str, tracks: &[&str], n: u8) -> Release {
    let mut r = test_release(album, &pcm(&[n, n + 1]), None, &[]);
    r.discs[0].tracks.truncate(1);
    let first = r.discs[0].tracks[0].clone();
    r.discs[0].tracks = tracks
        .iter()
        .enumerate()
        .map(|(i, t)| Track {
            n: i as u32 + 1,
            pcm_id: PcmId([n.wrapping_add(i as u8); 32]),
            title: Some(t.to_string()),
            path: Some(format!("{:03}.flac", i + 1)),
            ..first.clone()
        })
        .collect();
    r
}

fn found(s: &TestStore, q: &str) -> Vec<String> {
    s.search(q, 100).unwrap().into_iter().map(|h| h.title).collect()
}

#[test]
fn japanese_and_latin() {
    let s = TestStore::new();
    let a = ident(60);
    s.add(&a.device_entry(T0));
    let add = |album: &str, tracks: &[&str], n: u8| s.add(&a.sign(T0 + n as u64, release(titled(album, tracks, n))));
    add("ひかりのうた", &["はじまり"], 10);
    add("ソラノカケラ", &["カゼノオト"], 20);
    add("ｱｵｲﾄﾘ", &["ﾐｽﾞｳﾐ"], 30);
    add("東京ジャズ２０２６", &["夜明け〜朝"], 40);
    add("Midnight Express", &["Ｆｕｌｌ Ｗｉｄｔｈ ＴＲＡＣＫ"], 50);
    add("Straße 100%", &["under_score"], 60);

    let one = |q: &str, title: &str| assert_eq!(found(&s, q), [title], "query {q:?}");
    // Hiragana query, katakana title and the reverse; 3+ characters (MATCH) and 2 (LIKE).
    one("ソラノ", "ソラノカケラ");
    one("そらの", "ソラノカケラ");
    one("そら", "ソラノカケラ");
    one("ヒカリ", "ひかりのうた");
    one("ひか", "ひかりのうた");
    one("ハジ", "ひかりのうた");
    one("かぜ", "ソラノカケラ");
    // Half-width katakana in the title or the query.
    one("あおいとり", "ｱｵｲﾄﾘ");
    one("アオ", "ｱｵｲﾄﾘ");
    one("ﾐｽﾞ", "ｱｵｲﾄﾘ");
    one("ｶｾﾞﾉｵﾄ", "ソラノカケラ");
    one("ｶｾﾞ", "ソラノカケラ");
    // Full-width digits and Latin, and the wave dash.
    one("ジャズ2026", "東京ジャズ２０２６");
    one("２０２６", "東京ジャズ２０２６");
    one("夜明け~朝", "東京ジャズ２０２６");
    one("け～", "東京ジャズ２０２６");
    one("full width", "Midnight Express");
    one("ｔｒａｃｋ", "Midnight Express");
    // One character, kanji.
    one("朝", "東京ジャズ２０２６");
    one("東京", "東京ジャズ２０２６");
    // Latin: case folding, short and long.
    one("MIDNIGHT", "Midnight Express");
    one("ex", "Midnight Express");
    one("strasse", "Straße 100%");
    // LIKE and MATCH special characters are taken literally.
    one("0%", "Straße 100%");
    one("%", "Straße 100%");
    one("_s", "Straße 100%");
    assert!(found(&s, "a\"b").is_empty());
    assert!(found(&s, "\"").is_empty());
    assert!(found(&s, "AND").is_empty());
    assert!(found(&s, "NOT ひかり").is_empty());
    // Nothing for an empty query or one of spaces; no match across fields.
    assert!(found(&s, "").is_empty());
    assert!(found(&s, "   ").is_empty());
    assert!(found(&s, "うたはじ").is_empty(), "album and track title are separate fields");
    assert_eq!(found(&s, "artist").len(), 6);
}

#[test]
fn order_and_visibility() {
    let s = TestStore::new();
    let me = user();
    let f = key3();
    let t = ident(61);
    let u = ident(62);
    let b = ident(63);
    for i in [&me, &f, &t, &u, &b] {
        s.add(&i.device_entry(T0));
    }
    s.set_identity(&me.key()).unwrap();
    s.follow(&f.key()).unwrap();
    s.add(&f.sign(T0 + 1, EntryBody::Trust(Trust { key: t.key(), note: None })));
    s.add(&f.sign(T0 + 1, EntryBody::Block(Block { key: b.key(), reason: None })));
    let rec = |by: &TestIdentity, title: &str, n: u8| s.add(&by.sign(T0 + 2, release(digital(title, &[n]))));
    rec(&b, "Song A", 1);
    rec(&u, "Song B", 2);
    rec(&t, "Song C", 3);
    rec(&f, "Song D", 4);
    rec(&me, "Song E", 5);
    let gone = rec(&me, "Song F", 6);
    s.add(&me.sign(T0 + 3, EntryBody::Retract(Retract { entry: gone })));
    let old = rec(&t, "Song G", 7);
    let mut newer = digital("Song H", &[7]);
    newer.supersedes = Some(old);
    s.add(&t.sign(T0 + 4, release(newer)));

    let hits = s.search("song", 100).unwrap();
    let got: Vec<(&str, AuthorClass)> = hits.iter().map(|h| (h.title.as_str(), h.class)).collect();
    assert_eq!(
        got,
        [
            ("Song D", AuthorClass::Followed),
            ("Song E", AuthorClass::Own),
            ("Song C", AuthorClass::Trusted),
            ("Song H", AuthorClass::Trusted),
            ("Song B", AuthorClass::Unknown),
            ("Song A", AuthorClass::Blocked),
        ]
    );
    assert_eq!(s.search("song", 2).unwrap().len(), 2);
    let h = &hits[0];
    assert_eq!(h.author, f.key());
    assert_eq!(h.version, ver(&digital("", &[4])));
    assert_eq!(h.artist, "Artist");
    // Entries waiting for their device are not found until it arrives.
    let late = ident(64);
    let r = late.sign(T0 + 5, release(digital("Song late", &[9])));
    s.insert(&r).unwrap();
    assert!(found(&s, "late").is_empty());
    s.add(&late.device_entry(T0));
    assert_eq!(found(&s, "late"), ["Song late"]);
    assert_eq!(s.search("late", 5).unwrap()[0].entry, id_of(&r));
}

/// Track names of the ZIPs in the owner's samples (UTF-8 names only), read from the central directory in place.
fn zip_names(path: &Path) -> Option<Vec<String>> {
    use std::io::{Read, Seek, SeekFrom};
    let mut f = std::fs::File::open(path).ok()?;
    let len = f.metadata().ok()?.len();
    let tail = len.min(66_000 + 22);
    f.seek(SeekFrom::Start(len - tail)).ok()?;
    let mut buf = Vec::new();
    f.read_to_end(&mut buf).ok()?;
    let eocd = (0..=buf.len().checked_sub(22)?).rev().find(|&i| buf[i..i + 4] == [0x50, 0x4b, 0x05, 0x06])?;
    let le32 = |b: &[u8], i: usize| u32::from_le_bytes(b[i..i + 4].try_into().unwrap()) as usize;
    let le16 = |b: &[u8], i: usize| u16::from_le_bytes(b[i..i + 2].try_into().unwrap()) as usize;
    let (size, offset) = (le32(&buf, eocd + 12), le32(&buf, eocd + 16));
    let mut cd = vec![0; size];
    f.seek(SeekFrom::Start(offset as u64)).ok()?;
    f.read_exact(&mut cd).ok()?;
    let mut names = Vec::new();
    let mut i = 0;
    while i + 46 <= cd.len() && cd[i..i + 4] == [0x50, 0x4b, 0x01, 0x02] {
        let (n, x, c) = (le16(&cd, i + 28), le16(&cd, i + 30), le16(&cd, i + 32));
        if let Ok(name) = std::str::from_utf8(&cd[i + 46..i + 46 + n]) {
            names.push(name.to_string());
        }
        i += 46 + n + x + c;
    }
    Some(names)
}

/// Katakana to hiragana (the reverse of normalisation step 3).
fn hiragana(s: &str) -> String {
    s.chars()
        .map(|c| if ('\u{30a1}'..='\u{30f6}').contains(&c) { char::from_u32(c as u32 - 0x60).unwrap() } else { c })
        .collect()
}

/// ASCII letters and digits to their full-width forms.
fn full_width(s: &str) -> String {
    s.chars().map(|c| if c.is_ascii_alphanumeric() { char::from_u32(c as u32 + 0xfee0).unwrap() } else { c }).collect()
}

#[test]
fn owner_sample_titles() {
    let root = Path::new("/workspace/sazanami/samples");
    let mut zips: Vec<_> = ["cd", "digital"]
        .iter()
        .filter_map(|d| std::fs::read_dir(root.join(d)).ok())
        .flatten()
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|e| e == "zip"))
        .collect();
    zips.sort();
    if zips.is_empty() {
        eprintln!("no samples, skipped");
        return;
    }
    let s = TestStore::new();
    let a = ident(65);
    s.add(&a.device_entry(T0));
    let mut albums = Vec::new();
    for (k, z) in zips.iter().enumerate() {
        let Some(names) = zip_names(z) else { continue };
        let tracks: Vec<String> = names
            .iter()
            .filter(|n| n.ends_with(".flac"))
            .map(|n| {
                let base = n.rsplit('/').next().unwrap().trim_end_matches(".flac");
                base.split_once(" - ")
                    .filter(|(num, _)| num.chars().all(|c| c.is_ascii_digit()))
                    .map_or(base, |(_, t)| t)
                    .to_string()
            })
            .collect();
        if tracks.is_empty() || tracks.len() > 200 {
            continue;
        }
        let album = z.file_stem().unwrap().to_string_lossy().to_string();
        let refs: Vec<&str> = tracks.iter().map(String::as_str).collect();
        let id = s.add(&a.sign(T0 + 1 + k as u64, release(titled(&album, &refs, (k as u8) * 20 + 1))));
        albums.push((id, album, tracks));
    }
    assert!(!albums.is_empty());
    let mut checked = 0;
    for (id, album, tracks) in &albums {
        for t in tracks.iter().chain([album]) {
            let n = normalise(t);
            let chars: Vec<char> = n.chars().collect();
            let mut queries = vec![t.clone(), hiragana(t), full_width(t), t.to_uppercase()];
            // A 2-character (LIKE) and a 3-character (MATCH) piece from the middle, without spaces.
            for len in [1, 2, 3, 5] {
                let ws: Vec<&[char]> = chars
                    .windows(len)
                    .filter(|w| !w.contains(&' ') && w.iter().any(|c| !c.is_ascii_punctuation()))
                    .collect();
                if let Some(w) = ws.get(ws.len() / 2) {
                    queries.push(w.iter().collect());
                }
            }
            for q in queries {
                let hits = s.search(&q, 1000).unwrap();
                assert!(hits.iter().any(|h| h.entry == *id), "{q:?} does not find the record of {t:?}");
                checked += 1;
            }
        }
    }
    eprintln!("{} sample albums, {checked} queries", albums.len());
}
