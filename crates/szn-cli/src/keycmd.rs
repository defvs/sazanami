//! `szn init`, `szn identity` and `szn device`: the commands that use the root key. The root key never goes to the daemon: entries
//! it signs are made here and handed to the daemon as wire bytes.

use std::io::{BufRead, IsTerminal, Write};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, anyhow, bail};
use serde_json::{Value, json};
use szn_daemon::client::{Client, query};
use szn_daemon::keys;
use szn_daemon::state::{self, Paths, RootSource};
use szn_model::{Device, EntryBody, EntryId, HexPrefix, KeyRole, Revoke, SecretKey, fingerprint, key_to_text, phrase};

use crate::out::s;
use crate::{Ctx, DeviceCmd, IdentityCmd, out};

/// Most entry IDs a `revoke` holds itself; more go to a keep-list blob (entries are at most 256 KiB).
const INLINE_KEEP: usize = 6000;

/// Reads a passphrase: `$SZN_PASSPHRASE`, else from the terminal without echo.
pub fn passphrase(prompt: &str, confirm: bool) -> Result<String> {
    if let Ok(p) = std::env::var("SZN_PASSPHRASE") {
        return Ok(p);
    }
    let first = read_hidden(prompt)?;
    if confirm && read_hidden("Again: ")? != first {
        bail!("the passphrases differ");
    }
    if first.is_empty() {
        bail!("empty passphrase");
    }
    Ok(first)
}

fn read_hidden(prompt: &str) -> Result<String> {
    szn_sys::term::read_hidden(prompt).map_err(|e| match e.kind() {
        std::io::ErrorKind::NotFound => anyhow!("no terminal to ask for the passphrase; set SZN_PASSPHRASE"),
        _ => e.into(),
    })
}

/// Loads a root key file, asking for its passphrase when it is encrypted.
pub fn load_root(path: &Path) -> Result<SecretKey> {
    keys::load_root(path, || passphrase(&format!("Passphrase of {}: ", path.display()), false))
}

fn default_root_out() -> Result<PathBuf> {
    let home =
        szn_daemon::config::default_root_key_dir().ok_or_else(|| anyhow!("no home folder; give --root-key-out"))?;
    Ok(home.join("sazanami-root.key"))
}

/// Reads the 24 recovery words: asked at the terminal (over one line or several), or all of standard input.
fn read_words() -> Result<SecretKey> {
    use std::io::IsTerminal;
    let stdin = std::io::stdin();
    let mut text = String::new();
    if stdin.is_terminal() {
        let mut err = std::io::stderr();
        let mut n = 0;
        while n < phrase::WORDS {
            write!(err, "{}", if n == 0 { "Recovery words: " } else { "More words: " })?;
            err.flush()?;
            let mut line = String::new();
            if stdin.lock().read_line(&mut line)? == 0 {
                break;
            }
            n += line.split_whitespace().count();
            text.push_str(&line);
            text.push(' ');
        }
    } else {
        std::io::Read::read_to_string(&mut stdin.lock(), &mut text)?;
    }
    let seed = phrase::from_words(&text).map_err(|e| anyhow!("{e}"))?;
    Ok(SecretKey::from_seed(&seed))
}

/// Prints the recovery words of a root key, numbered in four columns, with what they are for.
fn print_words(words: &str) {
    let w: Vec<&str> = words.split(' ').collect();
    let rows = w.len().div_ceil(4);
    println!("Recovery words: write them down and keep them offline. They restore the root key.");
    for r in 0..rows {
        let line: Vec<String> =
            (0..4).filter_map(|c| w.get(c * rows + r).map(|x| format!("{:>2} {x:<9}", c * rows + r + 1))).collect();
        println!("  {}", line.join("  ").trim_end());
    }
}

/// A fingerprint in groups of four characters, for reading out and comparing.
fn grouped(fp: &str) -> String {
    fp.as_bytes().chunks(4).map(|c| String::from_utf8_lossy(c).into_owned()).collect::<Vec<_>>().join(" ")
}

