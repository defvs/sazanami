//! `GET /api/browse`: one search across releases, tracks, users and artists, with filters, sorts and pages (SPEC
//! §10, Library browsing), and the rows the library routes answer with.

use std::cmp::Ordering;
use std::collections::{BTreeSet, HashSet};

use anyhow::{Result, anyhow, bail};
use serde::Deserialize;
use serde_json::{Value, json};
use szn_model::{BlobHash, GroupId, PublicKey};

use super::{Catalog, Class, Rel, User, format_name, norm};
use crate::state::Node;

/// `GET /api/browse`.
#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BrowseQuery {
    /// Search text; empty: everything.
    pub q: Option<String>,
    /// `all` (default), `releases`, `tracks`, `users` or `artists`.
    pub kind: Option<String>,
    /// Release classes kept, comma-separated (default all five), with `trusted` (keeps what trusted keys alone bring,
    /// and the trusted users) and `blocked` (also shows blocked users); without it, all five and `trusted`. Also
    /// `public`, `unsigned` and `group:<id>` (SPEC §13): when one or more is given, only releases with a visible
    /// record of one of them, and the unsigned releases here with `unsigned`.
    pub show: Option<String>,
    /// Release kinds kept (`cd,digital,vinyl,cassette,other`).
    #[serde(rename = "type")]
    pub type_: Option<String>,
    /// Formats kept, `bits/kHz` (`16/44.1,24/96`).
    pub format: Option<String>,
    /// First year kept.
    pub from: Option<String>,
    /// Last year kept.
    pub to: Option<String>,
    /// `relevance` (default), `title`, `artist`, `date`, `release` or `length`.
    pub sort: Option<String>,
    /// Reverse the order.
    pub desc: Option<String>,
    /// Releases with a record by this key.
    pub by: Option<String>,
    /// Releases and tracks crediting this artist.
    pub artist: Option<String>,
    /// User classes kept (`own,followed,trusted,blocked,other`, and `member` for the members of the node's groups;
    /// default `own`, `followed` and `member`, `trusted` and `blocked` as `show` keeps them).
    pub class: Option<String>,
    /// How many to skip.
    #[serde(default)]
    pub offset: usize,
    /// At most this many (default 60, 1 to 500).
    pub limit: Option<usize>,
    /// The identity asking.
    #[serde(rename = "as")]
    pub as_: Option<String>,
}

/// An order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sort {
    Relevance,
    Title,
    Artist,
    Date,
    Release,
    Length,
}

impl Sort {
    fn parse(s: Option<&str>) -> Result<Sort> {
        Ok(match s.unwrap_or("relevance") {
            "" | "relevance" => Sort::Relevance,
            "title" => Sort::Title,
            "artist" => Sort::Artist,
            "date" => Sort::Date,
            "release" => Sort::Release,
            "length" => Sort::Length,
            x => bail!("sort: {x} is not relevance, title, artist, date, release or length"),
        })
    }
}

/// A value of a bool parameter.
pub(crate) fn flag(v: Option<&str>, name: &str) -> Result<bool> {
    match v {
        None | Some("") | Some("false") | Some("0") => Ok(false),
        Some("true") | Some("1") => Ok(true),
        Some(x) => bail!("{name}: {x} is not true or false"),
    }
}

/// Comma-separated values, each one of `allowed`.
fn list(v: Option<&str>, name: &str, allowed: &[&str]) -> Result<Option<HashSet<String>>> {
    let Some(v) = v.filter(|v| !v.trim().is_empty()) else { return Ok(None) };
    let mut out = HashSet::new();
    for x in v.split(',').map(str::trim).filter(|x| !x.is_empty()) {
        if !allowed.is_empty() && !allowed.contains(&x) {
            bail!("{name}: {x} is not one of {}", allowed.join(", "));
        }
        out.insert(x.to_owned());
    }
    Ok(Some(out))
}

/// The `public`, `unsigned` and `group:<id>` of `show`: where the releases kept come from.
#[derive(Default)]
struct Scopes {
    /// Releases with a public record.
    public: bool,
    /// The unsigned releases here (class `local`).
    unsigned: bool,
    /// Releases with a record of one of these groups.
    groups: HashSet<GroupId>,
}

