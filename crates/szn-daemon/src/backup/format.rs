//! The backup file (SPEC §10, Backups).
//!
//! Two text lines, `sazanami backup v1` and the main identity (`szn1…`), then an age v1 file encrypted to one X25519
//! recipient derived from that identity's ed25519 key the way age's `ssh-ed25519` recipients derive theirs (the
//! public key in Montgomery form; the secret the first half of SHA-512 of the seed). Its plaintext is the
//! deterministic CBOR map `{payload, signer, sig}`: `payload` a zstd frame holding the backup map, `signer` the device
//! key of the install that made it, `sig` that key's ed25519 signature over `"SZB1" || payload`. The signer must be a
//! device of the identity by a `device` entry among the backup's own entries, and not revoked there.
//!
//! The node encrypts with the identity's public key, which it has; opening a backup takes the root key.

use std::fmt;
use std::io::{Read, Write};

use szn_model::cbor::{self, Value};
use szn_model::{
    EntryBody, GroupId, KeyRole, PublicKey, SecretKey, Signature, SignedEntry, decode_entry, fingerprint,
    key_from_text, key_to_text, verify,
};
use zeroize::Zeroize;

/// The first line's start; the format version follows it.
pub const MAGIC: &str = "sazanami backup v";
/// The format version this program writes and reads.
pub const VERSION: u64 = 1;
/// The file name extension of backup files.
pub const EXTENSION: &str = "szbackup";
/// What the device key signs before the payload.
const SIGN_PREFIX: &[u8] = b"SZB1";
/// The zstd level of the payload.
const ZSTD_LEVEL: i32 = 9;
/// The largest payload map a backup may hold once decompressed.
pub const MAX_PAYLOAD: u64 = 1 << 30;

/// Why a backup file does not open.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OpenError {
    /// Not a backup file at all.
    NotABackup,
    /// Made by a newer program, in a format version this one does not read.
    Newer(u64),
    /// Encrypted to another identity than the root key's.
    OtherIdentity {
        /// The identity the file is for.
        file: PublicKey,
        /// The root key's.
        given: PublicKey,
    },
    /// Damaged or cut short: the reason.
    Damaged(String),
    /// Not signed by a device of the identity, or by one revoked.
    Signer,
}

impl fmt::Display for OpenError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            OpenError::NotABackup => write!(f, "this is not a Sazanami backup file"),
            OpenError::Newer(v) => write!(
                f,
                "this backup was made by a newer version of Sazanami (backup format {v}); update Sazanami to \
                 restore it"
            ),
            OpenError::OtherIdentity { file, given } => write!(
                f,
                "this backup is for the identity {} ({}), not {}",
                fingerprint(file, KeyRole::Identity),
                key_to_text(file, KeyRole::Identity),
                fingerprint(given, KeyRole::Identity)
            ),
            OpenError::Damaged(why) => write!(f, "this backup file is damaged or incomplete: {why}"),
            OpenError::Signer => {
                write!(f, "this backup was not made by a device of its identity, or by one that is revoked")
            }
        }
    }
}

impl std::error::Error for OpenError {}

fn damaged(why: impl fmt::Display) -> OpenError {
    OpenError::Damaged(why.to_string())
}

/// The device key an install holds for one of its identities.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeviceRef {
    /// The identity.
    pub identity: PublicKey,
    /// The install's device key for it.
    pub device: PublicKey,
}

/// One of the node's identities other than the main one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OtherIdentity {
    /// The identity key.
    pub key: PublicKey,
    /// Where the install's device key for it stood: `active`, `waiting` or `revoked`.
    pub state: String,
}

/// One of the founder's invites.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InviteBackup {
    /// The invite map's CBOR (SPEC §13, Invite links).
    pub invite: Vec<u8>,
    /// Who it is for.
    pub name: Option<String>,
    /// Made (Unix ms).
    pub created: u64,
    /// Used (Unix ms).
    pub used: Option<u64>,
    /// By whom.
    pub used_by: Option<PublicKey>,
    /// Cancelled (Unix ms).
    pub cancelled: Option<u64>,
}