/// Writes a root key file that must not hold another key: an existing file with the same key is left as it is.
fn write_root(out: &Path, key: &SecretKey, with_passphrase: bool) -> Result<bool> {
    if out.exists() {
        match keys::load_root(out, || passphrase(&format!("Passphrase of {}: ", out.display()), false)) {
            Ok(k) if k.public() == key.public() => return Ok(false),
            _ => bail!("{} exists and holds another key; give another file with --root-key-out", out.display()),
        }
    }
    let pass = if with_passphrase { Some(passphrase("Passphrase for the root key: ", true)?) } else { None };
    keys::save_root(out, key, pass.as_deref())?;
    Ok(true)
}

fn root_out(given: Option<PathBuf>, default: impl FnOnce() -> Result<PathBuf>) -> Result<PathBuf> {
    match given {
        Some(p) => Ok(crate::absolute(&p)),
        None => default(),
    }
}

/// `~/sazanami-<fingerprint>.key` (a portable install: in its folder), for identities other than the first.
fn default_identity_out(identity: &szn_model::PublicKey) -> Result<PathBuf> {
    let home =
        szn_daemon::config::default_root_key_dir().ok_or_else(|| anyhow!("no home folder; give --root-key-out"))?;
    Ok(home.join(format!("sazanami-{}.key", fingerprint(identity, KeyRole::Identity))))
}

/// Lines about a new root key file.
fn root_file_advice(file: &str) {
    println!("The root key is in {file}.");
    println!("It is the identity: copy it somewhere offline (a USB stick), then delete it from this computer.");
    println!("You need it only to add or revoke devices.");
}

/// `szn init`.
pub fn init(
    ctx: &Ctx,
    with_passphrase: bool,
    root_key: Option<&Path>,
    recover: bool,
    root_key_out: Option<PathBuf>,
    label: Option<String>,
) -> Result<()> {
    let paths = Paths::new(&ctx.data_dir);
    if paths.holds_node() {
        bail!("{} already holds a node", paths.data.display());
    }
    let mut restored = None;
    let source = if let Some(p) = root_key {
        RootSource::Existing(load_root(p)?)
    } else if recover {
        let k = read_words()?;
        let out = root_out(root_key_out, default_root_out)?;
        write_root(&out, &k, with_passphrase)?;
        restored = Some(out);
        RootSource::Existing(k)
    } else {
        let out = root_out(root_key_out, default_root_out)?;
        if out.exists() {
            bail!("{} exists; give another file with --root-key-out, or join it with --root-key", out.display());
        }
        let passphrase = if with_passphrase { Some(passphrase("Passphrase for the root key: ", true)?) } else { None };
        RootSource::New { out, passphrase }
    };
    let joined = root_key.is_some();
    let r = state::init(&paths, source, label)?;
    let v = json!({
        "identity": key_to_text(&r.identity, KeyRole::Identity),
        "fp": fingerprint(&r.identity, KeyRole::Identity),
        "device": key_to_text(&r.device, KeyRole::Device),
        "data_dir": paths.data,
        "root_key_file": r.root_file.as_ref().or(restored.as_ref()),
        "words": r.words,
        "joined": joined,
        "recovered": recover,
    });
    ctx.print(&v, |v| {
        println!("Identity {}  ({})", v["identity"].as_str().unwrap_or_default(), v["fp"].as_str().unwrap_or_default());
        println!("Device   {}", v["device"].as_str().unwrap_or_default());
        println!("Data     {}", paths.data.display());
        println!();
        if let Some(w) = v["words"].as_str() {
            print_words(w);
            println!();
        }
        match v["root_key_file"].as_str() {
            Some(f) if recover => {
                println!("The root key, restored from its words, is in {f}.");
                println!("Copy it somewhere offline, then delete it from this computer.");
            }
            Some(f) => root_file_advice(f),
            None => println!("This computer is now one more device of the identity."),
        }
        println!();
        println!("Next: szn daemon, then szn library add <folder> --share");
    });
    Ok(())
}

