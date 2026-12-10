//! `szn import`: the review of a release before signing (SPEC §12). Every file is shown with its role, findings are
//! highlighted in the log, cue and playlist text, files can be dropped and fields set before signing.

use std::io::{BufRead, IsTerminal, Write};
use std::path::PathBuf;
use std::time::Duration;

use anyhow::{Result, bail};
use clap::Args;
use serde_json::{Value, json};
use szn_daemon::client::{Client, query};

use crate::{Ctx, clean, out, pairs};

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
    /// Sign as this identity of the node (its key, the start of its fingerprint, or its profile name).
    #[arg(long = "as", value_name = "IDENTITY")]
    as_: Option<String>,
    /// Sign the record for this private group (its ID or name), as the node's identity in it; members only see it.
    #[arg(long, value_name = "GROUP", conflicts_with_all = ["share", "no_share"])]
    group: Option<String>,
    /// When others cannot download the release (its folder is not shared), share that folder before signing.
    #[arg(long, conflicts_with = "no_share")]
    share: bool,
    /// Sign without sharing the release's folder, and without asking.
    #[arg(long)]
    no_share: bool,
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

/// Whether `szn import` can ask questions: stdin and stdout are terminals, and the output is not JSON.
fn interactive(ctx: &Ctx) -> bool {
    !ctx.json && std::io::stdin().is_terminal() && std::io::stdout().is_terminal()
}

/// Runs `szn import`.
pub fn run(ctx: &Ctx, a: ImportArgs) -> Result<()> {
    let c = ctx.client()?;
    let choice = if a.share {
        Some(true)
    } else if a.no_share {
        Some(false)
    } else {
        None
    };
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
        return sign(ctx, &c, id, choice, who(&a), false);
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
    let group = audience(&c, &v, who(&a))?;
    ctx.print(&v, |v| out::review(v, a.full, &clean::out(&group)));
    let interactive = interactive(ctx);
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
        return sign(ctx, &c, id, choice, who(&a), !ctx.json);
    }
    if !interactive {
        if !ctx.json {
            println!();
            let g = a.group.as_deref().map(|g| format!(" --group {}", shell_word(g))).unwrap_or_default();
            println!(
                "{}",
                clean::out_text(&format!(
                    "Not signed. Sign with: szn import --sign {id}{g}   (or discard: szn import --discard {id})"
                ))
            );
        }
        return Ok(());
    }
    review_loop(ctx, &c, id, a.full, choice, who(&a), &group)
}

/// Who signs: `--as` and `--group`.
#[derive(Clone, Copy)]
struct Who<'a> {
    as_: Option<&'a str>,
    group: Option<&'a str>,
}

fn who(a: &ImportArgs) -> Who<'_> {
    Who { as_: a.as_.as_deref(), group: a.group.as_deref() }
}

/// The group a record signed from an import would be for (SPEC §13): the one `--group` names, else the group of the
/// record it supersedes; `{id, name}`, or null for a public record.
fn audience(c: &Client, view: &Value, who: Who<'_>) -> Result<Value> {
    if let Some(g) = who.group {
        let v = c.get(&format!("/api/groups/{}", query(g)))?;
        return Ok(json!({ "id": v["id"], "name": v["name"] }));
    }
    match view["supersedes"].as_str() {
        Some(e) => Ok(c.get(&format!("/api/entries/{}", query(e)))?["group"].clone()),
        None => Ok(Value::Null),
    }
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
            eprintln!("Reading and decoding {} …", clean::err_text(v["path"].as_str().unwrap_or_default()));
            said = true;
        }
        std::thread::sleep(Duration::from_millis(300));
    }
}

/// What signing does about a release that others cannot download (its folder is not shared).
#[derive(Debug, PartialEq, Eq)]
enum Plan {
    /// Sign: the folder is shared, `--no-share`, or the import cannot be signed (the sign call says why).
    Sign,
    /// Share the folder, then sign (`--share`, or the user said yes).
    Share,
    /// Ask at the terminal.
    Ask,
    /// Without a terminal: warn, do not share, sign.
    Warn,
}

/// The plan for an import's view, the `--share`/`--no-share` choice and whether the command can ask.
fn plan(v: &Value, choice: Option<bool>, interactive: bool) -> Plan {
    if v["sharing"].is_null() || v["state"] != "ready" || v["blocked"] == true {
        return Plan::Sign;
    }
    match choice {
        Some(true) => Plan::Share,
        Some(false) => Plan::Sign,
        None if interactive => Plan::Ask,
        None => Plan::Warn,
    }
}