/// A group the node is in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GroupBackup {
    /// The group's ID.
    pub id: GroupId,
    /// Its name.
    pub name: String,
    /// The founder.
    pub founder: PublicKey,
    /// The node's identity in it.
    pub identity: PublicKey,
    /// `joining`, `joined`, `refused` or `removed`.
    pub state: String,
    /// When the node joined or founded it (Unix ms).
    pub joined: u64,
    /// The group folder.
    pub folder: Option<String>,
    /// The invite's CBOR while joining.
    pub invite: Option<Vec<u8>>,
    /// Why joining failed or waits.
    pub error: Option<String>,
    /// The founder's invites (the founder's node only).
    pub invites: Vec<InviteBackup>,
}

/// A library folder.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FolderBackup {
    /// Its path on the install that made the backup.
    pub path: String,
    /// Shared publicly.
    pub shared: bool,
    /// The groups it is shared with.
    pub groups: Vec<GroupId>,
}

/// What a backup holds (the payload map, SPEC §10).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Backup {
    /// When it was made (Unix ms).
    pub made: u64,
    /// The version of the program that made it.
    pub app: String,
    /// The system it was made on: `linux`, `macos`, `windows`, `android` (Rust's `std::env::consts::OS`).
    pub platform: String,
    /// The main identity.
    pub identity: PublicKey,
    /// The install's device keys, one per identity it holds.
    pub devices: Vec<DeviceRef>,
    /// The other identities, in the order added.
    pub identities: Vec<OtherIdentity>,
    /// The main identity's follows, highest priority first.
    pub follows: Vec<PublicKey>,
    /// The author limits the user set (bytes of small blobs).
    pub limits: Vec<(PublicKey, u64)>,
    /// The groups.
    pub groups: Vec<GroupBackup>,
    /// The library folders (not the download folder or group folders).
    pub folders: Vec<FolderBackup>,
    /// The settings set in `config.toml`.
    pub settings: Vec<(String, Value)>,
    /// App preferences by platform (`android`): each a map.
    pub prefs: Vec<(String, Value)>,
    /// The entries: the node's identities', and its groups'.
    pub entries: Vec<SignedEntry>,
    /// The small blobs those reference.
    pub blobs: Vec<Vec<u8>>,
    /// The small blobs other than keep lists were left out.
    pub blobs_left_out: bool,
}

fn key(k: &PublicKey) -> Value {
    Value::Bytes(k.0.to_vec())
}

fn map(items: Vec<(&str, Value)>) -> Value {
    Value::Map(items.into_iter().map(|(k, v)| (k.to_owned(), v)).collect())
}

fn opt_text(m: &mut Vec<(&str, Value)>, k: &'static str, v: &Option<String>) {
    if let Some(v) = v {
        m.push((k, Value::text(v.clone())));
    }
}

fn opt_uint(m: &mut Vec<(&str, Value)>, k: &'static str, v: Option<u64>) {
    if let Some(v) = v {
        m.push((k, Value::Uint(v)));
    }
}

