//! Entries, the tags snapshot and keep lists to and from deterministic CBOR (SPEC §5).
//!
//! Encoding goes from the typed structs of [`crate::entry`] and [`crate::release`]. Decoding is in two steps, so that
//! the checks run in SPEC order (size, encoding, signature, validity): [`decode_envelope`] gives the entry map's
//! fields (enough to verify the signature), then [`Envelope::body`] reads the body of a known type, which either fits
//! the type or makes the entry invalid. Unknown keys are ignored at every level.

use std::collections::BTreeMap;
use std::fmt;

use crate::cbor::{self, CborError, Value};
use crate::entry::{
    Block, Charter, Device, Entry, EntryBody, EntryType, KeyTarget, Member, Note, NoteKind, NoteTarget, PeerNode,
    Profile, Retract, Revoke, SignedEntry, Trust,
};
use crate::id::{BlobHash, EntryId, GroupId, PcmId, PublicKey, Signature, TocId, VersionId};
use crate::release::{
    CdDisc, Container, Digital, Disc, DiscLayout, FileRole, OrigFile, Picture, Release, ReleaseFile, ReleaseIds,
    ReleaseKind, TAGS_SNAPSHOT_ITEMS, TAGS_SNAPSHOT_MAX, TagsFile, TagsSnapshot, TocEntry, Track,
};

/// Largest `entry_bytes` (SPEC §5).
pub const MAX_ENTRY_BYTES: usize = 256 * 1024;

/// `entry_id = BLAKE3(entry_bytes)`.
pub fn entry_id(entry_bytes: &[u8]) -> EntryId {
    EntryId(*blake3::hash(entry_bytes).as_bytes())
}

/// The blob hash of `data`: BLAKE3 of its bytes.
pub fn blob_hash(data: &[u8]) -> BlobHash {
    BlobHash(*blake3::hash(data).as_bytes())
}

// ------------------------------------------------------------------------------------------------------- encoding

fn map(items: Vec<(&str, Option<Value>)>) -> Value {
    Value::Map(items.into_iter().filter_map(|(k, v)| v.map(|v| (k.to_string(), v))).collect())
}

fn b32(b: &[u8; 32]) -> Value {
    Value::Bytes(b.to_vec())
}

fn text(s: &str) -> Value {
    Value::Text(s.to_string())
}

fn uint(n: impl Into<u64>) -> Value {
    Value::Uint(n.into())
}

fn opt_text(s: &Option<String>) -> Option<Value> {
    s.as_deref().map(text)
}

fn target_value(t: &NoteTarget) -> Value {
    let (k, id) = match t {
        NoteTarget::Entry(x) => ("entry", x.0),
        NoteTarget::Version(x) => ("version", x.0),
        NoteTarget::Track(x) => ("track", x.0),
        NoteTarget::Toc(x) => ("toc", x.0),
    };
    map(vec![(k, Some(b32(&id)))])
}