/// The filters on releases.
pub(crate) struct Filter {
    classes: HashSet<Class>,
    /// `None`: no source given, every release passes.
    scopes: Option<Scopes>,
    /// Keep the releases trusted keys alone bring.
    trusted: bool,
    kinds: Option<HashSet<String>>,
    formats: Option<HashSet<String>>,
    from: Option<i32>,
    to: Option<i32>,
    by: Option<PublicKey>,
    /// `artist`: the artist, or `None` inside when the library credits no such name.
    artist: Option<Option<usize>>,
    /// Releases crediting `artist`.
    artist_rels: HashSet<usize>,
}

impl Filter {
    fn new(c: &Catalog, q: &BrowseQuery) -> Result<(Filter, bool)> {
        // `public`, `unsigned` and `group:<id>` apart from the classes.
        let mut scopes: Option<Scopes> = None;
        let mut rest: Vec<&str> = Vec::new();
        for x in q.show.as_deref().unwrap_or("").split(',').map(str::trim).filter(|x| !x.is_empty()) {
            if x == "public" {
                scopes.get_or_insert_default().public = true;
            } else if x == "unsigned" {
                scopes.get_or_insert_default().unsigned = true;
            } else if let Some(g) = x.strip_prefix("group:") {
                let id: GroupId = g.parse().map_err(|_| anyhow!("show: {x} is not group:<the group's ID, 64 hex>"))?;
                scopes.get_or_insert_default().groups.insert(id);
            } else {
                rest.push(x);
            }
        }
        let rest = rest.join(",");
        let show = list(
            Some(rest.as_str()),
            "show",
            &["net", "local", "shared", "unshared", "own", "trusted", "blocked", "public", "unsigned", "group:<id>"],
        )?;
        let mut classes: HashSet<Class> =
            show.iter().flatten().filter_map(|s| Class::from_name(s)).collect::<HashSet<_>>();
        if classes.is_empty() {
            classes = Class::ALL.into_iter().collect();
        }
        let blocked = show.as_ref().is_some_and(|s| s.contains("blocked"));
        let trusted = show.as_ref().is_none_or(|s| s.contains("trusted"));
        let year = |v: Option<&str>, name: &str| -> Result<Option<i32>> {
            match v.map(str::trim).filter(|v| !v.is_empty()) {
                None => Ok(None),
                Some(v) => v.parse().map(Some).map_err(|_| anyhow!("{name}: {v} is not a year")),
            }
        };
        let by = q.by.as_deref().filter(|b| !b.trim().is_empty()).map(crate::resolve::identity_key).transpose()?;
        let artist = q.artist.as_deref().filter(|a| !a.trim().is_empty()).map(|a| c.artist_ids.get(&norm(a)).copied());
        let artist_rels = match artist {
            Some(Some(a)) => c.artists[a].releases.iter().chain(&c.artists[a].appears).copied().collect(),
            _ => HashSet::new(),
        };
        let formats = list(q.format.as_deref(), "format", &[])?;
        Ok((
            Filter {
                classes,
                scopes,
                trusted,
                kinds: list(q.type_.as_deref(), "type", &["cd", "digital", "vinyl", "cassette", "other"])?,
                formats,
                from: year(q.from.as_deref(), "from")?,
                to: year(q.to.as_deref(), "to")?,
                by,
                artist,
                artist_rels,
            },
            blocked,
        ))
    }

    /// Whether something public (`public`) or of these groups passes the `public` and `group:<id>` of `show`.
    fn in_scope(&self, public: bool, of: &[GroupId]) -> bool {
        match &self.scopes {
            None => true,
            Some(s) => (s.public && public) || of.iter().any(|g| s.groups.contains(g)),
        }
    }

    /// Whether a release passes the sources of `show`: an unsigned one here with `unsigned` only.
    fn rel_in_scope(&self, r: &Rel) -> bool {
        match &self.scopes {
            Some(s) if r.class == Class::Local => s.unsigned,
            _ => self.in_scope(r.public, &r.groups),
        }
    }

