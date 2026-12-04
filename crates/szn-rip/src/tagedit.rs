//! Tag fixes in the record (SPEC §12): the tags the review shows for each audio file, and a draft whose tags
//! snapshot carries the tags the user wants. This is the record's part only, and it is the whole fix when files are
//! not written; writing the fixes into the files is `szn_audio::tagwrite`'s part.

use std::collections::BTreeMap;

use szn_audio::comments;
use szn_model::BlobHash;
use szn_model::draft::{BlobSource, DraftBlob, FindingKind, ReleaseDraft};
use szn_model::release::FileRole;
use szn_model::release::{TagsFile, TagsSnapshot};

use crate::import::{iso_date, tag};
use crate::{personal, text};

/// The largest comment list a file may get (a FLAC VORBIS_COMMENT block holds at most 16 MiB).
const MAX_COMMENTS: usize = 8 << 20;

/// One tag as the review shows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Tag {
    /// The name as the file spells it (formats other than FLAC: the Vorbis comment name of SPEC §12, upper case).
    pub name: String,
    /// The value, decoded as the importer decodes tags.
    pub value: String,
}

impl Tag {
    /// A tag.
    pub fn new(name: impl Into<String>, value: impl Into<String>) -> Self {
        Tag { name: name.into(), value: value.into() }
    }
}

/// The tags of a file as the review shows them: each comment with a `=`, in order.
pub fn shown(file: &TagsFile) -> Vec<Tag> {
    file.comments
        .iter()
        .filter_map(|c| {
            let eq = c.iter().position(|&b| b == b'=')?;
            Some(Tag {
                name: String::from_utf8_lossy(&c[..eq]).into_owned(),
                value: text::decode_prefer_sjis(&c[eq + 1..]).text,
            })
        })
        .collect()
}

/// `list` with the tag `name` set to `value` alone (where the name was, else last), or taken out when `value` is
/// empty: what "set on all tracks" does to each file.
pub fn set_one(list: &[Tag], name: &str, value: &str) -> Vec<Tag> {
    let upper = name.to_uppercase();
    let mut out = Vec::with_capacity(list.len() + 1);
    let mut placed = value.is_empty();
    for t in list {
        if t.name.to_uppercase() == upper {
            if !placed {
                out.push(Tag::new(t.name.clone(), value));
                placed = true;
            }
        } else {
            out.push(t.clone());
        }
    }
    if !placed {
        out.push(Tag::new(name, value));
    }
    out
}

/// Values per name (upper case), names in the order of their first tag.
fn grouped(list: &[Tag]) -> Vec<(String, Vec<&Tag>)> {
    let mut out: Vec<(String, Vec<&Tag>)> = Vec::new();
    for t in list {
        let u = t.name.to_uppercase();
        match out.iter_mut().find(|(k, _)| *k == u) {
            Some((_, v)) => v.push(t),
            None => out.push((u, vec![t])),
        }
    }
    out
}

/// A file's comments with the tags of `wanted` (the whole list the user wants for it): the names whose values
/// changed get the new values, everything else keeps its bytes. `Err` says what is wrong with `wanted`.
pub fn plan(file: &TagsFile, wanted: &[Tag]) -> Result<Vec<Vec<u8>>, String> {
    let present = shown(file);
    let (old, new) = (grouped(&present), grouped(wanted));
    let values = |g: &[(String, Vec<&Tag>)], n: &str| -> Vec<String> {
        g.iter().find(|(k, _)| k == n).map(|(_, v)| v.iter().map(|t| t.value.clone()).collect()).unwrap_or_default()
    };
    let mut set: Vec<(String, Vec<Vec<u8>>)> = Vec::new();
    for (n, _) in old.iter().chain(&new) {
        if set.iter().any(|(s, _)| s.to_uppercase() == *n) || values(&old, n) == values(&new, n) {
            continue;
        }
        let spelled = new.iter().find(|(k, _)| k == n).map(|(_, v)| v[0].name.clone()).unwrap_or_else(|| n.clone());
        let new_values = values(&new, n);
        if !new_values.is_empty() {
            let bad = spelled.is_empty() || spelled.bytes().any(|b| !(0x20..=0x7d).contains(&b) || b == b'=');
            if bad {
                return Err(format!("{spelled:?} cannot be a tag name: use letters, digits and spaces"));
            }
        }
        if new_values.iter().any(|v| v.contains('\0')) {
            return Err(format!("A value of {spelled} holds a NUL character"));
        }
        set.push((spelled, new_values.into_iter().map(String::into_bytes).collect()));
    }
    let out = comments::replace(&file.comments, &set);
    if out.iter().map(|c| c.len() + 4).sum::<usize>() > MAX_COMMENTS {
        return Err("These tags are too large".into());
    }
    Ok(out)
}