fn release_value(r: &Release) -> Value {
    let discs = r.discs.iter().map(|d| {
        let cd = d.cd.as_ref().map(|cd| {
            let toc = cd.toc.iter().map(|t| {
                map(vec![("n", Some(uint(t.n))), ("lba", Some(uint(t.lba))), ("audio", Some(Value::Bool(t.audio)))])
            });
            map(vec![
                ("toc", Some(Value::Array(toc.collect()))),
                ("leadout", Some(uint(cd.leadout))),
                (
                    "layout",
                    Some(text(match cd.layout {
                        DiscLayout::Tracks => "tracks",
                        DiscLayout::Image => "image",
                    })),
                ),
                ("software", opt_text(&cd.software)),
                ("drive", opt_text(&cd.drive)),
                ("read_offset", cd.read_offset.map(|o| Value::int(o.into()))),
                ("gap_mode", opt_text(&cd.gap_mode)),
            ])
        });
        let tracks = d.tracks.iter().map(|t| {
            map(vec![
                ("n", Some(uint(t.n))),
                ("pcm_id", Some(b32(&t.pcm_id.0))),
                ("rate", Some(uint(t.rate))),
                ("bits", Some(uint(t.bits))),
                ("channels", Some(uint(t.channels))),
                ("frames", Some(uint(t.frames))),
                ("title", opt_text(&t.title)),
                ("artist", opt_text(&t.artist)),
                ("path", opt_text(&t.path)),
                ("orig", t.orig.map(|o| map(vec![("size", Some(uint(o.size))), ("blake3", Some(b32(&o.blake3)))]))),
                ("crc32", t.crc32.map(uint)),
                ("crc32_skip_zero", t.crc32_skip_zero.map(uint)),
                ("ar1", t.ar1.map(uint)),
                ("ar2", t.ar2.map(uint)),
            ])
        });
        map(vec![("n", Some(uint(d.n))), ("cd", cd), ("tracks", Some(Value::Array(tracks.collect())))])
    });
    let files = r.files.iter().map(|f| {
        map(vec![
            ("path", opt_text(&f.path)),
            ("role", Some(text(f.role.name()))),
            ("disc", f.disc.map(uint)),
            ("blob", Some(b32(&f.blob.0))),
            ("size", Some(uint(f.size))),
        ])
    });
    map(vec![
        ("kind", Some(text(r.kind.name()))),
        ("folder", Some(text(&r.folder))),
        (
            "container",
            r.container.as_ref().map(|c| map(vec![("zip", Some(text(&c.zip))), ("root", opt_text(&c.root))])),
        ),
        ("title", Some(text(&r.title))),
        ("artist", Some(text(&r.artist))),
        ("title_latin", opt_text(&r.title_latin)),
        ("artist_latin", opt_text(&r.artist_latin)),
        ("catalog", opt_text(&r.catalog)),
        ("event", opt_text(&r.event)),
        ("label", opt_text(&r.label)),
        ("date", opt_text(&r.date)),
        (
            "ids",
            r.ids.as_ref().map(|i| {
                map(vec![
                    ("mb_release", opt_text(&i.mb_release)),
                    ("mb_release_group", opt_text(&i.mb_release_group)),
                    ("vgmdb", opt_text(&i.vgmdb)),
                ])
            }),
        ),
        ("claimed_ripper", opt_text(&r.claimed_ripper)),
        ("comment", opt_text(&r.comment)),
        (
            "digital",
            r.digital.as_ref().map(|d| {
                map(vec![
                    ("store", Some(text(&d.store))),
                    ("url", opt_text(&d.url)),
                    ("as_downloaded", Some(Value::Bool(d.as_downloaded))),
                ])
            }),
        ),
        ("discs", Some(Value::Array(discs.collect()))),
        ("files", Some(Value::Array(files.collect()))),
        ("supersedes", r.supersedes.map(|s| b32(&s.0))),
    ])
}

/// The body map of a known entry type, or `None` for [`EntryBody::Uninterpreted`] (which has no typed body to encode).
pub fn body_value(body: &EntryBody) -> Option<Value> {
    Some(match body {
        EntryBody::Device(d) => map(vec![("key", Some(b32(&d.key.0))), ("label", opt_text(&d.label))]),
        EntryBody::Revoke(r) => map(vec![
            ("key", Some(b32(&r.key.0))),
            ("keep", r.keep.as_ref().map(|k| Value::Array(k.iter().map(|id| b32(&id.0)).collect()))),
            ("keep_blob", r.keep_blob.map(|b| b32(&b.0))),
        ]),
        EntryBody::Profile(p) => map(vec![
            ("name", Some(text(&p.name))),
            ("about", opt_text(&p.about)),
            ("avatar", p.avatar.map(|b| b32(&b.0))),
        ]),
        EntryBody::Release(r) => release_value(r),
        EntryBody::Trust(t) => map(vec![("key", Some(b32(&t.key.0))), ("note", opt_text(&t.note))]),
        EntryBody::Untrust(k) | EntryBody::Unblock(k) => map(vec![("key", Some(b32(&k.key.0)))]),
        EntryBody::Block(b) => map(vec![("key", Some(b32(&b.key.0))), ("reason", opt_text(&b.reason))]),
        EntryBody::Note(n) => map(vec![
            ("target", Some(target_value(&n.target))),
            ("kind", Some(text(n.kind.name()))),
            ("text", opt_text(&n.text)),
            ("fields", n.fields.as_ref().map(|f| Value::Map(f.iter().map(|(k, v)| (k.clone(), text(v))).collect()))),
            ("other", n.other.as_ref().map(target_value)),
        ]),
        EntryBody::Retract(r) => map(vec![("entry", Some(b32(&r.entry.0)))]),
        EntryBody::Group(g) => {
            map(vec![("name", Some(text(&g.name))), ("nonce", Some(Value::Bytes(g.nonce.to_vec())))])
        }
        EntryBody::Member(m) => map(vec![("key", Some(b32(&m.key.0))), ("name", opt_text(&m.name))]),
        EntryBody::Unmember(k) => map(vec![("key", Some(b32(&k.key.0)))]),
        EntryBody::Peer(p) => map(vec![
            ("peer", Some(Value::Bytes(p.peer.clone()))),
            (
                "addrs",
                (!p.addrs.is_empty()).then(|| Value::Array(p.addrs.iter().map(|a| Value::Bytes(a.clone())).collect())),
            ),
            ("name", opt_text(&p.name)),
        ]),
        EntryBody::Uninterpreted { .. } => return None,
    })
}