/// The question asked at the terminal, from the `sharing` of an import's view.
fn question(sharing: &Value) -> String {
    let folder = sharing["folder"].as_str().unwrap_or_default();
    if sharing["library"] == true {
        return format!("Share the library folder {folder}? [y/N] ");
    }
    match sharing["others"].as_u64().unwrap_or(0) {
        0 => format!("Share {folder} as a new library folder? [y/N] "),
        1 => format!("Share {folder} as a new library folder, with the 1 other file or folder in it? [y/N] "),
        n => format!("Share {folder} as a new library folder, with the {n} other files and folders in it? [y/N] "),
    }
}

/// The warning printed without a terminal, from the `sharing` of an import's view.
fn warning(sharing: &Value) -> Option<String> {
    let line = out::not_shared(sharing)?;
    let folder = sharing["folder"].as_str().unwrap_or_default();
    let mut w = String::from("warning: ");
    let mut chars = line.chars();
    w.extend(chars.next().map(|c| c.to_ascii_lowercase()));
    w.extend(chars);
    w.push_str(&format!(" To share it: szn import --share, or szn library add {} --share", shell_word(folder)));
    Some(w)
}

/// A word for a shell command line: as it is when it is safe, else in single quotes.
fn shell_word(s: &str) -> String {
    if !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric() || b"/._-+,:@%=".contains(&b)) {
        s.to_owned()
    } else {
        format!("'{}'", s.replace('\'', r"'\''"))
    }
}

/// Whether an answer to a `[y/N]` question is yes (anything else, an empty line included, is no).
fn yes(answer: &str) -> bool {
    matches!(answer.trim().to_ascii_lowercase().as_str(), "y" | "yes")
}

/// Asks a `[y/N]` question at the terminal; anything but `y` or `yes` (a plain Enter or the end of input included) is
/// no.
pub(crate) fn ask(q: &str) -> Result<bool> {
    print!("{q}");
    std::io::stdout().flush()?;
    let mut line = String::new();
    if std::io::stdin().lock().read_line(&mut line)? == 0 {
        println!();
        return Ok(false);
    }
    Ok(yes(&line))
}

/// Signs an import. When others could not download the release, first shares its folder (`choice` true), or asks at
/// the terminal (`choice` none), or warns without one; `shown` says whether the review screen, which says so too,
/// was printed.
fn sign(ctx: &Ctx, c: &Client, id: u64, choice: Option<bool>, who: Who<'_>, shown: bool) -> Result<()> {
    let view = c.get(&format!("/api/import/{id}"))?;
    let sharing = &view["sharing"];
    // A record for a group is for its members: sharing the folder publicly is not offered.
    let plan = if audience(c, &view, who)?.is_object() { Plan::Sign } else { plan(&view, choice, interactive(ctx)) };
    let share = match plan {
        Plan::Sign => false,
        Plan::Share => true,
        Plan::Ask => {
            if !shown && let Some(line) = out::not_shared(sharing) {
                println!("{}", clean::out_text(&line));
            }
            ask(&clean::out_text(&question(sharing)))?
        }
        Plan::Warn => {
            if let Some(w) = warning(sharing) {
                eprintln!("{}", clean::err_text(&w));
            }
            false
        }
    };
    if share {
        let folder = sharing["folder"].as_str().ok_or_else(|| anyhow::anyhow!("no folder to share"))?;
        let r = c.post("/api/library/add", &json!({ "path": folder, "shared": true, "scan": true }))?;
        if !ctx.json {
            out::library_added(&clean::out(&r), &Value::Null);
        }
    }
    let v = c.post(&format!("/api/import/{id}/sign"), &json!({ "as": who.as_, "group": who.group }))?;
    ctx.print(&v, |v| {
        println!("Signed: record {}", v["entry"].as_str().unwrap_or_default());
        if let Some(g) = v["group"]["name"].as_str() {
            println!("        for the group {}", clean::out_text(g));
        }
        println!("        version {}", v["version"].as_str().unwrap_or_default());
        if let Some(s) = v["log_score"].as_u64() {
            println!("        log score {s}{}", if v["accurate_rip"] == true { ", AccurateRip: accurate" } else { "" });
        }
        if !shown && let Some(line) = not_shared_with_group(&view, &v["group"]) {
            println!("{}", clean::out_text(&line));
        }
    });
    Ok(())
}