impl Backup {
    /// The payload map.
    pub fn to_value(&self) -> Value {
        let groups = self
            .groups
            .iter()
            .map(|g| {
                let invites = g
                    .invites
                    .iter()
                    .map(|i| {
                        let mut m =
                            vec![("invite", Value::Bytes(i.invite.clone())), ("created", Value::Uint(i.created))];
                        opt_text(&mut m, "name", &i.name);
                        opt_uint(&mut m, "used", i.used);
                        if let Some(k) = &i.used_by {
                            m.push(("used_by", key(k)));
                        }
                        opt_uint(&mut m, "cancelled", i.cancelled);
                        map(m)
                    })
                    .collect();
                let mut m = vec![
                    ("id", Value::Bytes(g.id.0.to_vec())),
                    ("name", Value::text(g.name.clone())),
                    ("founder", key(&g.founder)),
                    ("identity", key(&g.identity)),
                    ("state", Value::text(g.state.clone())),
                    ("joined", Value::Uint(g.joined)),
                    ("invites", Value::Array(invites)),
                ];
                opt_text(&mut m, "folder", &g.folder);
                if let Some(i) = &g.invite {
                    m.push(("invite", Value::Bytes(i.clone())));
                }
                opt_text(&mut m, "error", &g.error);
                map(m)
            })
            .collect();
        let mut m = vec![
            ("v", Value::Uint(VERSION)),
            ("made", Value::Uint(self.made)),
            ("app", Value::text(self.app.clone())),
            ("platform", Value::text(self.platform.clone())),
            ("identity", key(&self.identity)),
            (
                "devices",
                Value::Array(
                    self.devices
                        .iter()
                        .map(|d| map(vec![("identity", key(&d.identity)), ("device", key(&d.device))]))
                        .collect(),
                ),
            ),
            (
                "identities",
                Value::Array(
                    self.identities
                        .iter()
                        .map(|i| map(vec![("key", key(&i.key)), ("state", Value::text(i.state.clone()))]))
                        .collect(),
                ),
            ),
            ("follows", Value::Array(self.follows.iter().map(key).collect())),
            (
                "limits",
                Value::Array(
                    self.limits.iter().map(|(k, n)| map(vec![("key", key(k)), ("bytes", Value::Uint(*n))])).collect(),
                ),
            ),
            ("groups", Value::Array(groups)),
            (
                "folders",
                Value::Array(
                    self.folders
                        .iter()
                        .map(|f| {
                            map(vec![
                                ("path", Value::text(f.path.clone())),
                                ("shared", Value::Bool(f.shared)),
                                ("groups", Value::Array(f.groups.iter().map(|g| Value::Bytes(g.0.to_vec())).collect())),
                            ])
                        })
                        .collect(),
                ),
            ),
            ("settings", Value::Map(self.settings.clone())),
            ("prefs", Value::Map(self.prefs.clone())),
            (
                "entries",
                Value::Array(
                    self.entries
                        .iter()
                        .map(|e| {
                            Value::Array(vec![Value::Bytes(e.entry_bytes.clone()), Value::Bytes(e.sig.0.to_vec())])
                        })
                        .collect(),
                ),
            ),
            ("blobs", Value::Array(self.blobs.iter().map(|b| Value::Bytes(b.clone())).collect())),
        ];
        if self.blobs_left_out {
            m.push(("blobs_left_out", Value::Bool(true)));
        }
        map(m)
    }

    /// Reads the payload map: fields this version does not know are ignored; a newer `v` is refused.
    pub fn from_value(v: &Value) -> Result<Backup, OpenError> {
        let m = M::of(v, "the backup")?;
        let version = m.uint("v")?;
        if version > VERSION {
            return Err(OpenError::Newer(version));
        }
        if version == 0 {
            return Err(damaged("format version 0"));
        }
        let mut b = Backup {
            made: m.uint("made")?,
            app: m.text("app")?,
            platform: m.opt_text("platform")?.unwrap_or_default(),
            identity: m.key("identity")?,
            devices: Vec::new(),
            identities: Vec::new(),
            follows: Vec::new(),
            limits: Vec::new(),
            groups: Vec::new(),
            folders: Vec::new(),
            settings: m.map_items("settings")?,
            prefs: m.map_items("prefs")?,
            entries: Vec::new(),
            blobs: Vec::new(),
            blobs_left_out: m.opt_bool("blobs_left_out")?.unwrap_or(false),
        };
        for d in m.list("devices")? {
            let d = M::of(d, "a device")?;
            b.devices.push(DeviceRef { identity: d.key("identity")?, device: d.key("device")? });
        }
        for i in m.list("identities")? {
            let i = M::of(i, "an identity")?;
            b.identities.push(OtherIdentity { key: i.key("key")?, state: i.text("state")? });
        }
        for k in m.list("follows")? {
            b.follows.push(key_of(k, "follows")?);
        }
        for l in m.list("limits")? {
            let l = M::of(l, "a limit")?;
            b.limits.push((l.key("key")?, l.uint("bytes")?));
        }
        for g in m.list("groups")? {
            let g = M::of(g, "a group")?;
            let mut invites = Vec::new();
            for i in g.list("invites")? {
                let i = M::of(i, "an invite")?;
                invites.push(InviteBackup {
                    invite: i.bytes("invite")?,
                    name: i.opt_text("name")?,
                    created: i.uint("created")?,
                    used: i.opt_uint("used")?,
                    used_by: i.opt_key("used_by")?,
                    cancelled: i.opt_uint("cancelled")?,
                });
            }
            b.groups.push(GroupBackup {
                id: GroupId(g.key("id")?.0),
                name: g.text("name")?,
                founder: g.key("founder")?,
                identity: g.key("identity")?,
                state: g.text("state")?,
                joined: g.uint("joined")?,
                folder: g.opt_text("folder")?,
                invite: g.opt_bytes("invite")?,
                error: g.opt_text("error")?,
                invites,
            });
        }
        for f in m.list("folders")? {
            let f = M::of(f, "a folder")?;
            let mut groups = Vec::new();
            for g in f.list("groups")? {
                groups.push(GroupId(key_of(g, "a folder's groups")?.0));
            }
            b.folders.push(FolderBackup { path: f.text("path")?, shared: f.bool("shared")?, groups });
        }
        for e in m.list("entries")? {
            match e {
                Value::Array(pair) if pair.len() == 2 => match (&pair[0], &pair[1]) {
                    (Value::Bytes(bytes), Value::Bytes(sig)) if sig.len() == 64 => b.entries.push(SignedEntry {
                        entry_bytes: bytes.clone(),
                        sig: Signature(sig.as_slice().try_into().expect("64 bytes")),
                    }),
                    _ => return Err(damaged("an entry is not [entry_bytes, sig]")),
                },
                _ => return Err(damaged("an entry is not [entry_bytes, sig]")),
            }
        }
        for x in m.list("blobs")? {
            match x {
                Value::Bytes(x) => b.blobs.push(x.clone()),
                _ => return Err(damaged("a blob is not a byte string")),
            }
        }
        Ok(b)
    }
}