impl Entry {
    /// The entry map as a CBOR value; `None` for an [`EntryBody::Uninterpreted`] body.
    pub fn to_value(&self) -> Option<Value> {
        self.to_value_in(None)
    }

    /// The entry map of an entry of a private group (`group`: its ID; SPEC §13), or a public one (`None`).
    pub fn to_value_in(&self, group: Option<&GroupId>) -> Option<Value> {
        let body = body_value(&self.body)?;
        let type_name = self.body.entry_type()?.name();
        Some(map(vec![
            ("v", Some(uint(self.v))),
            ("author", Some(b32(&self.author.0))),
            ("signer", Some(b32(&self.signer.0))),
            ("ts", Some(uint(self.ts))),
            ("type", Some(text(type_name))),
            ("body", Some(body)),
            ("group", group.map(|g| b32(&g.0))),
        ]))
    }

    /// `entry_bytes`: the deterministic CBOR of the entry; `None` for an [`EntryBody::Uninterpreted`] body.
    pub fn encode(&self) -> Option<Vec<u8>> {
        self.encode_in(None)
    }

    /// `entry_bytes` of an entry of a private group (`Some`), or of a public one.
    pub fn encode_in(&self, group: Option<&GroupId>) -> Option<Vec<u8>> {
        self.to_value_in(group).map(|v| cbor::encode(&v))
    }
}

impl SignedEntry {
    /// `[entry_bytes, sig]`, as on the wire and on disk.
    pub fn to_wire(&self) -> Vec<u8> {
        cbor::encode(&Value::Array(vec![Value::Bytes(self.entry_bytes.clone()), Value::Bytes(self.sig.0.to_vec())]))
    }

    /// Reads `[entry_bytes, sig]` (strict CBOR, a 64-byte signature). The entry bytes are not checked here.
    pub fn from_wire(data: &[u8]) -> Result<Self, DecodeError> {
        if data.len() > MAX_ENTRY_BYTES + 128 {
            return Err(DecodeError::TooLarge);
        }
        let v = cbor::decode_strict(data).map_err(DecodeError::Cbor)?;
        let Value::Array(mut a) = v else { return Err(DecodeError::Shape("wire entry is not an array".into())) };
        if a.len() != 2 {
            return Err(DecodeError::Shape("wire entry is not a pair".into()));
        }
        let (Value::Bytes(sig), Value::Bytes(entry_bytes)) = (a.pop().unwrap(), a.pop().unwrap()) else {
            return Err(DecodeError::Shape("wire entry items are not byte strings".into()));
        };
        let sig: [u8; 64] = sig.try_into().map_err(|_| DecodeError::Shape("signature is not 64 bytes".into()))?;
        Ok(SignedEntry { entry_bytes, sig: Signature(sig) })
    }
}

// ------------------------------------------------------------------------------------------------------- decoding

/// Why bytes are not an entry (or a tags snapshot or keep list).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DecodeError {
    /// Over [`MAX_ENTRY_BYTES`].
    TooLarge,
    /// The strict CBOR check fails.
    Cbor(CborError),
    /// Valid CBOR, but not the expected map (a missing or mistyped envelope field, for an entry).
    Shape(String),
}

impl fmt::Display for DecodeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            DecodeError::TooLarge => write!(f, "over {MAX_ENTRY_BYTES} bytes"),
            DecodeError::Cbor(e) => write!(f, "CBOR: {e}"),
            DecodeError::Shape(s) => f.write_str(s),
        }
    }
}

impl std::error::Error for DecodeError {}

/// A body that does not fit its type: the entry is invalid.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BodyError(pub String);

impl fmt::Display for BodyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

type BodyResult<T> = Result<T, BodyError>;

fn err<T>(msg: impl Into<String>) -> BodyResult<T> {
    Err(BodyError(msg.into()))
}

/// Field access on a decoded map; unknown keys are ignored.
struct Fields<'a> {
    what: &'a str,
    items: &'a [(String, Value)],
}

impl<'a> Fields<'a> {
    fn of(what: &'a str, v: &'a Value) -> BodyResult<Self> {
        match v {
            Value::Map(items) => Ok(Fields { what, items }),
            _ => err(format!("{what} is not a map")),
        }
    }