/// The node's identities as the API lists them.
fn identities(c: &Client) -> Result<Vec<Value>> {
    Ok(c.get("/api/identities")?["identities"].as_array().cloned().unwrap_or_default())
}

/// Signs a root entry and hands it to the daemon. The root key's identity must be one of the node's.
fn submit(ctx: &Ctx, root: &SecretKey, body: EntryBody) -> Result<Value> {
    let c = ctx.client()?;
    let mine = key_to_text(&root.public(), KeyRole::Identity);
    if !identities(&c)?.iter().any(|i| i["key"].as_str() == Some(mine.as_str())) {
        bail!("{mine} is not an identity of this node; add it first with szn identity join --root-key <file>");
    }
    let e = state::sign_root(root, body)?;
    c.post("/api/entries", &json!({ "wire": hex::encode(e.to_wire()) }))
}

/// Adds an identity to the running node and, with its root key, authorises the new device key at once.
fn join(ctx: &Ctx, key: &szn_model::PublicKey, root: Option<&SecretKey>, label: Option<String>) -> Result<Value> {
    let c = ctx.client()?;
    let mut v = c.post("/api/identities", &json!({ "key": key_to_text(key, KeyRole::Identity) }))?;
    if let Some(root) = root
        && v["state"] == "waiting"
    {
        let device = szn_daemon::resolve::device_key(v["device"].as_str().unwrap_or_default())?;
        held_device(&ctx.data_dir, key, &device)?;
        let e = state::sign_root(root, EntryBody::Device(Device { key: device, label }))?;
        c.post("/api/entries", &json!({ "wire": hex::encode(e.to_wire()) }))?;
        let now = identities(&c)?;
        if let Some(i) = now.iter().find(|i| i["key"] == v["key"]) {
            v["state"] = i["state"].clone();
        }
    }
    Ok(v)
}

/// Refuses a device key that is not the one this node holds for `identity` (`identities/<szn1…>.key` of the data
/// dir, read here): the root key signs only a key of this node, whatever the API answered.
fn held_device(data_dir: &Path, identity: &szn_model::PublicKey, device: &szn_model::PublicKey) -> Result<()> {
    let path = Paths::new(data_dir).device_key(identity);
    let held = keys::load_device(&path).context("reading this node's device key for the identity")?.public();
    if held != *device {
        bail!(
            "nothing signed: the API answer names device key {}, but this node's key for the identity is {} ({}); \
             the program answering on the API port may not be this node's daemon",
            key_to_text(device, KeyRole::Device),
            key_to_text(&held, KeyRole::Device),
            path.display()
        );
    }
    Ok(())
}