fn key_of(v: &Value, what: &str) -> Result<PublicKey, OpenError> {
    match v {
        Value::Bytes(b) if b.len() == 32 => Ok(PublicKey(b.as_slice().try_into().expect("32 bytes"))),
        _ => Err(damaged(format!("{what}: not a 32-byte key"))),
    }
}

/// A map being read: a field is looked up by name; the others are ignored.
struct M<'a>(&'a [(String, Value)]);

impl<'a> M<'a> {
    fn of(v: &'a Value, what: &str) -> Result<Self, OpenError> {
        match v {
            Value::Map(m) => Ok(M(m)),
            _ => Err(damaged(format!("{what} is not a map"))),
        }
    }

    fn get(&self, k: &str) -> Option<&'a Value> {
        self.0.iter().find(|(n, _)| n == k).map(|(_, v)| v)
    }

    fn req(&self, k: &str) -> Result<&'a Value, OpenError> {
        self.get(k).ok_or_else(|| damaged(format!("`{k}` is missing")))
    }

    fn uint(&self, k: &str) -> Result<u64, OpenError> {
        match self.req(k)? {
            Value::Uint(n) => Ok(*n),
            _ => Err(damaged(format!("`{k}` is not a number"))),
        }
    }

    fn opt_uint(&self, k: &str) -> Result<Option<u64>, OpenError> {
        self.get(k).map(|_| self.uint(k)).transpose()
    }

    fn text(&self, k: &str) -> Result<String, OpenError> {
        match self.req(k)? {
            Value::Text(t) => Ok(t.clone()),
            _ => Err(damaged(format!("`{k}` is not text"))),
        }
    }

    fn opt_text(&self, k: &str) -> Result<Option<String>, OpenError> {
        self.get(k).map(|_| self.text(k)).transpose()
    }

    fn bytes(&self, k: &str) -> Result<Vec<u8>, OpenError> {
        match self.req(k)? {
            Value::Bytes(b) => Ok(b.clone()),
            _ => Err(damaged(format!("`{k}` is not a byte string"))),
        }
    }

    fn opt_bytes(&self, k: &str) -> Result<Option<Vec<u8>>, OpenError> {
        self.get(k).map(|_| self.bytes(k)).transpose()
    }

    fn key(&self, k: &str) -> Result<PublicKey, OpenError> {
        key_of(self.req(k)?, &format!("`{k}`"))
    }

    fn opt_key(&self, k: &str) -> Result<Option<PublicKey>, OpenError> {
        self.get(k).map(|_| self.key(k)).transpose()
    }

    fn bool(&self, k: &str) -> Result<bool, OpenError> {
        self.opt_bool(k)?.ok_or_else(|| damaged(format!("`{k}` is missing")))
    }

    fn opt_bool(&self, k: &str) -> Result<Option<bool>, OpenError> {
        match self.get(k) {
            None => Ok(None),
            Some(Value::Bool(b)) => Ok(Some(*b)),
            Some(_) => Err(damaged(format!("`{k}` is not true or false"))),
        }
    }

    fn list(&self, k: &str) -> Result<&'a [Value], OpenError> {
        match self.get(k) {
            None => Ok(&[]),
            Some(Value::Array(a)) => Ok(a),
            Some(_) => Err(damaged(format!("`{k}` is not a list"))),
        }
    }

    fn map_items(&self, k: &str) -> Result<Vec<(String, Value)>, OpenError> {
        match self.get(k) {
            None => Ok(Vec::new()),
            Some(Value::Map(m)) => Ok(m.clone()),
            Some(_) => Err(damaged(format!("`{k}` is not a map"))),
        }
    }
}