    /// Whether a user passes the `public` and `group:<id>` of `show`, as a release does: a user on the public side
    /// (see [`User::public`]) as public, a member of a group as of that group.
    pub(crate) fn user_in_scope(&self, u: &User) -> bool {
        self.in_scope(u.public, &u.groups)
    }

    /// Whether a release passes; `format` false leaves out the format filter, `artist` false the artist one.
    fn passes(&self, c: &Catalog, i: usize, format: bool, artist: bool) -> bool {
        let r = &c.rels[i];
        if !self.classes.contains(&r.class) || self.kinds.as_ref().is_some_and(|k| !k.contains(r.kind)) {
            return false;
        }
        if r.trusted_only && !self.trusted {
            return false;
        }
        if !self.rel_in_scope(r) {
            return false;
        }
        if format
            && let Some(f) = &self.formats
            && !r.format.is_some_and(|x| f.contains(&format_name(&x)))
        {
            return false;
        }
        if self.from.is_some() || self.to.is_some() {
            let Some(y) = r.year else { return false };
            if self.from.is_some_and(|f| y < f) || self.to.is_some_and(|t| y > t) {
                return false;
            }
        }
        if let Some(b) = &self.by
            && !r.authors.contains(b)
        {
            return false;
        }
        !(artist && self.artist.is_some() && !self.artist_rels.contains(&i))
    }

    /// Whether a track's credits pass the artist filter.
    fn track_credited(&self, credits: &[usize]) -> bool {
        match self.artist {
            None => true,
            Some(None) => false,
            Some(Some(a)) => credits.contains(&a),
        }
    }
}

/// A search: the normalised text and its words.
pub(crate) struct Search {
    text: String,
    words: Vec<String>,
    /// " " and the first word.
    first: String,
}

impl Search {
    pub(crate) fn new(q: Option<&str>) -> Search {
        let text = norm(q.unwrap_or(""));
        let words: Vec<String> = text.split(' ').filter(|w| !w.is_empty()).map(str::to_owned).collect();
        let first = format!(" {}", words.first().map(String::as_str).unwrap_or(""));
        Search { text, words, first }
    }

    fn empty(&self) -> bool {
        self.text.is_empty()
    }

    /// The mockup's score: every word in `hay` or 0; then 100 for `name` equal to the text, 70 starting with it, 50
    /// holding it, 35 for a word of `name` starting with the first word, else 20. 1 without text.
    pub(crate) fn score(&self, hay: &str, name: &str) -> f64 {
        if self.empty() {
            return 1.0;
        }
        if !self.words.iter().all(|w| hay.contains(w.as_str())) {
            return 0.0;
        }
        if name == self.text {
            100.0
        } else if name.starts_with(&self.text) {
            70.0
        } else if name.contains(&self.text) {
            50.0
        } else if name.starts_with(&self.first[1..]) || name.contains(&self.first) {
            35.0
        } else {
            20.0
        }
    }

    /// A release's score: its fields, or 0.6 of its artist's.
    fn release(&self, c: &Catalog, i: usize) -> f64 {
        let r = &c.rels[i];
        let s = self.score(&r.hay, &r.title_n);
        if self.empty() { s } else { s.max(0.6 * self.score(&r.artist_n, &r.artist_n)) }
    }
}

/// Missing values last, whatever the direction.
fn opt_cmp<T: Ord>(a: Option<T>, b: Option<T>, desc: bool) -> Ordering {
    match (a, b) {
        (Some(a), Some(b)) => {
            if desc {
                b.cmp(&a)
            } else {
                a.cmp(&b)
            }
        }
        (Some(_), None) => Ordering::Less,
        (None, Some(_)) => Ordering::Greater,
        (None, None) => Ordering::Equal,
    }
}

fn dir(o: Ordering, desc: bool) -> Ordering {
    if desc { o.reverse() } else { o }
}

