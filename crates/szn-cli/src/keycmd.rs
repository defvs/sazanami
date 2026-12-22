//! `szn init`, `szn identity` and `szn device`: the commands that use the root key. The root key never goes to the daemon: entries
//! it signs are made here and handed to the daemon as wire bytes.

use std::io::{BufRead, IsTerminal, Write};
use std::path::{Path, PathBuf};

use anyhow::{Result, anyhow, bail};
use serde_json::{Value, json};
use szn_daemon::client::query;
use szn_daemon::keys;
use szn_daemon::rootkey;
use szn_daemon::state::{self, Paths, RootSource};
use szn_model::{Device, EntryBody, EntryId, HexPrefix, KeyRole, SecretKey, fingerprint, key_to_text, phrase};

use crate::out::s;
use crate::{BackupCmd, Ctx, DeviceCmd, IdentityCmd, out};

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
pub(crate) fn grouped(fp: &str) -> String {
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

/// `szn init`'s options.
pub struct InitArgs {
    /// Encrypt a new root key file with a passphrase.
    pub with_passphrase: bool,
    /// Join the identity of this root key file.
    pub root_key: Option<PathBuf>,
    /// Restore the root key from its words.
    pub recover: bool,
    /// Where to write the root key.
    pub root_key_out: Option<PathBuf>,
    /// The device's label.
    pub label: Option<String>,
    /// A backup file to restore into the new node.
    pub backup: Option<PathBuf>,
    /// Revoke the install that made the backup.
    pub revoke_old: bool,
}

/// Reads a backup file and checks that it is one (before the words are asked).
fn read_backup(path: &Path) -> Result<Vec<u8>> {
    #[allow(clippy::disallowed_methods, reason = "a file named on the command line")]
    let bytes = std::fs::read(path).map_err(|e| anyhow!("{}: {e}", path.display()))?;
    szn_daemon::backup::format::peek(&bytes).map_err(|e| anyhow!("{}: {e}", path.display()))?;
    Ok(bytes)
}

/// `szn init`.
pub fn init(ctx: &Ctx, a: InitArgs) -> Result<()> {
    let InitArgs { with_passphrase, root_key, recover, root_key_out, label, backup, revoke_old } = a;
    let paths = Paths::new(&ctx.data_dir);
    if paths.holds_node() {
        bail!("{} already holds a node", paths.data.display());
    }
    if backup.is_some() && root_key.is_none() && !recover {
        bail!("--backup restores into an existing identity: give --recover or --root-key too");
    }
    let file = backup.as_deref().map(read_backup).transpose()?;
    // The backup is opened and checked whole before anything is written.
    let check = |k: &SecretKey| -> Result<Option<szn_daemon::backup::Opened>> {
        file.as_deref().map(|f| szn_daemon::backup::restore::open(f, k)).transpose()
    };
    let mut restored = None;
    // The root key file written from the words now (not one that was there with the same key).
    let mut written = None;
    let mut opened = None;
    let source = if let Some(p) = &root_key {
        let k = load_root(p)?;
        opened = check(&k)?;
        RootSource::Existing(k)
    } else if recover {
        let k = read_words()?;
        opened = check(&k)?;
        let out = root_out(root_key_out, default_root_out)?;
        if write_root(&out, &k, with_passphrase)? {
            written = Some(out.clone());
        }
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
    let root = match &source {
        RootSource::Existing(k) => Some(SecretKey::from_seed(&k.seed())),
        RootSource::New { .. } => None,
    };
    let joined = root_key.is_some();
    // The setup and the restore of the backup into the new node are one step: when the restore fails, the node is
    // taken away again, and so is the root key file written from the words, so that the command can be run again.
    let made = state::init_then(&paths, source, label, |_| match (&opened, &root) {
        (Some(o), Some(root)) => {
            let config = ctx.config_file().ok_or_else(|| anyhow!("no folder for the settings file"))?;
            let node = state::Node::open(paths.clone(), szn_daemon::config::Config::load(&config)?, config)?;
            let opts = szn_daemon::backup::restore::RestoreOptions { settings: true, folders: true, revoke_old };
            szn_daemon::backup::restore::restore_offline(&node, o, root, &opts).map(Some)
        }
        _ => Ok(None),
    });
    let (r, restored_report) = match made {
        Ok(m) => m,
        Err(e) => {
            if let Some(f) = &written {
                #[allow(clippy::disallowed_methods, reason = "the root key file this command wrote")]
                let _ = std::fs::remove_file(f);
            }
            return Err(e);
        }
    };
    let mut v = json!({
        "identity": key_to_text(&r.identity, KeyRole::Identity),
        "fp": fingerprint(&r.identity, KeyRole::Identity),
        "device": key_to_text(&r.device, KeyRole::Device),
        "data_dir": paths.data,
        "root_key_file": r.root_file.as_ref().or(restored.as_ref()),
        "words": r.words,
        "joined": joined,
        "recovered": recover,
    });
    if let Some(report) = restored_report {
        v["restored"] = report;
    }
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
        if v["restored"].is_object() {
            out::restored(&v["restored"]);
            println!();
            println!("Next: szn daemon");
        } else {
            println!("Next: szn daemon, then szn library add <folder> --share");
        }
    });
    Ok(())
}