/// The age recipient of an identity: its ed25519 key in Montgomery form.
fn recipient(identity: &PublicKey) -> anyhow::Result<age::x25519::Recipient> {
    let vk = ed25519_dalek::VerifyingKey::from_bytes(&identity.0)
        .map_err(|_| anyhow::anyhow!("the identity key is not a valid ed25519 key"))?;
    let hrp = bech32::Hrp::parse("age").expect("a valid prefix");
    let text = bech32::encode::<bech32::Bech32>(hrp, &vk.to_montgomery().to_bytes())?;
    text.parse().map_err(|e| anyhow::anyhow!("the backup recipient: {e}"))
}

/// The age identity of a root key: the first half of SHA-512 of its seed, as the X25519 secret.
fn age_identity(root: &SecretKey) -> age::x25519::Identity {
    let mut seed = root.seed();
    let sk = ed25519_dalek::SigningKey::from_bytes(&seed);
    seed.zeroize();
    let mut scalar = sk.to_scalar_bytes();
    let hrp = bech32::Hrp::parse("age-secret-key-").expect("a valid prefix");
    let mut text = bech32::encode::<bech32::Bech32>(hrp, &scalar).expect("32 bytes encode");
    scalar.zeroize();
    let id = text.parse().expect("a valid age identity");
    text.zeroize();
    id
}

/// The X25519 recipient of an identity as age writes it (`age1…`): what `age -r` takes to encrypt to it.
pub fn recipient_text(identity: &PublicKey) -> anyhow::Result<String> {
    Ok(recipient(identity)?.to_string())
}

/// The bytes the device key signs.
fn signing_input(payload: &[u8]) -> Vec<u8> {
    [SIGN_PREFIX, payload].concat()
}

/// The sealed plaintext: the payload compressed and signed by the install's device key.
pub fn seal_plain(b: &Backup, device: &SecretKey) -> anyhow::Result<Vec<u8>> {
    let payload = zstd::bulk::compress(&cbor::encode(&b.to_value()), ZSTD_LEVEL)?;
    let sig = device.sign(&signing_input(&payload));
    Ok(cbor::encode(&map(vec![
        ("payload", Value::Bytes(payload)),
        ("signer", key(&device.public())),
        ("sig", Value::Bytes(sig.0.to_vec())),
    ])))
}

/// The backup file of `b`, signed by `device` and encrypted to `b.identity`.
pub fn seal(b: &Backup, device: &SecretKey) -> anyhow::Result<Vec<u8>> {
    let plain = seal_plain(b, device)?;
    let mut out = format!("{MAGIC}{VERSION}\n{}\n", key_to_text(&b.identity, KeyRole::Identity)).into_bytes();
    let r = recipient(&b.identity)?;
    let enc = age::Encryptor::with_recipients(std::iter::once(&r as &dyn age::Recipient))
        .map_err(|e| anyhow::anyhow!("encrypting the backup: {e}"))?;
    let mut w = enc.wrap_output(&mut out)?;
    w.write_all(&plain)?;
    w.finish()?;
    Ok(out)
}

/// The format version and identity a backup file names in its first two lines, and where its age file starts.
pub fn peek(file: &[u8]) -> Result<(PublicKey, usize), OpenError> {
    let line = |from: usize| -> Option<(&[u8], usize)> {
        let end = file[from..].iter().take(200).position(|&c| c == b'\n')?;
        Some((&file[from..from + end], from + end + 1))
    };
    let Some((first, next)) = line(0) else { return Err(OpenError::NotABackup) };
    let first = std::str::from_utf8(first).map_err(|_| OpenError::NotABackup)?;
    let version: u64 = first.strip_prefix(MAGIC).and_then(|v| v.parse().ok()).ok_or(OpenError::NotABackup)?;
    if version > VERSION {
        return Err(OpenError::Newer(version));
    }
    if version != VERSION {
        return Err(OpenError::NotABackup);
    }
    let (second, at) = line(next).ok_or_else(|| damaged("the identity line is missing"))?;
    let text = std::str::from_utf8(second).map_err(|_| damaged("the identity line is not text"))?;
    let identity = key_from_text(text, KeyRole::Identity).map_err(|e| damaged(format!("the identity line: {e}")))?;
    Ok((identity, at))
}