    fn get(&self, key: &str) -> Option<&'a Value> {
        self.items.binary_search_by(|(k, _)| cbor_key_cmp(k, key)).ok().map(|i| &self.items[i].1)
    }

    fn req(&self, key: &str) -> BodyResult<&'a Value> {
        self.get(key).ok_or_else(|| BodyError(format!("{}.{key} missing", self.what)))
    }

    fn bad<T>(&self, key: &str, want: &str) -> BodyResult<T> {
        err(format!("{}.{key} is not {want}", self.what))
    }

    fn text_of(&self, key: &str, v: &'a Value) -> BodyResult<String> {
        match v {
            Value::Text(s) => Ok(s.clone()),
            _ => self.bad(key, "text"),
        }
    }

    fn text(&self, key: &str) -> BodyResult<String> {
        self.text_of(key, self.req(key)?)
    }

    fn opt_text(&self, key: &str) -> BodyResult<Option<String>> {
        self.get(key).map(|v| self.text_of(key, v)).transpose()
    }

    fn bytes_of(&self, key: &str, v: &'a Value) -> BodyResult<Vec<u8>> {
        match v {
            Value::Bytes(b) => Ok(b.clone()),
            _ => self.bad(key, "bytes"),
        }
    }

    fn bytes(&self, key: &str) -> BodyResult<Vec<u8>> {
        self.bytes_of(key, self.req(key)?)
    }

    fn b32_of(&self, key: &str, v: &'a Value) -> BodyResult<[u8; 32]> {
        match v {
            Value::Bytes(b) if b.len() == 32 => Ok(b.as_slice().try_into().unwrap()),
            _ => self.bad(key, "32 bytes"),
        }
    }

    fn b32(&self, key: &str) -> BodyResult<[u8; 32]> {
        self.b32_of(key, self.req(key)?)
    }

    fn opt_b32(&self, key: &str) -> BodyResult<Option<[u8; 32]>> {
        self.get(key).map(|v| self.b32_of(key, v)).transpose()
    }

    fn uint_of<T: TryFrom<u64>>(&self, key: &str, v: &'a Value) -> BodyResult<T> {
        match v {
            Value::Uint(n) => T::try_from(*n).or_else(|_| self.bad(key, "in range")),
            _ => self.bad(key, "an unsigned integer"),
        }
    }

    fn uint<T: TryFrom<u64>>(&self, key: &str) -> BodyResult<T> {
        self.uint_of(key, self.req(key)?)
    }

    fn opt_uint<T: TryFrom<u64>>(&self, key: &str) -> BodyResult<Option<T>> {
        self.get(key).map(|v| self.uint_of(key, v)).transpose()
    }

    fn bool(&self, key: &str) -> BodyResult<bool> {
        match self.req(key)? {
            Value::Bool(b) => Ok(*b),
            _ => self.bad(key, "a boolean"),
        }
    }

    fn array(&self, key: &str) -> BodyResult<&'a [Value]> {
        self.array_of(key, self.req(key)?)
    }

    fn array_of(&self, key: &str, v: &'a Value) -> BodyResult<&'a [Value]> {
        match v {
            Value::Array(a) => Ok(a),
            _ => self.bad(key, "an array"),
        }
    }

    fn map(&self, key: &str) -> BodyResult<Fields<'a>> {
        Fields::of(self.what, self.req(key)?).map(|f| Fields { what: key_static(key), ..f })
    }

    fn opt_map(&self, key: &str) -> BodyResult<Option<Fields<'a>>> {
        self.get(key).map(|v| Fields::of(key_static(key), v)).transpose()
    }
}

/// Field names are string literals of this module; this gives them back as `'static` for messages.
fn key_static(key: &str) -> &'static str {
    const KEYS: &[&str] = &[
        "body",
        "cd",
        "container",
        "digital",
        "ids",
        "orig",
        "target",
        "other",
        "fields",
        "toc",
        "tracks",
        "files",
        "discs",
        "pictures",
    ];
    KEYS.iter().find(|k| **k == key).copied().unwrap_or("field")
}

/// Map keys of a decoded map are sorted by their encodings: shorter first, then bytewise.
fn cbor_key_cmp(a: &str, b: &str) -> std::cmp::Ordering {
    a.len().cmp(&b.len()).then_with(|| a.as_bytes().cmp(b.as_bytes()))
}

/// The entry map's fields, as read before the signature check.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Envelope {
    /// `v`.
    pub v: u64,
    /// `author`.
    pub author: PublicKey,
    /// `signer`.
    pub signer: PublicKey,
    /// `ts`.
    pub ts: u64,
    /// `type`.
    pub type_name: String,
    /// `body`, not yet checked against the type.
    pub body: Value,
    /// `group`: the private group the entry belongs to (SPEC §13); `None` for a public entry (and a charter).
    pub group: Option<GroupId>,
}