/// Releases by `artist` and title (also for relevance), `title` or `release` (title, then artist), `date` (oldest
/// first; undated last), `length`.
pub(crate) fn rel_cmp(c: &Catalog, a: usize, b: usize, s: Sort, desc: bool) -> Ordering {
    let (x, y) = (&c.rels[a], &c.rels[b]);
    let by_title = || x.title_n.cmp(&y.title_n).then_with(|| x.artist_n.cmp(&y.artist_n));
    let by_artist = || x.artist_n.cmp(&y.artist_n).then_with(|| x.title_n.cmp(&y.title_n));
    let o = match s {
        Sort::Title | Sort::Release => dir(by_title(), desc),
        Sort::Date => opt_cmp(x.date.as_deref(), y.date.as_deref(), desc).then_with(|| dir(by_artist(), desc)),
        Sort::Length => dir(x.seconds.total_cmp(&y.seconds), desc),
        Sort::Artist | Sort::Relevance => dir(by_artist(), desc),
    };
    o.then_with(|| dir(x.id.cmp(&y.id), desc))
}

/// Tracks by `artist` (then the release's date, disc and number; also for relevance), `title`, `date` (the
/// release's), `release` (its title, then disc and number) or `length`.
pub(crate) fn track_cmp(c: &Catalog, a: usize, b: usize, s: Sort, desc: bool) -> Ordering {
    let (x, y) = (&c.tracks[a], &c.tracks[b]);
    let (rx, ry) = (&c.rels[x.rel], &c.rels[y.rel]);
    let place = || (x.disc, x.n).cmp(&(y.disc, y.n));
    let date = || opt_cmp(rx.date.as_deref(), ry.date.as_deref(), desc);
    let o = match s {
        Sort::Title => dir(x.title_n.cmp(&y.title_n).then_with(|| x.artist_n.cmp(&y.artist_n)), desc),
        Sort::Date => date().then_with(|| dir(rx.id.cmp(&ry.id).then_with(place), desc)),
        Sort::Release => dir(rx.title_n.cmp(&ry.title_n).then_with(|| rx.id.cmp(&ry.id)).then_with(place), desc),
        Sort::Length => dir(x.seconds.total_cmp(&y.seconds), desc),
        Sort::Artist | Sort::Relevance => dir(x.artist_n.cmp(&y.artist_n), desc)
            .then_with(date)
            .then_with(|| dir(rx.id.cmp(&ry.id), desc))
            .then_with(|| dir(place(), desc)),
    };
    o.then_with(|| dir(a.cmp(&b), desc))
}

/// Artists by name, `date` (the year of their latest release, newest first) or `length`.
pub(crate) fn artist_cmp(c: &Catalog, a: usize, b: usize, s: Sort, desc: bool) -> Ordering {
    let (x, y) = (&c.artists[a], &c.artists[b]);
    let o = match s {
        Sort::Date => opt_cmp(x.year, y.year, !desc).then_with(|| x.norm.cmp(&y.norm)),
        Sort::Length => dir(x.seconds.total_cmp(&y.seconds), desc),
        _ => dir(x.norm.cmp(&y.norm), desc),
    };
    o.then_with(|| a.cmp(&b))
}

/// A section of the answer: the items of a page and how many there are.
fn page(hits: &[usize], offset: usize, limit: usize, row: impl Fn(usize) -> Value) -> (Vec<Value>, usize) {
    (hits.iter().skip(offset).take(limit).map(|&i| row(i)).collect(), hits.len())
}

/// Hits with their scores in default order, sorted as asked: by score for relevance with text, else by `sort`.
fn order(
    mut hits: Vec<(usize, f64)>,
    search: &Search,
    sort: Sort,
    desc: bool,
    cmp: impl Fn(usize, usize, Sort, bool) -> Ordering,
) -> Vec<usize> {
    match sort {
        Sort::Relevance if !search.empty() => {
            hits.sort_by(|a, b| b.1.total_cmp(&a.1));
            if desc {
                hits.reverse();
            }
        }
        Sort::Relevance | Sort::Artist => {
            if desc {
                hits.reverse();
            }
        }
        s => hits.sort_by(|a, b| cmp(a.0, b.0, s, desc)),
    }
    hits.into_iter().map(|h| h.0).collect()
}

