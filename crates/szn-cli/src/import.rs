//! `szn import`: the review of a release before signing (SPEC §12). Every file is shown with its role, findings are
//! highlighted in the log, cue and playlist text, files can be dropped and fields set before signing.

use std::io::{BufRead, IsTerminal, Write};
use std::path::PathBuf;
use std::time::Duration;

use anyhow::{Result, bail};
use clap::Args;
use serde_json::{Value, json};
use szn_daemon::client::Client;

use crate::{Ctx, out, pairs};

#[derive(Args)]
pub struct ImportArgs {
    /// The release folder or ZIP.
    path: Option<PathBuf>,
    /// List rip folders, ZIPs and store downloads found in the library folders.
    #[arg(long, conflicts_with = "path")]
    candidates: bool,
    /// A store download (digital release).
    #[arg(long)]
    digital: bool,
    /// The store's name (digital).
    #[arg(long, value_name = "NAME")]
    store: Option<String>,
    /// The release's page at the store (digital).
    #[arg(long)]
    url: Option<String>,
    /// The files are exactly as the store sent them (digital).
    #[arg(long)]
    as_downloaded: bool,
    /// The record this one replaces.
    #[arg(long, value_name = "ENTRY")]
    supersedes: Option<String>,
    /// A record field, repeatable: --set title="…" (title, artist, title_latin, artist_latin, catalog, event, label,
    /// date, comment, ripper, folder, mb_release, mb_release_group, vgmdb).
    #[arg(long = "set", value_name = "FIELD=VALUE")]
    set: Vec<String>,
    /// Leave a file (or a folder and what is below it) out of the record, repeatable.
    #[arg(long, value_name = "PATH")]
    drop: Vec<String>,
    /// Take back a dropped file (with --review).
    #[arg(long, value_name = "PATH", requires = "review")]
    undrop: Vec<String>,
    /// Sign without asking when nothing blocks.
    #[arg(long, short)]
    yes: bool,
    /// Print the whole text of logs, cues and playlists, and the tags.
    #[arg(long)]
    full: bool,
    /// Imports waiting for review.
    #[arg(long, conflicts_with = "path")]
    list: bool,
    /// Show (and edit, with --drop/--undrop/--set) an import waiting for review.
    #[arg(long, value_name = "ID", conflicts_with = "path")]
    review: Option<u64>,
    /// Sign an import waiting for review.
    #[arg(long, value_name = "ID", conflicts_with = "path")]
    sign: Option<u64>,
    /// Discard an import waiting for review.
    #[arg(long, value_name = "ID", conflicts_with = "path")]
    discard: Option<u64>,
}

fn fields(a: &ImportArgs) -> Result<std::collections::BTreeMap<String, String>> {
    let mut set = pairs(&a.set)?;
    if a.digital || a.store.is_some() || a.url.is_some() || a.as_downloaded {
        set.insert("kind".into(), "digital".into());
    }
    if let Some(s) = &a.store {
        set.insert("store".into(), s.clone());
    }
    if let Some(u) = &a.url {
        set.insert("url".into(), u.clone());
    }
    if a.as_downloaded {
        set.insert("as_downloaded".into(), "true".into());
    }
    if let Some(s) = &a.supersedes {
        set.insert("supersedes".into(), s.clone());
    }
    Ok(set)
}