/// Checks `entry_bytes` for size and the strict encoding, and reads the entry map: `v`, `author`, `signer`, `ts`,
/// `type` and `body` must be present with their types (a map for `body`), for every `v`.
pub fn decode_envelope(entry_bytes: &[u8]) -> Result<Envelope, DecodeError> {
    if entry_bytes.len() > MAX_ENTRY_BYTES {
        return Err(DecodeError::TooLarge);
    }
    let v = cbor::decode_strict(entry_bytes).map_err(DecodeError::Cbor)?;
    let shape = |e: BodyError| DecodeError::Shape(e.0);
    let f = Fields::of("entry", &v).map_err(shape)?;
    let body = f.req("body").map_err(shape)?;
    if !matches!(body, Value::Map(_)) {
        return Err(DecodeError::Shape("entry.body is not a map".into()));
    }
    Ok(Envelope {
        v: f.uint("v").map_err(shape)?,
        author: PublicKey(f.b32("author").map_err(shape)?),
        signer: PublicKey(f.b32("signer").map_err(shape)?),
        ts: f.uint("ts").map_err(shape)?,
        type_name: f.text("type").map_err(shape)?,
        body: body.clone(),
        group: f.opt_b32("group").map_err(shape)?.map(GroupId),
    })
}

impl Envelope {
    /// The known type, when `v` is 1 and the type is one of SPEC §5's.
    pub fn entry_type(&self) -> Option<EntryType> {
        if self.v == 1 { EntryType::from_name(&self.type_name) } else { None }
    }

    /// The typed body. Unknown types, other `v`, and notes with an unknown `kind` or target variant give
    /// [`EntryBody::Uninterpreted`]; a known type whose body does not fit gives an error (the entry is invalid).
    pub fn body(&self) -> Result<EntryBody, BodyError> {
        let Some(t) = self.entry_type() else {
            return Ok(EntryBody::Uninterpreted { type_name: self.type_name.clone() });
        };
        decode_body(t, &self.body)
    }

    /// The private group the entry is of (SPEC §13): its `group` field, or for a charter (`group` type, `v` 1) its own
    /// ID; `None` for a public entry.
    pub fn scope(&self, id: &EntryId) -> Option<GroupId> {
        if self.group.is_none() && self.entry_type() == Some(EntryType::Group) {
            return Some(GroupId(id.0));
        }
        self.group
    }

    /// Whether this is an entry of a private group (SPEC §13 validity 1): it has a `group` field or one of the
    /// group-only types, whatever its `v`.
    pub fn is_group_entry(&self) -> bool {
        self.group.is_some() || EntryType::from_name(&self.type_name).is_some_and(EntryType::group_only)
    }

    /// The typed entry, with [`Envelope::body`].
    pub fn to_entry(&self) -> Result<Entry, BodyError> {
        Ok(Entry { v: self.v, author: self.author, signer: self.signer, ts: self.ts, body: self.body()? })
    }
}

/// Decodes `entry_bytes` to a typed entry: [`decode_envelope`], then [`Envelope::to_entry`].
pub fn decode_entry(entry_bytes: &[u8]) -> Result<Entry, EntryDecodeError> {
    let env = decode_envelope(entry_bytes).map_err(EntryDecodeError::Encoding)?;
    env.to_entry().map_err(EntryDecodeError::Body)
}

/// Why [`decode_entry`] failed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EntryDecodeError {
    /// Not an entry: a receiver rejects it without storing it.
    Encoding(DecodeError),
    /// An entry of a known type whose body does not fit it: invalid.
    Body(BodyError),
}

impl fmt::Display for EntryDecodeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            EntryDecodeError::Encoding(e) => write!(f, "encoding: {e}"),
            EntryDecodeError::Body(e) => write!(f, "body: {e}"),
        }
    }
}

impl std::error::Error for EntryDecodeError {}

/// A note target; `Ok(None)` for a one-key map with an unknown variant.
fn decode_target(f: &Fields<'_>, key: &str) -> BodyResult<Option<NoteTarget>> {
    let t = f.map(key)?;
    if t.items.len() != 1 {
        return err(format!("note.{key} does not have exactly one key"));
    }
    let (k, v) = &t.items[0];
    let id = |v| t.b32_of(k, v);
    Ok(Some(match k.as_str() {
        "entry" => NoteTarget::Entry(EntryId(id(v)?)),
        "version" => NoteTarget::Version(VersionId(id(v)?)),
        "track" => NoteTarget::Track(PcmId(id(v)?)),
        "toc" => NoteTarget::Toc(TocId(id(v)?)),
        _ => return Ok(None),
    }))
}