/// `szn backup …`.
pub fn backup(ctx: &Ctx, cmd: BackupCmd) -> Result<()> {
    match cmd {
        BackupCmd::Save { file, no_blobs } => {
            let path = crate::absolute(&file);
            if path.exists() {
                #[allow(clippy::disallowed_methods, reason = "a file named on the command line")]
                let head = std::fs::read(&path).unwrap_or_default();
                if szn_daemon::backup::format::peek(&head).is_err() {
                    bail!("{} exists and is not a backup file", path.display());
                }
            }
            let c = ctx.client()?;
            let bytes = c.get_bytes(&format!("/api/backup/file?blobs={}", !no_blobs))?;
            szn_daemon::backup::write_private(&path, &bytes)?;
            let v = json!({ "path": path, "size": bytes.len() });
            ctx.print(&v, |v| println!("Saved {} ({} bytes)", s(&v["path"]), v["size"]));
        }
        BackupCmd::Restore { file, root_key, settings, folders, revoke_old } => {
            let bytes = read_backup(&file)?;
            let c = ctx.client()?;
            let root = match &root_key {
                Some(p) => load_root(p)?,
                None => read_words()?,
            };
            let opened = szn_daemon::backup::restore::open(&bytes, &root)?;
            let opts = szn_daemon::backup::restore::RestoreOptions { settings, folders, revoke_old };
            let v = szn_daemon::backup::restore::restore(&c, &opened, &root, &opts)?;
            ctx.print(&v, out::restored);
        }
        BackupCmd::Status => {
            let v = ctx.client()?.get("/api/backup")?;
            ctx.print(&v, out::backup_status);
        }
    }
    Ok(())
}

/// Signs a root entry and hands it to the daemon. The root key's identity must be one of the node's.
fn submit(ctx: &Ctx, root: &SecretKey, body: EntryBody) -> Result<Value> {
    rootkey::submit(&ctx.client()?, root, body)
}

/// Adds an identity to the running node and, with its root key, authorises the new device key at once.
fn join(ctx: &Ctx, key: &szn_model::PublicKey, root: Option<&SecretKey>, label: Option<String>) -> Result<Value> {
    rootkey::join(&ctx.client()?, &ctx.data_dir, key, root, label)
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
            let mut ids: Vec<EntryId> = if keep_all { rootkey::device_entries(&c, &root, &k)? } else { Vec::new() };
            for k in &keep {
                ids.push(full_entry_id(ctx, k)?);
            }
            let (v, kept) = rootkey::revoke(&c, &root, &k, ids)?;
            ctx.print(&v, |v| {
                println!("Device revoked: entry {}; {} of its entries kept", v["id"].as_str().unwrap_or_default(), kept)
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