/// Runs `szn import`.
pub fn run(ctx: &Ctx, a: ImportArgs) -> Result<()> {
    let c = ctx.client()?;
    if a.candidates {
        let v = c.get("/api/import/candidates")?;
        ctx.print(&v, out::candidates);
        return Ok(());
    }
    if a.list {
        let v = c.get("/api/import")?;
        ctx.print(&v, |v| {
            for j in v.as_array().into_iter().flatten() {
                println!(
                    "{:>4}  {:<7}  {}",
                    j["id"],
                    j["state"].as_str().unwrap_or_default(),
                    j["path"].as_str().unwrap_or_default()
                );
            }
        });
        return Ok(());
    }
    if let Some(id) = a.discard {
        let v = c.post(&format!("/api/import/{id}/discard"), &json!({}))?;
        ctx.print(&v, |_| println!("Discarded import {id}"));
        return Ok(());
    }
    if let Some(id) = a.sign {
        return sign(ctx, &c, id);
    }
    let id = if let Some(id) = a.review {
        let set = fields(&a)?;
        if !set.is_empty() || !a.drop.is_empty() || !a.undrop.is_empty() {
            c.post(&format!("/api/import/{id}/edit"), &json!({ "set": set, "drop": a.drop, "undrop": a.undrop }))?;
        }
        id
    } else {
        let Some(path) = &a.path else { bail!("which folder or ZIP? (or --candidates, --list)") };
        let v = c.post("/api/import", &json!({ "path": crate::absolute(path), "set": fields(&a)?, "drop": a.drop }))?;
        v["id"].as_u64().ok_or_else(|| anyhow::anyhow!("no import ID"))?
    };
    let v = wait(&c, id, ctx.json)?;
    if v["state"] == "failed" {
        ctx.print(&v, |_| {});
        bail!("{}", v["error"].as_str().unwrap_or("the import failed"));
    }
    ctx.print(&v, |v| out::review(v, a.full));
    let interactive = !ctx.json && std::io::stdin().is_terminal() && std::io::stdout().is_terminal();
    if v["blocked"] == true {
        if !ctx.json {
            println!();
            println!(
                "Signing is blocked (see the findings marked BLOCKING). Fix or remove those files where they are,"
            );
            println!("then import the folder again.");
        }
        if !interactive {
            std::process::exit(3);
        }
    }
    if a.yes {
        return sign(ctx, &c, id);
    }
    if !interactive {
        if !ctx.json {
            println!();
            println!("Not signed. Sign with: szn import --sign {id}   (or discard: szn import --discard {id})");
        }
        return Ok(());
    }
    review_loop(ctx, &c, id, a.full)
}

/// Waits for the importer.
fn wait(c: &Client, id: u64, quiet: bool) -> Result<Value> {
    let mut said = false;
    loop {
        let v = c.get(&format!("/api/import/{id}"))?;
        if v["state"] != "running" {
            return Ok(v);
        }
        if !said && !quiet {
            eprintln!("Reading and decoding {} …", v["path"].as_str().unwrap_or_default());
            said = true;
        }
        std::thread::sleep(Duration::from_millis(300));
    }
}

fn sign(ctx: &Ctx, c: &Client, id: u64) -> Result<()> {
    let v = c.post(&format!("/api/import/{id}/sign"), &json!({}))?;
    ctx.print(&v, |v| {
        println!("Signed: record {}", v["entry"].as_str().unwrap_or_default());
        println!("        version {}", v["version"].as_str().unwrap_or_default());
        if let Some(s) = v["log_score"].as_u64() {
            println!("        log score {s}{}", if v["accurate_rip"] == true { ", AccurateRip: accurate" } else { "" });
        }
    });
    Ok(())
}

fn review_loop(ctx: &Ctx, c: &Client, id: u64, mut full: bool) -> Result<()> {
    let stdin = std::io::stdin();
    loop {
        println!();
        print!("[s]ign  [d]rop PATH  [u]ndrop PATH  [e]dit FIELD=VALUE  [f]ull text  [l]ater  [x] discard > ");
        std::io::stdout().flush()?;
        let mut line = String::new();
        if stdin.lock().read_line(&mut line)? == 0 {
            println!();
            println!("Kept for later: szn import --review {id}");
            return Ok(());
        }
        let line = line.trim();
        let (cmd, arg) = line.split_once(' ').map(|(a, b)| (a, b.trim())).unwrap_or((line, ""));
        let edit = |body: Value| -> Result<()> {
            let v = c.post(&format!("/api/import/{id}/edit"), &body)?;
            out::review(&v, full);
            Ok(())
        };
        let r = match cmd {
            "s" | "sign" => return sign(ctx, c, id),
            "l" | "later" | "q" | "quit" => {
                println!("Kept for later: szn import --review {id}");
                return Ok(());
            }
            "x" | "discard" => {
                c.post(&format!("/api/import/{id}/discard"), &json!({}))?;
                println!("Discarded.");
                return Ok(());
            }
            "d" | "drop" if !arg.is_empty() => edit(json!({ "drop": [arg] })),
            "u" | "undrop" if !arg.is_empty() => edit(json!({ "undrop": [arg] })),
            "e" | "edit" if arg.contains('=') => {
                let (k, v) = arg.split_once('=').unwrap_or_default();
                edit(json!({ "set": { k.trim(): v } }))
            }
            "f" | "full" => {
                full = true;
                c.get(&format!("/api/import/{id}")).map(|v| out::review(&v, true))
            }
            _ => {
                println!("?");
                Ok(())
            }
        };
        if let Err(e) = r {
            println!("{e:#}");
        }
    }
}