fn decode_body(t: EntryType, body: &Value) -> BodyResult<EntryBody> {
    let f = Fields::of("body", body)?;
    let key = |f: &Fields<'_>| f.b32("key").map(PublicKey);
    Ok(match t {
        EntryType::Device => EntryBody::Device(Device { key: key(&f)?, label: f.opt_text("label")? }),
        EntryType::Revoke => EntryBody::Revoke(Revoke {
            key: key(&f)?,
            keep: f
                .get("keep")
                .map(|v| f.array_of("keep", v)?.iter().map(|x| f.b32_of("keep", x).map(EntryId)).collect())
                .transpose()?,
            keep_blob: f.opt_b32("keep_blob")?.map(BlobHash),
        }),
        EntryType::Profile => EntryBody::Profile(Profile {
            name: f.text("name")?,
            about: f.opt_text("about")?,
            avatar: f.opt_b32("avatar")?.map(BlobHash),
        }),
        EntryType::Release => EntryBody::Release(Box::new(decode_release(&f)?)),
        EntryType::Trust => EntryBody::Trust(Trust { key: key(&f)?, note: f.opt_text("note")? }),
        EntryType::Untrust => EntryBody::Untrust(KeyTarget { key: key(&f)? }),
        EntryType::Block => EntryBody::Block(Block { key: key(&f)?, reason: f.opt_text("reason")? }),
        EntryType::Unblock => EntryBody::Unblock(KeyTarget { key: key(&f)? }),
        EntryType::Retract => EntryBody::Retract(Retract { entry: EntryId(f.b32("entry")?) }),
        EntryType::Group => {
            let nonce = f.bytes("nonce")?;
            EntryBody::Group(Charter {
                name: f.text("name")?,
                nonce: nonce.try_into().map_err(|_| BodyError("group.nonce is not 16 bytes".into()))?,
            })
        }
        EntryType::Member => EntryBody::Member(Member { key: key(&f)?, name: f.opt_text("name")? }),
        EntryType::Unmember => EntryBody::Unmember(KeyTarget { key: key(&f)? }),
        EntryType::Peer => EntryBody::Peer(PeerNode {
            peer: f.bytes("peer")?,
            addrs: f
                .get("addrs")
                .map(|v| f.array_of("addrs", v)?.iter().map(|x| f.bytes_of("addrs", x)).collect())
                .transpose()?
                .unwrap_or_default(),
            name: f.opt_text("name")?,
        }),
        EntryType::Note => {
            let kind = match f.text("kind")?.as_str() {
                "preferred" => Some(NoteKind::Preferred),
                "bad_rip" => Some(NoteKind::BadRip),
                "metadata" => Some(NoteKind::Metadata),
                "same_release" => Some(NoteKind::SameRelease),
                "comment" => Some(NoteKind::Comment),
                _ => None,
            };
            let target = decode_target(&f, "target")?;
            let other = f.get("other").map(|_| decode_target(&f, "other")).transpose()?;
            let text = f.opt_text("text")?;
            let fields = f
                .opt_map("fields")?
                .map(|m| {
                    m.items
                        .iter()
                        .map(|(k, v)| m.text_of(k, v).map(|v| (k.clone(), v)))
                        .collect::<BodyResult<BTreeMap<_, _>>>()
                })
                .transpose()?;
            match (kind, target, other) {
                (Some(kind), Some(target), None) => EntryBody::Note(Note { target, kind, text, fields, other: None }),
                (Some(kind), Some(target), Some(Some(other))) => {
                    EntryBody::Note(Note { target, kind, text, fields, other: Some(other) })
                }
                // An unknown kind or target variant: stored and relayed, not interpreted (SPEC §5).
                _ => EntryBody::Uninterpreted { type_name: "note".into() },
            }
        }
    })
}