/// `GET /api/browse`.
pub fn browse(node: &Node, c: &Catalog, q: &BrowseQuery) -> Result<Value> {
    if let Some(a) = q.as_.as_deref() {
        node.resolve_as(Some(a))?;
    }
    let kind = q.kind.as_deref().unwrap_or("all");
    if !["all", "releases", "tracks", "users", "artists"].contains(&kind) {
        bail!("kind: {kind} is not all, releases, tracks, users or artists");
    }
    let (f, show_blocked) = Filter::new(c, q)?;
    let user_classes =
        match list(q.class.as_deref(), "class", &["own", "followed", "trusted", "blocked", "other", "member"])? {
            Some(cl) => cl,
            None => {
                let mut d: HashSet<String> = ["own", "followed", "member"].map(String::from).into();
                if f.trusted {
                    d.insert("trusted".into());
                }
                if show_blocked {
                    d.insert("blocked".into());
                }
                d
            }
        };
    let search = Search::new(q.q.as_deref());
    let sort = Sort::parse(q.sort.as_deref())?;
    let desc = flag(q.desc.as_deref(), "desc")?;
    let limit = q.limit.unwrap_or(60).clamp(1, 500);
    let want = |k: &str| kind == "all" || kind == k;
    let rel_ok: Vec<bool> = (0..c.rels.len()).map(|i| f.passes(c, i, true, false)).collect();

    let rels: Vec<(usize, f64)> = if want("releases") {
        c.rel_order
            .iter()
            .filter(|&&i| rel_ok[i] && (f.artist.is_none() || f.artist_rels.contains(&i)))
            .map(|&i| (i, search.release(c, i)))
            .filter(|h| h.1 > 0.0)
            .collect()
    } else {
        Vec::new()
    };
    let tracks: Vec<(usize, f64)> = if want("tracks") {
        c.track_order
            .iter()
            .filter(|&&i| rel_ok[c.tracks[i].rel] && f.track_credited(&c.tracks[i].credits))
            .map(|&i| (i, search.score(&c.tracks[i].hay, &c.tracks[i].title_n)))
            .filter(|h| h.1 > 0.0)
            .collect()
    } else {
        Vec::new()
    };
    let artists: Vec<(usize, f64)> = if want("artists") {
        c.artist_order
            .iter()
            .filter(|&&i| match f.artist {
                Some(a) => a == Some(i),
                None => true,
            })
            .filter(|&&i| c.artists[i].releases.iter().chain(&c.artists[i].appears).any(|&r| rel_ok[r]))
            .map(|&i| (i, search.score(&c.artists[i].norm, &c.artists[i].norm)))
            .filter(|h| h.1 > 0.0)
            .collect()
    } else {
        Vec::new()
    };
    let users: Vec<(usize, f64)> = if want("users") {
        c.user_order
            .iter()
            .filter(|&&i| {
                let u = &c.users[i];
                let member = !u.groups.is_empty() && u.class != "blocked" && user_classes.contains("member");
                (member || user_classes.contains(u.class)) && f.user_in_scope(u)
            })
            .map(|&i| (i, search.score(&c.users[i].hay, &c.users[i].name_n)))
            .filter(|h| h.1 > 0.0)
            .collect()
    } else {
        Vec::new()
    };

    let best: Vec<Value> = if kind == "all" && !search.empty() {
        let mut all: Vec<(&str, usize, f64)> = Vec::new();
        all.extend(rels.iter().map(|h| ("release", h.0, h.1 + 2.0)));
        all.extend(artists.iter().map(|h| ("artist", h.0, h.1 + 3.0)));
        all.extend(users.iter().map(|h| ("user", h.0, h.1 + 1.0)));
        all.extend(tracks.iter().map(|h| ("track", h.0, h.1)));
        all.sort_by(|a, b| b.2.total_cmp(&a.2));
        all.into_iter()
            .filter(|x| x.2 >= 35.0)
            .take(6)
            .map(|(k, i, _)| {
                let mut v = match k {
                    "release" => release_row(node, c, i),
                    "artist" => artist_row(node, c, i),
                    "user" => user_row(node, c, &c.users[i]),
                    _ => track_row(node, c, i),
                };
                v["kind"] = json!(k);
                v
            })
            .collect()
    } else {
        Vec::new()
    };

    let rels = order(rels, &search, sort, desc, |a, b, s, d| rel_cmp(c, a, b, s, d));
    let tracks = order(tracks, &search, sort, desc, |a, b, s, d| track_cmp(c, a, b, s, d));
    let artists = order(artists, &search, sort, desc, |a, b, s, d| artist_cmp(c, a, b, s, d));
    // Users: by name, whatever the sort but relevance.
    let users = order(users, &search, if sort == Sort::Relevance { sort } else { Sort::Artist }, desc, |a, b, _, d| {
        dir(c.users[a].name_n.cmp(&c.users[b].name_n), d)
    });

    // Formats of the releases the other filters keep, before the search.
    let formats: BTreeSet<(u16, u32)> = (0..c.rels.len())
        .filter(|&i| f.passes(c, i, false, true))
        .filter_map(|i| c.rels[i].format.map(|f| (f.bits, f.rate)))
        .collect();
    let formats: Vec<String> = formats
        .into_iter()
        .map(|(bits, rate)| format_name(&szn_model::PcmFormat { rate, bits, channels: 2 }))
        .collect();

    let offset = q.offset;
    let section = |hits: &[usize], row: &dyn Fn(usize) -> Value| {
        let (items, total) = page(hits, offset, limit, row);
        (items, total)
    };
    let rel_row = |i| release_row(node, c, i);
    let trk_row = |i| track_row(node, c, i);
    let art_row = |i| artist_row(node, c, i);
    let usr_row = |i: usize| user_row(node, c, &c.users[i]);
    if kind == "all" {
        let part = |hits: &[usize], row: &dyn Fn(usize) -> Value| {
            let (items, total) = section(hits, row);
            json!({ "items": items, "total": total })
        };
        return Ok(json!({
            "best": best,
            "releases": part(&rels, &rel_row),
            "tracks": part(&tracks, &trk_row),
            "users": part(&users, &usr_row),
            "artists": part(&artists, &art_row),
            "formats": formats,
            "reading": c.reading,
        }));
    }
    let (hits, row): (&[usize], &dyn Fn(usize) -> Value) = match kind {
        "releases" => (&rels, &rel_row),
        "tracks" => (&tracks, &trk_row),
        "users" => (&users, &usr_row),
        _ => (&artists, &art_row),
    };
    let (items, total) = section(hits, row);
    let next = (offset + limit < total).then_some(offset + limit);
    Ok(json!({ "items": items, "total": total, "next": next, "formats": formats, "reading": c.reading }))
}