/// An opened backup.
#[derive(Debug)]
pub struct Opened {
    /// What it holds.
    pub backup: Backup,
    /// The device key that signed it.
    pub signer: PublicKey,
    /// The sealed plaintext, as `POST /api/backup/restore` takes it.
    pub sealed: Vec<u8>,
}

/// Opens a backup file with the root key: checks the identity, decrypts, checks the signature and the signer, and
/// reads the payload. Nothing comes back unless all of it checks out.
pub fn open(file: &[u8], root: &SecretKey) -> Result<Opened, OpenError> {
    let (identity, at) = peek(file)?;
    if identity != root.public() {
        return Err(OpenError::OtherIdentity { file: identity, given: root.public() });
    }
    let id = age_identity(root);
    let d = age::Decryptor::new(&file[at..]).map_err(|e| damaged(age_error(&e)))?;
    let mut r = d.decrypt(std::iter::once(&id as &dyn age::Identity)).map_err(|e| damaged(age_error(&e)))?;
    let mut sealed = Vec::new();
    r.read_to_end(&mut sealed).map_err(|e| damaged(format!("reading it: {e}")))?;
    let (backup, signer) = unseal(&sealed, Some(&identity))?;
    Ok(Opened { backup, signer, sealed })
}

fn age_error(e: &age::DecryptError) -> String {
    match e {
        age::DecryptError::NoMatchingKeys => "it is not encrypted to its identity's key".into(),
        e => e.to_string(),
    }
}

/// Reads a sealed plaintext: checks the signature and that the signer is a device of the backup's identity (by a
/// `device` entry among the backup's entries, with no `revoke` of it there), and that the identity is `expected`
/// when given, then reads the payload.
pub fn unseal(sealed: &[u8], expected: Option<&PublicKey>) -> Result<(Backup, PublicKey), OpenError> {
    let v = cbor::decode_strict(sealed).map_err(|e| damaged(format!("its contents: {e}")))?;
    let m = M::of(&v, "its contents")?;
    let payload = m.bytes("payload")?;
    let signer = m.key("signer")?;
    let sig: [u8; 64] = m.bytes("sig")?.try_into().map_err(|_| damaged("the signature is not 64 bytes"))?;
    if !verify(&signer, &signing_input(&payload), &Signature(sig)) {
        return Err(damaged("its signature does not match"));
    }
    let mut cbor = Vec::new();
    zstd::stream::Decoder::new(payload.as_slice())
        .and_then(|d| d.take(MAX_PAYLOAD + 1).read_to_end(&mut cbor))
        .map_err(|e| damaged(format!("decompressing it: {e}")))?;
    if cbor.len() as u64 > MAX_PAYLOAD {
        return Err(damaged("it holds more than 1 GiB"));
    }
    let v = cbor::decode_strict(&cbor).map_err(|e| damaged(format!("its payload: {e}")))?;
    let b = Backup::from_value(&v)?;
    if let Some(want) = expected
        && b.identity != *want
    {
        return Err(OpenError::OtherIdentity { file: b.identity, given: *want });
    }
    if !signer_ok(&b, &signer) {
        return Err(OpenError::Signer);
    }
    Ok((b, signer))
}

/// Whether `signer` is a device of the backup's identity by its own entries: a `device` entry for it signed by the
/// root key, and no such `revoke`.
fn signer_ok(b: &Backup, signer: &PublicKey) -> bool {
    let (mut authorised, mut revoked) = (false, false);
    for e in &b.entries {
        let Ok(entry) = decode_entry(&e.entry_bytes) else { continue };
        if entry.author != b.identity || entry.signer != b.identity {
            continue;
        }
        let signed = || verify(&b.identity, &szn_model::keys::signing_input(&e.entry_bytes), &e.sig);
        match &entry.body {
            EntryBody::Device(d) if d.key == *signer && signed() => authorised = true,
            EntryBody::Revoke(r) if r.key == *signer && signed() => revoked = true,
            _ => {}
        }
    }
    authorised && !revoked
}