fn decode_release(f: &Fields<'_>) -> BodyResult<Release> {
    let kind = match f.text("kind")?.as_str() {
        "cd" => ReleaseKind::Cd,
        "digital" => ReleaseKind::Digital,
        "vinyl" => ReleaseKind::Vinyl,
        "cassette" => ReleaseKind::Cassette,
        _ => ReleaseKind::Other,
    };
    let container = f
        .opt_map("container")?
        .map(|c| -> BodyResult<Container> { Ok(Container { zip: c.text("zip")?, root: c.opt_text("root")? }) })
        .transpose()?;
    let ids = f
        .opt_map("ids")?
        .map(|i| -> BodyResult<ReleaseIds> {
            Ok(ReleaseIds {
                mb_release: i.opt_text("mb_release")?,
                mb_release_group: i.opt_text("mb_release_group")?,
                vgmdb: i.opt_text("vgmdb")?,
            })
        })
        .transpose()?;
    let digital = f
        .opt_map("digital")?
        .map(|d| -> BodyResult<Digital> {
            Ok(Digital { store: d.text("store")?, url: d.opt_text("url")?, as_downloaded: d.bool("as_downloaded")? })
        })
        .transpose()?;
    let discs = f
        .array("discs")?
        .iter()
        .map(|d| {
            let d = Fields::of("discs", d)?;
            let cd = d.opt_map("cd")?.map(|c| decode_cd(&c)).transpose()?;
            let tracks = d
                .array("tracks")?
                .iter()
                .map(|t| decode_track(&Fields::of("tracks", t)?))
                .collect::<BodyResult<_>>()?;
            Ok(Disc { n: d.uint("n")?, cd, tracks })
        })
        .collect::<BodyResult<_>>()?;
    let files = f
        .array("files")?
        .iter()
        .map(|x| {
            let x = Fields::of("files", x)?;
            Ok(ReleaseFile {
                path: x.opt_text("path")?,
                role: match x.text("role")?.as_str() {
                    "log" => FileRole::Log,
                    "cue" => FileRole::Cue,
                    "playlist" => FileRole::Playlist,
                    "cover" => FileRole::Cover,
                    "scan" => FileRole::Scan,
                    "booklet" => FileRole::Booklet,
                    "tags" => FileRole::Tags,
                    "thumb" => FileRole::Thumb,
                    _ => FileRole::Other,
                },
                disc: x.opt_uint("disc")?,
                blob: BlobHash(x.b32("blob")?),
                size: x.uint("size")?,
            })
        })
        .collect::<BodyResult<_>>()?;
    Ok(Release {
        kind,
        folder: f.text("folder")?,
        container,
        title: f.text("title")?,
        artist: f.text("artist")?,
        title_latin: f.opt_text("title_latin")?,
        artist_latin: f.opt_text("artist_latin")?,
        catalog: f.opt_text("catalog")?,
        event: f.opt_text("event")?,
        label: f.opt_text("label")?,
        date: f.opt_text("date")?,
        ids,
        claimed_ripper: f.opt_text("claimed_ripper")?,
        comment: f.opt_text("comment")?,
        digital,
        discs,
        files,
        supersedes: f.opt_b32("supersedes")?.map(EntryId),
    })
}

fn decode_cd(c: &Fields<'_>) -> BodyResult<CdDisc> {
    let toc = c
        .array("toc")?
        .iter()
        .map(|t| {
            let t = Fields::of("toc", t)?;
            Ok(TocEntry { n: t.uint("n")?, lba: t.uint("lba")?, audio: t.bool("audio")? })
        })
        .collect::<BodyResult<_>>()?;
    let layout = match c.text("layout")?.as_str() {
        "tracks" => DiscLayout::Tracks,
        "image" => DiscLayout::Image,
        _ => return err("cd.layout is neither tracks nor image"),
    };
    let read_offset = match c.get("read_offset") {
        None => None,
        Some(v) => Some(v.as_i64().and_then(|n| i32::try_from(n).ok()).ok_or(BodyError("cd.read_offset".into()))?),
    };
    Ok(CdDisc {
        toc,
        leadout: c.uint("leadout")?,
        layout,
        software: c.opt_text("software")?,
        drive: c.opt_text("drive")?,
        read_offset,
        gap_mode: c.opt_text("gap_mode")?,
    })
}

fn decode_track(t: &Fields<'_>) -> BodyResult<Track> {
    let orig = t
        .opt_map("orig")?
        .map(|o| -> BodyResult<OrigFile> { Ok(OrigFile { size: o.uint("size")?, blake3: o.b32("blake3")? }) })
        .transpose()?;
    Ok(Track {
        n: t.uint("n")?,
        pcm_id: PcmId(t.b32("pcm_id")?),
        rate: t.uint("rate")?,
        bits: t.uint("bits")?,
        channels: t.uint("channels")?,
        frames: t.uint("frames")?,
        title: t.opt_text("title")?,
        artist: t.opt_text("artist")?,
        path: t.opt_text("path")?,
        orig,
        crc32: t.opt_uint("crc32")?,
        crc32_skip_zero: t.opt_uint("crc32_skip_zero")?,
        ar1: t.opt_uint("ar1")?,
        ar2: t.opt_uint("ar2")?,
    })
}

// -------------------------------------------------------------------------------------- tags snapshot, keep lists