/// A blob's hex when the node stores it.
fn stored(node: &Node, b: &BlobHash) -> Option<String> {
    node.store.stored_blob_size(b).ok().flatten().map(|_| b.to_hex())
}

/// A release's thumbnail: its stored thumbnail blob, or the cover file of a local folder.
pub(crate) fn thumb(node: &Node, c: &Catalog, i: usize) -> Option<String> {
    match &c.rels[i].thumb {
        Some((b, true)) => Some(b.to_hex()),
        Some((b, false)) => stored(node, b),
        None => None,
    }
}

/// Seconds rounded to milliseconds.
pub(crate) fn secs(s: f64) -> f64 {
    (s * 1000.0).round() / 1000.0
}

/// A release row.
pub(crate) fn release_row(node: &Node, c: &Catalog, i: usize) -> Value {
    let r = &c.rels[i];
    json!({
        "id": r.id,
        "version": r.version.map(|v| v.to_hex()),
        "record": r.record.map(|e| e.to_hex()),
        "title": r.title,
        "artist": r.artist,
        "credits": credit_names(c, &r.credits),
        "kind": r.kind,
        "date": r.date,
        "year": r.year,
        "label": r.label,
        "catalog": r.catalog,
        "bits": r.format.map(|f| f.bits),
        "rate": r.format.map(|f| f.rate),
        "format": r.format.map(|f| format_name(&f)),
        "discs": r.discs,
        "tracks": r.tracks.len(),
        "held_tracks": r.held,
        "seconds": secs(r.seconds),
        "size": r.size,
        "class": r.class.name(),
        "thumb": thumb(node, c, i),
        "signer": r.signer.map(|k| signer_row(node, c, &k)),
        "records": r.records,
        "groups": groups_json(c, &r.groups),
        "path": r.folder.as_ref().map(|f| f.0.display().to_string()),
        "added_ms": r.added_ms,
    })
}