/// The release fields the importer takes from the first track's tags: title, artist, date, catalog.
fn from_tags(t: &TagsFile) -> [Option<String>; 4] {
    [
        tag(t, "ALBUM"),
        tag(t, "ALBUMARTIST").or_else(|| tag(t, "ARTIST")),
        tag(t, "DATE").and_then(|d| iso_date(&d)),
        tag(t, "CATALOGNUMBER").filter(|c| !c.trim().is_empty()),
    ]
}

/// Gives `draft` the tags of `base` (the snapshot as imported) with the files of `wanted` (path → the whole tag
/// list wanted) changed. Track titles and artists follow the new TITLE and ARTIST tags (track files only; disc
/// images take theirs from the cue sheet); a release title, artist, date or catalog number that was what the first
/// track's old tags gave follows its new tags; the personal-data findings of the edited files are made again; a
/// store download with any tag changed is no longer as downloaded. The record's `tags` file names the new snapshot,
/// whose bytes join the draft's blobs. Answers the paths whose tags differ from `base`.
pub fn apply(
    draft: &mut ReleaseDraft,
    base: &TagsSnapshot,
    wanted: &BTreeMap<String, Vec<Tag>>,
) -> Result<Vec<String>, String> {
    for path in wanted.keys() {
        if !base.files.iter().any(|f| f.path.as_deref() == Some(path)) {
            return Err(format!("No audio file {path} in this import"));
        }
    }
    let mut next = base.clone();
    let mut edited = Vec::new();
    for f in &mut next.files {
        let Some(path) = f.path.clone() else { continue };
        if let Some(w) = wanted.get(&path) {
            f.comments = plan(f, w).map_err(|e| format!("{path}: {e}"))?;
        }
        if f.comments != base.files.iter().find(|b| b.path == f.path).map(|b| b.comments.clone()).unwrap_or_default() {
            edited.push(path);
        }
    }
    // The snapshot is a blob of the record: its file entry and its bytes follow.
    let bytes = next.to_cbor();
    let hash = BlobHash(*blake3::hash(&bytes).as_bytes());
    let size = bytes.len() as u64;
    let Some(file) = draft.release.files.iter_mut().find(|f| f.role == FileRole::Tags) else {
        return Err("This release has no tags snapshot".into());
    };
    let old_hash = std::mem::replace(&mut file.blob, hash);
    file.size = size;
    if old_hash != hash && !draft.release.files.iter().any(|f| f.blob == old_hash) {
        draft.blobs.retain(|b| b.hash != old_hash);
    }
    if !draft.blobs.iter().any(|b| b.hash == hash) {
        draft.blobs.push(DraftBlob { hash, size, source: BlobSource::Made(bytes) });
    }
    let prev = draft.tags.replace(next.clone()).unwrap_or_else(|| base.clone());
    let file_of = |s: &TagsSnapshot, path: &str| s.files.iter().find(|f| f.path.as_deref() == Some(path)).cloned();
    let release = &mut draft.release;

    // Release fields that came from the first track's tags.
    let first = release.discs.first().and_then(|d| d.tracks.first()).and_then(|t| t.path.clone());
    if let Some((old, new)) = first.as_deref().and_then(|p| Some((file_of(&prev, p)?, file_of(&next, p)?))) {
        let (old, new) = (from_tags(&old), from_tags(&new));
        let follow = |field: &mut Option<String>, i: usize| {
            if *field == old[i] && new[i].is_some() {
                field.clone_from(&new[i]);
            }
        };
        let mut title = Some(release.title.clone());
        let mut artist = Some(release.artist.clone());
        follow(&mut title, 0);
        follow(&mut artist, 1);
        follow(&mut release.date, 2);
        follow(&mut release.catalog, 3);
        release.title = title.unwrap_or_default();
        release.artist = artist.unwrap_or_default();
    }

    // Track titles and artists, for files that hold one track.
    let mut count: BTreeMap<String, usize> = BTreeMap::new();
    for t in release.discs.iter().flat_map(|d| &d.tracks) {
        if let Some(p) = &t.path {
            *count.entry(p.clone()).or_default() += 1;
        }
    }
    for t in release.discs.iter_mut().flat_map(|d| &mut d.tracks) {
        let Some(p) = t.path.clone() else { continue };
        if count.get(&p) != Some(&1) {
            continue;
        }
        if let Some(f) = file_of(&next, &p)
            && file_of(&prev, &p).map(|o| o.comments) != Some(f.comments.clone())
        {
            t.title = tag(&f, "TITLE");
            t.artist = tag(&f, "ARTIST");
        }
    }

    // Personal data in the tags of changed files.
    for f in &next.files {
        let Some(p) = f.path.as_deref() else { continue };
        if file_of(&prev, p).map(|o| o.comments) == Some(f.comments.clone()) {
            continue;
        }
        draft.findings.retain(|x| {
            !(x.file.as_deref() == Some(p)
                && x.message.starts_with("tag ")
                && matches!(
                    x.kind,
                    FindingKind::PersonalPath
                        | FindingKind::PersonalUserName
                        | FindingKind::PersonalEmail
                        | FindingKind::PersonalUrl
                ))
        });
        draft.findings.extend(personal::scan_comments(p, &f.comments));
    }

    if !edited.is_empty()
        && let Some(d) = &mut release.digital
    {
        d.as_downloaded = false;
    }
    Ok(edited)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(path: &str, comments: &[&[u8]]) -> TagsFile {
        TagsFile {
            path: Some(path.into()),
            disc: None,
            n: None,
            vendor: b"v".to_vec(),
            comments: comments.iter().map(|c| c.to_vec()).collect(),
            pictures: Vec::new(),
            cuesheet: None,
        }
    }

    #[test]
    fn plan_changes_only_what_differs() {
        // A Shift_JIS title and a comment without `=` keep their bytes when untouched.
        let f = file("01.flac", &[b"TITLE=\x83e\x83X\x83g", b"odd", b"Artist=A", b"GENRE=Rock"]);
        let mut w = shown(&f);
        assert_eq!(w[0], Tag::new("TITLE", "テスト"));
        assert_eq!(plan(&f, &w).unwrap(), f.comments);
        w = set_one(&w, "ARTIST", "B");
        w = set_one(&w, "Mood", "calm");
        w = set_one(&w, "genre", "");
        let out = plan(&f, &w).unwrap();
        assert_eq!(
            out,
            [b"TITLE=\x83e\x83X\x83g".to_vec(), b"odd".to_vec(), b"Artist=B".to_vec(), b"Mood=calm".to_vec()]
        );
        assert!(plan(&f, &[Tag::new("BAD=NAME", "x")]).is_err());
        assert!(plan(&f, &[Tag::new("TITLE", "a\0b")]).is_err());
    }

    #[test]
    fn set_one_replaces_every_value() {
        let l = vec![Tag::new("ARTIST", "A"), Tag::new("TITLE", "T"), Tag::new("artist", "B")];
        assert_eq!(set_one(&l, "Artist", "C"), [Tag::new("ARTIST", "C"), Tag::new("TITLE", "T")]);
        assert_eq!(set_one(&l, "ARTIST", ""), [Tag::new("TITLE", "T")]);
        assert_eq!(set_one(&l, "DATE", "2020").len(), 4);
    }
}
