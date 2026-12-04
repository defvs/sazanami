//! Full-text search over release records (SPEC §11): FTS5 with the trigram tokenizer for queries of 3 or more
//! characters after normalisation, `LIKE` on the normalised text for shorter ones.

use szn_model::release::Release;
use szn_model::search::normalise;
use szn_model::{EntryId, PublicKey, Result, VersionId};

use crate::trust::{AuthorClass, sets};
use crate::{Db, Store, b32};

/// The indexed text of a record: the normalised title, artist, Latin fields, catalog, event, label, folder, and
/// track titles and artists, one per line (no query contains a newline after normalisation, so no match spans two
/// fields).
pub(crate) fn index_text(r: &Release) -> String {
    let mut fields: Vec<String> = Vec::new();
    let mut add = |s: Option<&str>| {
        if let Some(n) = s.map(normalise).filter(|n| !n.is_empty())
            && !fields.contains(&n)
        {
            fields.push(n);
        }
    };
    for s in [&r.title, &r.artist, &r.folder] {
        add(Some(s));
    }
    for s in [&r.title_latin, &r.artist_latin, &r.catalog, &r.event, &r.label] {
        add(s.as_deref());
    }
    for t in r.discs.iter().flat_map(|d| &d.tracks) {
        add(t.title.as_deref());
        add(t.artist.as_deref());
    }
    fields.join("\n")
}

/// One record found.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SearchHit {
    /// The record.
    pub entry: EntryId,
    /// Its author.
    pub author: PublicKey,
    /// How the user treats the author.
    pub class: AuthorClass,
    /// Its version.
    pub version: VersionId,
    /// `title`.
    pub title: String,
    /// `artist`.
    pub artist: String,
}

fn like_pattern(q: &str) -> String {
    let mut p = String::from("%");
    for c in q.chars() {
        if matches!(c, '%' | '_' | '\\') {
            p.push('\\');
        }
        p.push(c);
    }
    p.push('%');
    p
}

impl Store {
    /// Visible records matching `query` after normalisation, the user's and followed keys' first, then trusted,
    /// unknown and blocked authors; at most `limit`. An empty query finds nothing.
    pub fn search(&self, query: &str, limit: usize) -> Result<Vec<SearchHit>> {
        let q = normalise(query);
        if q.is_empty() {
            return Ok(Vec::new());
        }
        let g = self.reader_fresh()?;
        let conn = &g;
        let (filter, param) = if q.chars().count() >= 3 {
            ("s.norm MATCH ?1", format!("\"{}\"", q.replace('"', "\"\"")))
        } else {
            ("s.norm LIKE ?1 ESCAPE '\\'", like_pattern(&q))
        };
        let mut st = conn
            .prepare_cached(&format!(
                "SELECT v.id, v.author, v.version, v.title, v.artist FROM search s
                 JOIN visible_records v ON v.entry = s.rowid WHERE {filter}"
            ))
            .db()?;
        let rows = st
            .query_map([param], |r| {
                Ok((
                    r.get::<_, Vec<u8>>(0)?,
                    r.get::<_, Vec<u8>>(1)?,
                    r.get::<_, Vec<u8>>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, String>(4)?,
                ))
            })
            .db()?
            .collect::<rusqlite::Result<Vec<_>>>()
            .db()?;
        let trust = sets(conn)?;
        let mut hits = rows
            .into_iter()
            .map(|(id, author, version, title, artist)| {
                let author = PublicKey(b32(&author)?);
                Ok(SearchHit {
                    entry: EntryId(b32(&id)?),
                    author,
                    class: trust.class(&author),
                    version: VersionId(b32(&version)?),
                    title,
                    artist,
                })
            })
            .collect::<Result<Vec<_>>>()?;
        let rank = |c: AuthorClass| match c {
            AuthorClass::Own | AuthorClass::Followed => 0,
            AuthorClass::Trusted => 1,
            AuthorClass::Unknown => 2,
            AuthorClass::Blocked => 3,
        };
        hits.sort_by(|a, b| {
            rank(a.class).cmp(&rank(b.class)).then_with(|| a.title.cmp(&b.title)).then(a.entry.cmp(&b.entry))
        });
        hits.truncate(limit);
        Ok(hits)
    }
}