/// `szn identity …`.
pub fn identity(ctx: &Ctx, cmd: IdentityCmd) -> Result<()> {
    match cmd {
        IdentityCmd::List => {
            let v = ctx.client()?.get("/api/identities")?;
            ctx.print(&v, out::identities);
        }
        IdentityCmd::Words { file } => {
            let root = load_root(&file)?;
            let v = json!({
                "identity": key_to_text(&root.public(), KeyRole::Identity),
                "fp": fingerprint(&root.public(), KeyRole::Identity),
                "words": phrase::to_words(&root.seed()),
            });
            ctx.print(&v, |v| {
                println!("Identity {}  ({})", s(&v["identity"]), s(&v["fp"]));
                println!();
                print_words(s(&v["words"]));
            });
        }
        IdentityCmd::New { passphrase: with_passphrase, root_key_out, label } => {
            let root = SecretKey::generate()?;
            let out = root_out(root_key_out, || default_identity_out(&root.public()))?;
            if out.exists() {
                bail!("{} exists; give another file with --root-key-out", out.display());
            }
            write_root(&out, &root, with_passphrase)?;
            let mut v = join(ctx, &root.public(), Some(&root), label)?;
            v["root_key_file"] = json!(out);
            v["words"] = json!(phrase::to_words(&root.seed()));
            ctx.print(&v, |v| {
                println!("Identity {}  ({})", s(&v["key"]), s(&v["fp"]));
                println!("Device   {}", s(&v["device"]));
                println!();
                print_words(s(&v["words"]));
                println!();
                root_file_advice(s(&v["root_key_file"]));
                println!();
                println!(
                    "Act as it with --as {}, e.g. szn profile set --as {} --name <name>",
                    s(&v["fp"]),
                    s(&v["fp"])
                );
            });
        }
        IdentityCmd::Join { key, root_key, recover, root_key_out, passphrase: with_passphrase, label } => {
            let (root, written) = if let Some(f) = &root_key {
                (Some(load_root(f)?), None)
            } else if recover {
                let k = read_words()?;
                let out = root_out(root_key_out, || default_identity_out(&k.public()))?;
                let new = write_root(&out, &k, with_passphrase)?;
                (Some(k), Some((out, new)))
            } else {
                (None, None)
            };
            let identity = match (&key, &root) {
                (Some(k), Some(r)) => {
                    let k = szn_daemon::resolve::identity_key(k)?;
                    if k != r.public() {
                        bail!("the root key is not the key of {}", key_to_text(&k, KeyRole::Identity));
                    }
                    k
                }
                (Some(k), None) => szn_daemon::resolve::identity_key(k)?,
                (None, Some(r)) => r.public(),
                (None, None) => bail!("give the identity's szn1… key, --root-key or --recover"),
            };
            let mut v = join(ctx, &identity, root.as_ref(), label)?;
            if let Some((out, new)) = &written {
                v["root_key_file"] = json!(out);
                v["root_key_file_written"] = json!(new);
            }
            ctx.print(&v, |v| {
                let name = v["name"].as_str().map(|n| format!("  \"{n}\"")).unwrap_or_default();
                println!("Identity    {}  ({}){name}", s(&v["key"]), s(&v["fp"]));
                println!("Device key  {}", s(&v["device"]));
                println!("Fingerprint {}", grouped(s(&v["device_fp"])));
                if let Some(f) = v["root_key_file"].as_str() {
                    if v["root_key_file_written"] == true {
                        println!("Root key    {f} (restored from its words)");
                    } else {
                        println!("Root key    {f} (already there)");
                    }
                }
                println!();
                match s(&v["state"]) {
                    "active" if v["new"] == false && root.is_none() => {
                        println!("This node already signs as this identity.")
                    }
                    "active" => println!("This node signs as this identity with --as {}.", s(&v["fp"])),
                    "revoked" => println!("This node's device key for this identity was revoked."),
                    _ => {
                        println!("Send the device key to whoever holds the identity's root key. They add it with");
                        println!("  szn device add {} --root-key <file>", s(&v["device"]));
                        println!("and check that their fingerprint is the one above, by phone or in person.");
                        println!("This node signs as the identity (--as {}) once it is added.", s(&v["fp"]));
                    }
                }
            });
        }
    }
    Ok(())
}

