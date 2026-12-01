//! `szn init` and `szn device`: the commands that use the root key. The root key never goes to the daemon: entries
//! it signs are made here and handed to the daemon as wire bytes.

use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, anyhow, bail};
use serde_json::{Value, json};
use szn_daemon::client::query;
use szn_daemon::keys;
use szn_daemon::state::{self, Paths, RootSource};
use szn_model::{Device, EntryBody, EntryId, HexPrefix, KeyRole, Revoke, SecretKey, fingerprint, key_to_text};

use crate::{Ctx, DeviceCmd, out};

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
    let tty = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open("/dev/tty")
        .map_err(|_| anyhow!("no terminal to ask for the passphrase; set SZN_PASSPHRASE"))?;
    let stty = |arg: &str| std::process::Command::new("stty").arg(arg).stdin(tty.try_clone()?).status();
    let mut w = tty.try_clone()?;
    write!(w, "{prompt}")?;
    w.flush()?;
    let _ = stty("-echo");
    let mut line = String::new();
    let r = std::io::BufReader::new(tty.try_clone()?).read_line(&mut line);
    let _ = stty("echo");
    writeln!(w)?;
    r?;
    Ok(line.trim_end_matches(['\n', '\r']).to_owned())
}

/// Loads a root key file, asking for its passphrase when it is encrypted.
pub fn load_root(path: &Path) -> Result<SecretKey> {
    keys::load_root(path, || passphrase(&format!("Passphrase of {}: ", path.display()), false))
}

fn default_root_out() -> Result<PathBuf> {
    let home = dirs::home_dir().ok_or_else(|| anyhow!("no home folder; give --root-key-out"))?;
    Ok(home.join("sazanami-root.key"))
}

/// `szn init`.
pub fn init(
    ctx: &Ctx,
    with_passphrase: bool,
    root_key: Option<&Path>,
    root_key_out: Option<PathBuf>,
    label: Option<String>,
) -> Result<()> {
    let paths = Paths::new(&ctx.data_dir);
    let source = match root_key {
        Some(p) => RootSource::Existing(load_root(p)?),
        None => {
            let out = match root_key_out {
                Some(p) => crate::absolute(&p),
                None => default_root_out()?,
            };
            if out.exists() {
                bail!("{} exists; give another file with --root-key-out, or join it with --root-key", out.display());
            }
            let passphrase =
                if with_passphrase { Some(passphrase("Passphrase for the root key: ", true)?) } else { None };
            RootSource::New { out, passphrase }
        }
    };
    let joined = matches!(source, RootSource::Existing(_));
    let r = state::init(&paths, source, label)?;
    let v = json!({
        "identity": key_to_text(&r.identity, KeyRole::Identity),
        "fp": fingerprint(&r.identity, KeyRole::Identity),
        "device": key_to_text(&r.device, KeyRole::Device),
        "data_dir": paths.data,
        "root_key_file": r.root_file,
        "joined": joined,
    });
    ctx.print(&v, |v| {
        println!("Identity {}  ({})", v["identity"].as_str().unwrap_or_default(), v["fp"].as_str().unwrap_or_default());
        println!("Device   {}", v["device"].as_str().unwrap_or_default());
        println!("Data     {}", paths.data.display());
        if let Some(f) = v["root_key_file"].as_str() {
            println!();
            println!("The root key is in {f}.");
            println!(
                "It is your identity: copy it somewhere offline (a USB stick), then delete it from this computer."
            );
            println!("You need it only to add or revoke devices.");
        } else {
            println!("This computer is now one more device of the identity.");
        }
        println!();
        println!("Next: szn daemon, then szn library add <folder> --share");
    });
    Ok(())
}

/// Signs a root entry and hands it to the daemon.
fn submit(ctx: &Ctx, root: &SecretKey, body: EntryBody) -> Result<Value> {
    let c = ctx.client()?;
    let identity = c.get("/api/link")?;
    let mine = key_to_text(&root.public(), KeyRole::Identity);
    if identity["key"].as_str() != Some(mine.as_str()) {
        bail!("this root key is not the identity of the node ({})", identity["key"].as_str().unwrap_or_default());
    }
    let e = state::sign_root(root, body)?;
    c.post("/api/entries", &json!({ "wire": hex::encode(e.to_wire()) }))
}

/// `szn device …`.
pub fn device(ctx: &Ctx, cmd: DeviceCmd) -> Result<()> {
    match cmd {
        DeviceCmd::List => {
            let v = ctx.client()?.get("/api/devices")?;
            ctx.print(&v, out::devices);
        }
        DeviceCmd::Entries { key } => {
            let v = ctx.client()?.get(&format!("/api/devices/{}/entries", query(&key)))?;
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
        DeviceCmd::Add { key, root_key, label } => {
            let k = szn_daemon::resolve::device_key(&key)?;
            let root = load_root(&root_key)?;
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
                let listed = c.get(&format!("/api/devices/{}/entries", query(&key)))?;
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