/// A key as a user row, from the catalog when it knows the key.
pub(crate) fn signer_row(node: &Node, c: &Catalog, k: &PublicKey) -> Value {
    match c.user_ids.get(k) {
        Some(&u) => user_row(node, c, &c.users[u]),
        None => user_json(node, k, &c.trust, c.profiles.get(k), 0),
    }
}

/// A track row.
pub(crate) fn track_row(node: &Node, c: &Catalog, i: usize) -> Value {
    let t = &c.tracks[i];
    let r = &c.rels[t.rel];
    json!({
        "pcm_id": t.pcm.to_hex(),
        "disc": t.disc,
        "n": t.n,
        "title": t.title,
        "artist": t.artist.as_deref().unwrap_or(&r.artist),
        "credits": credit_names(c, &t.credits),
        "seconds": secs(t.seconds),
        "size": t.size,
        "held": t.held,
        "class": r.class.name(),
        "thumb": thumb(node, c, t.rel),
        "groups": groups_json(c, &r.groups),
        "release": { "id": r.id, "title": r.title, "artist": r.artist, "year": r.year },
    })
}

/// The names of the artists a credit names, in order, as `GET /api/artist` takes them.
fn credit_names<'a>(c: &'a Catalog, credits: &[usize]) -> Vec<&'a str> {
    credits.iter().map(|&a| c.artists[a].name.as_str()).collect()
}

/// An artist row.
pub(crate) fn artist_row(node: &Node, c: &Catalog, i: usize) -> Value {
    let a = &c.artists[i];
    let mut covers: Vec<String> = Vec::new();
    for &r in a.releases.iter().chain(&a.appears) {
        if let Some(t) = thumb(node, c, r)
            && !covers.contains(&t)
        {
            covers.push(t);
            if covers.len() == 4 {
                break;
            }
        }
    }
    json!({
        "name": a.name,
        "releases": a.releases.len(),
        "appears": a.appears.len(),
        "tracks": a.tracks.len(),
        "seconds": secs(a.seconds),
        "year": a.year,
        "covers": covers,
    })
}

/// `[{id, name}]` of some of the node's groups (SPEC §13).
pub(crate) fn groups_json(c: &Catalog, ids: &[GroupId]) -> Value {
    json!(ids.iter().map(|g| json!({ "id": g.to_hex(), "name": c.group_names.get(g) })).collect::<Vec<_>>())
}

/// A user row.
pub(crate) fn user_row(node: &Node, c: &Catalog, u: &User) -> Value {
    json!({
        "key": crate::views::root_text(&u.key),
        "fp": szn_model::fingerprint(&u.key, szn_model::KeyRole::Identity),
        "name": u.name,
        "avatar": u.avatar.as_ref().and_then(|a| stored(node, a)),
        "class": u.class,
        "priority": u.priority,
        "records": u.records,
        "groups": groups_json(c, &u.groups),
    })
}

/// A user row from a key, its profile and how many visible records it has.
pub(crate) fn user_json(
    node: &Node,
    k: &PublicKey,
    t: &szn_store::TrustSets,
    profile: Option<&szn_model::Profile>,
    records: usize,
) -> Value {
    json!({
        "key": crate::views::root_text(k),
        "fp": szn_model::fingerprint(k, szn_model::KeyRole::Identity),
        "name": profile.map(|p| p.name.clone()).filter(|n| !n.is_empty()),
        "avatar": profile.and_then(|p| p.avatar).and_then(|a| stored(node, &a)),
        "class": super::user_class(t, k),
        "priority": t.priority(k),
        "records": records,
        "groups": [],
    })
}

/// A user row for a key, read from the store (`GET /api/key/{key}`).
pub fn key_row(node: &Node, k: &PublicKey, t: &szn_store::TrustSets) -> Result<Value> {
    let profile = node.store.profile(k)?.map(|(_, p)| p);
    let mut v = user_json(node, k, t, profile.as_ref(), node.store.records_by(k)?.len());
    let (name, groups) = crate::show::display_name(node, k);
    v["name"] = json!(name);
    v["groups"] =
        json!(groups.iter().map(|g| json!({ "id": g.group.to_hex(), "name": g.group_name })).collect::<Vec<_>>());
    Ok(v)
}
