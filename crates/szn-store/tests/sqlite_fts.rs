//! Proves the pinned rusqlite (bundled SQLite) has what SPEC §11 needs: FTS5 with the trigram tokenizer, trigram
//! `MATCH` for queries of 3 or more characters, and `LIKE` for shorter ones. The database lives in the system temp
//! dir (local disk), never under /workspace.

#![allow(clippy::disallowed_methods, reason = "tests: plain files on the host")]

use rusqlite::Connection;

#[test]
fn fts5_trigram() {
    let dir = tempfile::tempdir().unwrap();
    let db = Connection::open(dir.path().join("t.sqlite")).unwrap();
    db.execute_batch(
        "PRAGMA journal_mode = WAL;
         CREATE VIRTUAL TABLE search USING fts5(norm, tokenize = 'trigram');
         INSERT INTO search(norm) VALUES ('テストアルバム'), ('test circle'), ('東方project ~ 幻想郷');",
    )
    .unwrap();
    let version: String = db.query_row("SELECT sqlite_version()", [], |r| r.get(0)).unwrap();
    let find = |q: &str| -> Vec<String> {
        let mut st = db.prepare("SELECT norm FROM search WHERE norm MATCH ?1 ORDER BY rowid").unwrap();
        st.query_map([format!("\"{q}\"")], |r| r.get(0)).unwrap().map(Result::unwrap).collect()
    };
    assert_eq!(find("アルバ"), ["テストアルバム"], "SQLite {version}");
    assert_eq!(find("幻想郷"), ["東方project ~ 幻想郷"]);
    assert_eq!(find("circ"), ["test circle"]);
    // Trigram MATCH finds nothing for 2 characters; LIKE does.
    assert!(find("幻想").is_empty());
    let like: Vec<String> = db
        .prepare("SELECT norm FROM search WHERE norm LIKE ?1")
        .unwrap()
        .query_map(["%幻想%"], |r| r.get(0))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    assert_eq!(like, ["東方project ~ 幻想郷"]);
}