/// `szn device …`.
pub fn device(ctx: &Ctx, cmd: DeviceCmd) -> Result<()> {
    match cmd {
        DeviceCmd::List { as_ } => {
            let v = ctx.client()?.get(&format!("/api/devices{}", crate::as_query(&as_)))?;
            ctx.print(&v, out::devices);
        }
        DeviceCmd::Entries { key, as_ } => {
            let v = ctx.client()?.get(&format!("/api/devices/{}/entries{}", query(&key), crate::as_query(&as_)))?;
            ctx.print(&v, |v| {
                for e in v.as_array().into_iter().flatten() {
                    println!(
                        "{}  {}  {}",
                        e["id"].as_str().unwrap_or_default(),
                        out::time(&e["ts"]),
                        e["type"].as_str().unwrap_or_default()
                    );
                }
            });
        }
        DeviceCmd::Add { key, root_key, label, yes } => {
            let k = szn_daemon::resolve::device_key(&key)?;
            let root = load_root(&root_key)?;
            let interactive = !ctx.json && std::io::stdin().is_terminal() && std::io::stdout().is_terminal();
            if interactive && !yes {
                let id = root.public();
                println!(
                    "Identity    {}  ({})",
                    key_to_text(&id, KeyRole::Identity),
                    fingerprint(&id, KeyRole::Identity)
                );
                println!("Device key  {}", key_to_text(&k, KeyRole::Device));
                println!("Fingerprint {}", grouped(&fingerprint(&k, KeyRole::Device)));
                if !crate::import::ask("Is this the fingerprint the device shows? Add it? [y/N] ")? {
                    bail!("not added");
                }
            }
            let v = submit(ctx, &root, EntryBody::Device(Device { key: k, label }))?;
            ctx.print(&v, |v| {
                println!(
                    "Device added: entry {} ({})",
                    v["id"].as_str().unwrap_or_default(),
                    v["outcome"].as_str().unwrap_or_default()
                )
            });
        }
        DeviceCmd::Revoke { key, root_key, keep, keep_all } => {
            let k = szn_daemon::resolve::device_key(&key)?;
            let root = load_root(&root_key)?;
            let c = ctx.client()?;
            let mut ids: Vec<EntryId> = Vec::new();
            if keep_all {
                let as_ = Some(key_to_text(&root.public(), KeyRole::Identity));
                let listed = c.get(&format!("/api/devices/{}/entries{}", query(&key), crate::as_query(&as_)))?;
                for e in listed.as_array().into_iter().flatten() {
                    ids.push(e["id"].as_str().unwrap_or_default().parse::<EntryId>().context("entry ID")?);
                }
            }
            for k in &keep {
                ids.push(full_entry_id(ctx, k)?);
            }
            ids.sort();
            ids.dedup();
            let (keep, keep_blob) = if ids.len() > INLINE_KEEP {
                let blob = szn_model::codec::encode_keep_list(&ids);
                let h = c.post("/api/blobs", &json!({ "hex": hex::encode(&blob) }))?;
                let h = h["hash"].as_str().unwrap_or_default().parse::<szn_model::BlobHash>().context("blob hash")?;
                (Some(Vec::new()), Some(h))
            } else {
                (Some(ids.clone()), None)
            };
            let v = submit(ctx, &root, EntryBody::Revoke(Revoke { key: k, keep, keep_blob }))?;
            ctx.print(&v, |v| {
                println!(
                    "Device revoked: entry {}; {} of its entries kept",
                    v["id"].as_str().unwrap_or_default(),
                    ids.len()
                )
            });
        }
    }
    Ok(())
}

/// An entry ID from a full hex ID or a prefix the node knows.
fn full_entry_id(ctx: &Ctx, text: &str) -> Result<EntryId> {
    if let Ok(id) = text.parse::<EntryId>() {
        return Ok(id);
    }
    text.parse::<HexPrefix>().map_err(|_| anyhow!("{text}: not an entry ID"))?;
    let v = ctx.client()?.get(&format!("/api/entries/{}", query(text)))?;
    v["id"].as_str().unwrap_or_default().parse::<EntryId>().map_err(|_| anyhow!("{text}: not an entry ID"))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Security review M1: `szn identity join --root-key` signs only the device key this node holds for the identity,
    /// read from the data dir, not one named by whatever answers on the API port.
    #[test]
    fn join_signs_only_the_held_device_key() {
        let dir = std::env::temp_dir().join(format!("szn-cli-held-device-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let paths = Paths::new(&dir);
        let identity = SecretKey::generate().unwrap().public();
        let held = SecretKey::generate().unwrap();
        szn_sys::private::create_dir_all(&paths.identities()).unwrap();
        keys::save_device(&paths.device_key(&identity), &held).unwrap();
        assert!(held_device(&dir, &identity, &held.public()).is_ok());
        let other = SecretKey::generate().unwrap().public();
        let e = held_device(&dir, &identity, &other).unwrap_err().to_string();
        assert!(e.starts_with("nothing signed"), "{e}");
        let unknown = SecretKey::generate().unwrap().public();
        assert!(held_device(&dir, &unknown, &held.public()).is_err(), "no key held for that identity");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