impl TagsSnapshot {
    /// The snapshot as deterministic CBOR (SPEC §5).
    pub fn to_cbor(&self) -> Vec<u8> {
        let files = self.files.iter().map(|f| {
            let pictures = f.pictures.iter().map(|p| {
                map(vec![
                    ("type", Some(uint(p.picture_type))),
                    ("mime", Some(text(&p.mime))),
                    ("desc", Some(Value::Bytes(p.desc.clone()))),
                    ("width", Some(uint(p.width))),
                    ("height", Some(uint(p.height))),
                    ("depth", Some(uint(p.depth))),
                    ("colors", Some(uint(p.colors))),
                    ("blob", Some(b32(&p.blob.0))),
                ])
            });
            map(vec![
                ("path", opt_text(&f.path)),
                ("disc", f.disc.map(uint)),
                ("n", f.n.map(uint)),
                ("vendor", Some(Value::Bytes(f.vendor.clone()))),
                ("comments", Some(Value::Array(f.comments.iter().map(|c| Value::Bytes(c.clone())).collect()))),
                ("pictures", Some(Value::Array(pictures.collect()))),
                ("cuesheet", f.cuesheet.as_ref().map(|c| Value::Bytes(c.clone()))),
            ])
        });
        cbor::encode(&map(vec![("v", Some(uint(self.v))), ("files", Some(Value::Array(files.collect())))]))
    }

    /// Reads a tags snapshot blob: the strict CBOR check, then the fields of SPEC §5. Only `v` 1 is read, of at most
    /// [`TAGS_SNAPSHOT_MAX`] bytes and [`TAGS_SNAPSHOT_ITEMS`] items.
    pub fn from_cbor(data: &[u8]) -> Result<Self, DecodeError> {
        if data.len() as u64 > TAGS_SNAPSHOT_MAX {
            return Err(DecodeError::Shape(format!(
                "tags snapshot of {} bytes, over the limit of {TAGS_SNAPSHOT_MAX}",
                data.len()
            )));
        }
        let v = cbor::decode_strict_limited(data, TAGS_SNAPSHOT_ITEMS).map_err(|e| match e {
            CborError::TooManyItems => {
                DecodeError::Shape(format!("tags snapshot of more than {TAGS_SNAPSHOT_ITEMS} CBOR items"))
            }
            e => DecodeError::Cbor(e),
        })?;
        let shape = |e: BodyError| DecodeError::Shape(e.0);
        let f = Fields::of("tags", &v).map_err(shape)?;
        let version: u64 = f.uint("v").map_err(shape)?;
        if version != 1 {
            return Err(DecodeError::Shape(format!("tags snapshot v {version}")));
        }
        let files =
            f.array("files").and_then(|a| a.iter().map(decode_tags_file).collect::<BodyResult<_>>()).map_err(shape)?;
        Ok(TagsSnapshot { v: version, files })
    }
}

fn decode_tags_file(v: &Value) -> BodyResult<TagsFile> {
    let f = Fields::of("files", v)?;
    let pictures = f
        .array("pictures")?
        .iter()
        .map(|p| {
            let p = Fields::of("pictures", p)?;
            Ok(Picture {
                picture_type: p.uint("type")?,
                mime: p.text("mime")?,
                desc: p.bytes("desc")?,
                width: p.uint("width")?,
                height: p.uint("height")?,
                depth: p.uint("depth")?,
                colors: p.uint("colors")?,
                blob: BlobHash(p.b32("blob")?),
            })
        })
        .collect::<BodyResult<_>>()?;
    Ok(TagsFile {
        path: f.opt_text("path")?,
        disc: f.opt_uint("disc")?,
        n: f.opt_uint("n")?,
        vendor: f.bytes("vendor")?,
        comments: f.array("comments")?.iter().map(|c| f.bytes_of("comments", c)).collect::<BodyResult<_>>()?,
        pictures,
        cuesheet: f.get("cuesheet").map(|c| f.bytes_of("cuesheet", c)).transpose()?,
    })
}

/// A keep-list blob: a deterministic CBOR array of entry IDs (SPEC §5).
pub fn encode_keep_list(ids: &[EntryId]) -> Vec<u8> {
    cbor::encode(&Value::Array(ids.iter().map(|id| b32(&id.0)).collect()))
}

/// Reads a keep-list blob: the strict CBOR check, then an array of 32-byte strings.
pub fn decode_keep_list(data: &[u8]) -> Result<Vec<EntryId>, DecodeError> {
    match cbor::decode_strict(data).map_err(DecodeError::Cbor)? {
        Value::Array(a) => a
            .into_iter()
            .map(|x| match x {
                Value::Bytes(b) if b.len() == 32 => Ok(EntryId(b.try_into().unwrap())),
                _ => Err(DecodeError::Shape("keep list item is not 32 bytes".into())),
            })
            .collect(),
        _ => Err(DecodeError::Shape("keep list is not an array".into())),
    }
}