/// The line saying that the members of the group a record is for (`group`, `{id, name}`) cannot download the release,
/// from the import view's `shared_with` and `sharing` (`None` when they can, or for a public record).
pub(crate) fn not_shared_with_group(view: &Value, group: &Value) -> Option<String> {
    let (id, name) = (group["id"].as_str()?, group["name"].as_str()?);
    let w = &view["shared_with"];
    let groups: Vec<&str> = w["groups"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
    if groups.contains(&id) {
        return None;
    }
    // `--group` sets the folder's groups: the ones it has stay.
    let (folder, flags) = match w["folder"].as_str() {
        Some(f) => (f, groups.iter().map(|g| format!(" --group {}", &g[..8.min(g.len())])).collect::<String>()),
        None => (view["sharing"]["folder"].as_str()?, " --no-share".to_owned()),
    };
    Some(format!(
        "Members of {name} cannot download this release: its folder is not shared with the group. To share it: \
         szn library add {}{flags} --group {}",
        shell_word(folder),
        shell_word(name)
    ))
}

fn review_loop(
    ctx: &Ctx,
    c: &Client,
    id: u64,
    mut full: bool,
    choice: Option<bool>,
    who: Who<'_>,
    group: &Value,
) -> Result<()> {
    let group = clean::out(group);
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
            out::review(&clean::out(&v), full, &group);
            Ok(())
        };
        let r = match cmd {
            "s" | "sign" => return sign(ctx, c, id, choice, who, true),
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
                c.get(&format!("/api/import/{id}")).map(|v| out::review(&clean::out(&v), true, &group))
            }
            _ => {
                println!("?");
                Ok(())
            }
        };
        if let Err(e) = r {
            println!("{}", clean::out_text(&format!("{e:#}")));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn view(sharing: Value) -> Value {
        json!({ "id": 1, "state": "ready", "blocked": false, "sharing": sharing })
    }

    #[test]
    fn plans() {
        let lib = json!({ "folder": "/music/private", "library": true });
        for (choice, interactive, want) in [
            (None, true, Plan::Ask),
            (None, false, Plan::Warn),
            (Some(true), true, Plan::Share),
            (Some(true), false, Plan::Share),
            (Some(false), true, Plan::Sign),
            (Some(false), false, Plan::Sign),
        ] {
            assert_eq!(plan(&view(lib.clone()), choice, interactive), want, "{choice:?} {interactive}");
            assert_eq!(plan(&view(Value::Null), choice, interactive), Plan::Sign, "shared: {choice:?} {interactive}");
        }
        // An import that cannot be signed: no question (the sign call says why).
        let mut blocked = view(lib.clone());
        blocked["blocked"] = json!(true);
        assert_eq!(plan(&blocked, None, true), Plan::Sign);
        assert_eq!(plan(&blocked, Some(true), true), Plan::Sign);
        let mut running = view(lib);
        running["state"] = json!("running");
        assert_eq!(plan(&running, None, false), Plan::Sign);
    }

    #[test]
    fn questions_and_warnings() {
        let lib = json!({ "folder": "/music/private", "library": true });
        let rip = json!({ "folder": "/home/u/rips/Tidewater Glass", "library": false, "others": 0 });
        let one = json!({ "folder": "/home/u/in", "library": false, "others": 1 });
        let zip = json!({ "folder": "/home/u/Downloads", "library": false, "others": 37 });
        assert_eq!(question(&lib), "Share the library folder /music/private? [y/N] ");
        assert_eq!(question(&rip), "Share /home/u/rips/Tidewater Glass as a new library folder? [y/N] ");
        assert_eq!(
            question(&one),
            "Share /home/u/in as a new library folder, with the 1 other file or folder in it? [y/N] "
        );
        assert_eq!(
            question(&zip),
            "Share /home/u/Downloads as a new library folder, with the 37 other files and folders in it? [y/N] "
        );
        assert_eq!(
            out::not_shared(&lib).unwrap(),
            "The library folder /music/private is not shared: others cannot download this release."
        );
        assert_eq!(
            warning(&lib).unwrap(),
            "warning: the library folder /music/private is not shared: others cannot download this release. To share \
             it: szn import --share, or szn library add /music/private --share"
        );
        assert_eq!(
            warning(&rip).unwrap(),
            "warning: /home/u/rips/Tidewater Glass is not in a library folder: others cannot download this release. \
             To share it: szn import --share, or szn library add '/home/u/rips/Tidewater Glass' --share"
        );
        assert_eq!(out::not_shared(&Value::Null), None);
        assert_eq!(warning(&Value::Null), None);
    }

    #[test]
    fn answers_and_shell_words() {
        for a in ["y", "Y", "yes", " YES \n", "y\n"] {
            assert!(yes(a), "{a:?}");
        }
        for a in ["", "\n", "n", "N\n", "no", "maybe", "yy", "ye s"] {
            assert!(!yes(a), "{a:?}");
        }
        assert_eq!(shell_word("/music/a_b-c.d"), "/music/a_b-c.d");
        assert_eq!(shell_word("/music/It's Here"), r"'/music/It'\''s Here'");
        assert_eq!(shell_word("/music/音楽"), "'/music/音楽'");
        assert_eq!(shell_word(""), "''");
    }
}
