//! Settings shown and changed while the daemon runs (SPEC §10, `GET/POST /api/settings`). A change is written to the
//! settings file (`config.toml`), keeping the rest of the file as it is, so that it holds at the next start too; it
//! is used at once, except for the settings in [`RESTART`], which wait for a restart.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, anyhow, bail};
use serde_json::{Map, Value, json};
use szn_sys::vfs;

use crate::config::Config;
use crate::state::Node;

/// Settings whose change waits for a restart of the daemon; the others are used at once.
pub const RESTART: &[&str] = &[
    "api_listen",
    "api_host_names",
    "p2p_listen",
    "p2p_port",
    "p2p_external",
    "bootstrap",
    "net_profile",
    "mdns",
    "upnp",
    "relay_server",
    "hole_punching",
    "assume_reachable",
    "announce_per_hour",
    "announce_tick_secs",
    "record_budget",
    "rescan_minutes",
    "watch",
    "track_cache_bytes",
    "outboard_cache_bytes",
    "accuraterip",
    "ffmpeg",
    "ffprobe",
];

/// The peer-to-peer listen addresses for one port on every interface, TCP and QUIC (the default with port 0).
pub fn listen_for_port(port: u16) -> Vec<String> {
    vec![
        format!("/ip4/0.0.0.0/tcp/{port}"),
        format!("/ip4/0.0.0.0/udp/{port}/quic-v1"),
        format!("/ip6/::/tcp/{port}"),
        format!("/ip6/::/udp/{port}/quic-v1"),
    ]
}

/// The `p2p_port` of a `p2p_listen` setting: 0 when empty (any port), the port when it is [`listen_for_port`] of
/// one port (in any order), `None` for anything else.
pub fn p2p_port(listen: &[String]) -> Option<u16> {
    let Some(first) = listen.first() else { return Some(0) };
    let parts: Vec<&str> = first.split('/').collect();
    let at = parts.iter().position(|p| *p == "tcp" || *p == "udp")?;
    let port: u16 = parts.get(at + 1)?.parse().ok()?;
    let mut want = listen_for_port(port);
    let mut got = listen.to_vec();
    want.sort();
    got.sort();
    (want == got).then_some(port)
}

/// The settings as `GET /api/settings` answers (see SPEC §10).
pub fn view(node: &Node) -> Result<Value> {
    let live = node.settings();
    let dir = node.download_dir();
    let mut settings = serde_json::to_value(&live)?;
    settings["download_dir"] = json!(dir);
    settings["p2p_port"] = json!(p2p_port(&live.p2p_listen));
    let def = Config::default();
    let mut defaults = serde_json::to_value(&def)?;
    defaults["download_dir"] = json!(def.download_dir(&node.paths.data));
    defaults["p2p_port"] = json!(0);
    Ok(json!({
        "settings": settings,
        "defaults": defaults,
        "restart": RESTART,
        "pending": pending(&node.config, &live)?,
        "download_dir": dir,
        "download_dir_shared": live.download_dir_shared,
    }))
}

/// The settings changed since the start that wait for a restart.
fn pending(start: &Config, live: &Config) -> Result<Vec<&'static str>> {
    let (a, b) = (serde_json::to_value(start)?, serde_json::to_value(live)?);
    Ok(RESTART
        .iter()
        .copied()
        .filter(|k| match *k {
            "p2p_port" => a["p2p_listen"] != b["p2p_listen"],
            k => a[k] != b[k],
        })
        .collect())
}

/// `POST /api/settings`: checks every setting given (an unknown one or a bad value refuses the whole change and
/// nothing is written), writes them to the settings file, and uses at once those not in [`RESTART`] that the node
/// itself applies (the download folder and its sharing, the download options, the entry cache size,
/// `write_tag_fixes`). Returns the settings before and after; the network applies its own ([`crate::api::transfers`]).
pub fn change(node: &Node, body: &Value) -> Result<(Config, Config)> {
    let obj = body.as_object().ok_or_else(|| anyhow!("give the settings to change as an object"))?;
    if obj.is_empty() {
        bail!("no setting given");
    }
    let _one = node.settings.lock().unwrap_or_else(|e| e.into_inner());
    let old = node.settings();
    let mut merged = serde_json::to_value(&old)?;
    let fields: BTreeSet<String> = merged.as_object().map(|m| m.keys().cloned().collect()).unwrap_or_default();
    let mut keys: Vec<String> = Vec::new();
    let mut new_dir = None;
    for (k, x) in obj {
        match k.as_str() {
            "p2p_port" => {
                let port = x
                    .as_u64()
                    .and_then(|p| u16::try_from(p).ok())
                    .ok_or_else(|| anyhow!("p2p_port: a port number from 0 (any) to 65535"))?;
                merged["p2p_listen"] = json!(if port == 0 { Vec::new() } else { listen_for_port(port) });
                keys.push("p2p_listen".into());
            }
            "download_dir" => {
                let p = x.as_str().ok_or_else(|| anyhow!("download_dir: give a folder"))?;
                let dir = check_download_dir(node, Path::new(p))?;
                merged["download_dir"] = json!(dir);
                // A library folder already keeps its sharing: the setting takes it, unless given too.
                if !obj.contains_key("download_dir_shared")
                    && let Some(r) = node.store.roots()?.into_iter().find(|r| r.path == dir)
                {
                    merged["download_dir_shared"] = json!(r.shared);
                    keys.push("download_dir_shared".into());
                }
                new_dir = Some(dir);
                keys.push(k.clone());
            }
            k if fields.contains(k) => {
                // Each value on its own first, so that the message names the setting.
                let mut one = Map::new();
                one.insert(k.to_owned(), x.clone());
                serde_json::from_value::<Config>(Value::Object(one)).map_err(|e| anyhow!("{k}: {e}"))?;
                merged[k] = x.clone();
                keys.push(k.to_owned());
            }
            k => bail!("{k}: no such setting"),
        }
    }
    let new: Config = serde_json::from_value(merged).map_err(|e| anyhow!("{e}"))?;
    check(&new)?;
    let table = toml::Table::try_from(&new).context("the settings")?;
    let unset = serde_json::to_value(&new)?;
    let mut values = Vec::new();
    for k in &keys {
        let v = match k.as_str() {
            "download_dir" => {
                let d = new.download_dir.as_deref().expect("set above");
                let t =
                    d.to_str().ok_or_else(|| anyhow!("{}: the settings file takes UTF-8 paths only", d.display()))?;
                Some(toml::Value::String(t.to_owned()))
            }
            // A setting that may be unset (`backup_dir`) given as null: its line goes.
            k if unset[k].is_null() => None,
            k => Some(table.get(k).cloned().ok_or_else(|| anyhow!("{k} cannot be written"))?),
        };
        values.push((k.as_str(), v));
    }
    if let Some(dir) = &new_dir {
        vfs::create_dir_all(dir).with_context(|| format!("creating the download folder {}", dir.display()))?;
        if !vfs::is_dir(dir) {
            bail!("{} is not a folder", dir.display());
        }
    }
    let copy = new.clone();
    write_settings(&node.config_file, &values, |c| {
        let (Ok(mut a), Ok(b)) = (serde_json::to_value(&*c), serde_json::to_value(&copy)) else { return };
        for k in &keys {
            a[k] = b[k].clone();
        }
        if let Ok(x) = serde_json::from_value(a) {
            *c = x;
        }
    })?;
    node.set_settings(new.clone());
    apply(node, &old, &new, new_dir)?;
    Ok((old, new))
}

/// The download folder's sharing set as a library folder's (`POST /api/library/add`, `szn library add --share` or
/// `--no-share`): written to the settings as `download_dir_shared`, so that the next start keeps it. `folder` is the
/// canonical path of the library folder; another folder changes nothing.
pub fn download_dir_shared_set(node: &Node, folder: &Path, shared: bool) -> Result<()> {
    let _one = node.settings.lock().unwrap_or_else(|e| e.into_inner());
    let old = node.settings();
    let dl = node.download_dir();
    if old.download_dir_shared == shared || szn_sys::path::canonical(&dl).unwrap_or(dl) != folder {
        return Ok(());
    }
    let mut new = old.clone();
    new.download_dir_shared = shared;
    write_settings(&node.config_file, &[("download_dir_shared", Some(toml::Value::Boolean(shared)))], |c| {
        c.download_dir_shared = shared
    })?;
    node.set_settings(new);
    Ok(())
}

/// The checks of values beyond their types.
fn check(c: &Config) -> Result<()> {
    c.check()?;
    if c.upload_slots == 0 {
        bail!("upload_slots: at least 1");
    }
    if c.backup_auto && c.backup_dir.is_none() {
        bail!(crate::backup::auto::NO_DIR);
    }
    for (what, list) in [("p2p_listen", &c.p2p_listen), ("p2p_external", &c.p2p_external), ("bootstrap", &c.bootstrap)]
    {
        for a in list {
            a.parse::<libp2p::Multiaddr>().map_err(|e| anyhow!("{what}: {a}: {e}"))?;
        }
    }
    Ok(())
}

/// Uses the settings changed that the node applies itself.
fn apply(node: &Node, old: &Config, new: &Config, new_dir: Option<PathBuf>) -> Result<()> {
    if old.entry_cache_bytes != new.entry_cache_bytes {
        node.store.set_cache_limit(new.entry_cache_bytes)?;
    }
    if let Some(dir) = new_dir {
        let old_dir = node.download_dir();
        node.set_download_dir(dir.clone());
        add_download_dir(node)?;
        if let Ok(old_dir) = szn_sys::path::canonical(&old_dir)
            && old_dir != dir
            && let Some(r) = node.store.roots()?.into_iter().find(|r| r.path == old_dir)
            && node.store.files(r.id)?.is_empty()
            && vfs::list(&old_dir).is_ok_and(|l| l.is_empty())
        {
            node.library.remove(r.id)?;
        }
        tracing::info!("download folder: {}", dir.display());
    } else if old.download_dir_shared != new.download_dir_shared {
        add_download_dir(node)?;
    }
    Ok(())
}

/// At start: the download folder is made if missing, then added as a library folder ([`add_download_dir`]). One set
/// in the settings is made only when its parent folder exists, so that one on a drive not plugged in is not made on
/// the mount point instead; the default one is made with its parents. A folder that is missing and cannot be made,
/// or whose folder access is gone (Android), is offline, its index kept, and the node runs, so that the app can
/// change it or ask for it again (SPEC §10).
pub fn start_download_dir(node: &Node) -> Result<()> {
    let dir = node.download_dir();
    if !vfs::is_dir(&dir) && !vfs::is_fenced(&dir) {
        let made = match dir.parent() {
            _ if node.settings().download_dir.is_none() => vfs::create_dir_all(&dir),
            Some(parent) if vfs::is_dir(parent) => vfs::create_dir(&dir),
            _ => Err(std::io::Error::new(std::io::ErrorKind::NotFound, "its parent folder is missing")),
        };
        if let Err(e) = made {
            tracing::warn!("creating the download folder {}: {e}: the download folder is offline", dir.display());
            return Ok(());
        }
    }
    if let Err(e) = add_download_dir(node) {
        if !vfs::is_fenced(&node.download_dir()) {
            return Err(e);
        }
        tracing::warn!("{e:#}: the download folder is offline");
    }
    Ok(())
}

/// The download folder is a library folder (shared unless the settings say not), so finished downloads are found and
/// served like the rest of the library. From here on the node names it by its canonical path, as the library does
/// (on macOS the temporary folders, for one, are reached through a link: `/var` is `/private/var`).
pub fn add_download_dir(node: &Node) -> Result<()> {
    let dir = node.download_dir();
    vfs::create_dir_all(&dir).with_context(|| format!("creating the download folder {}", dir.display()))?;
    let dir = szn_sys::path::canonical(&dir)?;
    node.set_download_dir(dir.clone());
    let shared = node.settings().download_dir_shared;
    let roots = node.store.roots()?;
    match roots.iter().find(|r| r.path == dir) {
        Some(r) if r.shared == shared => {}
        Some(_) => {
            // Only the flag changes: the index stays.
            node.library.add_with(&dir, shared, false)?;
            if !shared {
                crate::librarian::sweep(node);
            }
        }
        None => {
            node.library.add(&dir, shared)?;
            // Inside another library folder, what that one shared below it is now this one's (SPEC §10).
            if !shared && roots.iter().any(|r| dir.starts_with(&r.path)) {
                crate::librarian::sweep(node);
            }
        }
    }
    Ok(())
}

/// A new download folder: absolute, links resolved, neither holding the node's data folder nor inside it (but its
/// default `downloads`).
fn check_download_dir(node: &Node, path: &Path) -> Result<PathBuf> {
    if !path.is_absolute() {
        bail!("the download folder must be given as an absolute path");
    }
    let dir = resolve(path)?;
    let data = &szn_sys::path::canonical(&node.paths.data).unwrap_or_else(|_| node.paths.data.clone());
    if data.starts_with(&dir) || (dir.starts_with(data) && dir != data.join("downloads")) {
        bail!("the download folder cannot hold the node's data folder or be inside it");
    }
    Ok(dir)
}

/// `path` with links resolved, the part that does not exist yet included.
fn resolve(path: &Path) -> Result<PathBuf> {
    let mut base = path;
    let mut rest = Vec::new();
    while !vfs::exists(base) {
        let (Some(name), Some(parent)) = (base.file_name(), base.parent()) else {
            bail!("{}: not a folder name", path.display());
        };
        rest.push(name);
        base = parent;
    }
    let mut p = szn_sys::path::canonical(base).with_context(|| format!("{}", base.display()))?;
    p.extend(rest.iter().rev());
    Ok(p)
}

/// Whether `line` sets `key`.
fn sets_key(line: &str, key: &str) -> bool {
    line.trim_start().strip_prefix(key).is_some_and(|rest| rest.trim_start().starts_with('='))
}

/// How many lines the value set on `lines[0]` takes: one, or more for an array, inline table or multi-line string
/// that goes on.
fn value_lines(lines: &[&str]) -> usize {
    let v = lines[0].split_once('=').map(|(_, v)| v.trim_start()).unwrap_or("");
    for quote in ["\"\"\"", "'''"] {
        if let Some(rest) = v.strip_prefix(quote) {
            if rest.contains(quote) {
                return 1;
            }
            return lines.iter().skip(1).position(|l| l.contains(quote)).map_or(lines.len(), |i| i + 2);
        }
    }
    let mut depth = 0i32;
    for (i, line) in lines.iter().enumerate() {
        let text = if i == 0 { v } else { line };
        let mut quote: Option<char> = None;
        let mut escaped = false;
        for c in text.chars() {
            match quote {
                Some('"') if escaped => escaped = false,
                Some('"') if c == '\\' => escaped = true,
                Some(q) if c == q => quote = None,
                Some(_) => {}
                None => match c {
                    '"' | '\'' => quote = Some(c),
                    '[' | '{' => depth += 1,
                    ']' | '}' => depth -= 1,
                    '#' => break,
                    _ => {}
                },
            }
        }
        if depth <= 0 {
            return i + 1;
        }
    }
    lines.len()
}

/// Sets top-level keys of the settings file to values, keeping the rest of the file as it is (a key's old value is
/// replaced where it was, over as many lines as it took; a new key goes at the end; a key without a value is removed).
/// The file written must read back as the settings it held with `change` made, else nothing is written.
#[allow(clippy::disallowed_methods, reason = "the settings file")]
fn write_settings(file: &Path, values: &[(&str, Option<toml::Value>)], change: impl FnOnce(&mut Config)) -> Result<()> {
    let old = match std::fs::read_to_string(file) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(e).with_context(|| format!("reading {}", file.display())),
    };
    let mut want: Config = toml::from_str(&old).with_context(|| format!("reading {}", file.display()))?;
    change(&mut want);
    let src: Vec<&str> = old.lines().collect();
    let mut lines = Vec::new();
    let mut done = vec![false; values.len()];
    let mut i = 0;
    while i < src.len() {
        match values.iter().position(|(k, _)| sets_key(src[i], k)) {
            Some(n) => {
                if !done[n] {
                    if let (k, Some(v)) = &values[n] {
                        lines.push(format!("{k} = {v}"));
                    }
                    done[n] = true;
                }
                i += value_lines(&src[i..]);
            }
            None => {
                lines.push(src[i].to_owned());
                i += 1;
            }
        }
    }
    for (n, (k, v)) in values.iter().enumerate() {
        if !done[n]
            && let Some(v) = v
        {
            lines.push(format!("{k} = {v}"));
        }
    }
    let new = lines.join("\n") + "\n";
    let got: Config = toml::from_str(&new).with_context(|| format!("{} could not be changed", file.display()))?;
    if serde_json::to_value(&got)? != serde_json::to_value(&want)? {
        let keys: Vec<&str> = values.iter().map(|(k, _)| *k).collect();
        bail!("{} could not be changed: set {} in it by hand", file.display(), keys.join(", "));
    }
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
    }
    // The new file reaches the disk before it replaces the old one, so that a power cut leaves one or the other whole,
    // and the rename too where a folder can be synced.
    let tmp = tmp_name(file);
    let written = (|| -> std::io::Result<()> {
        use std::io::Write;
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(new.as_bytes())?;
        f.sync_all()?;
        drop(f);
        std::fs::rename(&tmp, file)?;
        #[cfg(unix)]
        if let Some(dir) = file.parent().filter(|d| !d.as_os_str().is_empty())
            && let Ok(d) = std::fs::File::open(dir)
        {
            let _ = d.sync_all();
        }
        Ok(())
    })();
    if let Err(e) = written {
        let _ = std::fs::remove_file(&tmp);
        return Err(e).with_context(|| format!("writing {}", file.display()));
    }
    Ok(())
}

fn tmp_name(file: &Path) -> PathBuf {
    let mut name = file.file_name().unwrap_or_default().to_os_string();
    name.push(".new");
    file.with_file_name(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn set(f: &Path, v: &str) -> Result<()> {
        write_settings(f, &[("download_dir", Some(toml::Value::String(v.into())))], |c| c.download_dir = Some(v.into()))
    }

    #[test]
    fn one_key_changes_and_the_rest_stays() {
        let dir = tempfile::tempdir().unwrap();
        let f = dir.path().join("config.toml");
        set(&f, "/music/a").unwrap();
        assert_eq!(std::fs::read_to_string(&f).unwrap(), "download_dir = \"/music/a\"\n");
        std::fs::write(
            &f,
            "# mine\nmdns = false\ndownload_dir_shared = false\ndownload_dir=\"/old\"\nbootstrap = [\n  \"x\",\n]\n",
        )
        .unwrap();
        set(&f, "/music/b \"quoted\"").unwrap();
        let text = std::fs::read_to_string(&f).unwrap();
        assert!(text.starts_with("# mine\nmdns = false\ndownload_dir_shared = false\ndownload_dir = "), "{text}");
        let c = Config::load(&f).unwrap();
        assert_eq!(c.download_dir.as_deref(), Some(Path::new("/music/b \"quoted\"")));
        assert!(!c.mdns && !c.download_dir_shared);
        assert_eq!(c.bootstrap, vec!["x".to_string()]);
        // A file the edit would not keep as it was is left alone.
        let odd = "download_dir_note = 1\n";
        std::fs::write(&f, odd).unwrap();
        assert!(set(&f, "/music/c").is_err());
        assert_eq!(std::fs::read_to_string(&f).unwrap(), odd);
    }

    #[test]
    fn several_keys_and_multi_line_values() {
        let dir = tempfile::tempdir().unwrap();
        let f = dir.path().join("config.toml");
        std::fs::write(
            &f,
            "mdns = false # mine\np2p_listen = [\n  \"/ip4/0.0.0.0/tcp/1\", # [odd]\n  \"/ip6/::/tcp/1\",\n]\n\
             upload_slots = 3\nbootstrap = [\"/ip4/1.2.3.4/tcp/5\"]\n",
        )
        .unwrap();
        let listen = listen_for_port(4001);
        let values = [
            ("p2p_listen", Some(toml::Value::Array(listen.iter().map(|a| toml::Value::String(a.clone())).collect()))),
            ("upload_slots", Some(toml::Value::Integer(5))),
            ("upload_rate", Some(toml::Value::Integer(1000))),
        ];
        let l2 = listen.clone();
        write_settings(&f, &values, |c| {
            c.p2p_listen = l2;
            c.upload_slots = 5;
            c.upload_rate = 1000;
        })
        .unwrap();
        let c = Config::load(&f).unwrap();
        assert_eq!((c.upload_slots, c.upload_rate, c.mdns), (5, 1000, false));
        assert_eq!(c.p2p_listen, listen);
        assert_eq!(c.bootstrap.len(), 1);
        assert_eq!(p2p_port(&c.p2p_listen), Some(4001));
        let text = std::fs::read_to_string(&f).unwrap();
        assert!(text.starts_with("mdns = false # mine\np2p_listen = ["), "{text}");
        assert!(!text.contains("tcp/1\""), "{text}");
    }

    /// DATA-36: a key without a value goes, whatever lines it took; the other lines stay.
    #[test]
    fn a_key_without_a_value_is_removed() {
        let dir = tempfile::tempdir().unwrap();
        let f = dir.path().join("config.toml");
        std::fs::write(&f, "# mine\nbackup_dir = \"/b\"\nbootstrap = [\n  \"x\",\n]\nmdns = false\n").unwrap();
        write_settings(&f, &[("backup_dir", None), ("bootstrap", None)], |c| {
            c.backup_dir = None;
            c.bootstrap = Config::default().bootstrap;
        })
        .unwrap();
        assert_eq!(std::fs::read_to_string(&f).unwrap(), "# mine\nmdns = false\n");
        // A key the file does not set stays unset.
        write_settings(&f, &[("backup_dir", None)], |c| c.backup_dir = None).unwrap();
        assert_eq!(std::fs::read_to_string(&f).unwrap(), "# mine\nmdns = false\n");
    }

    #[test]
    fn ports() {
        assert_eq!(p2p_port(&[]), Some(0));
        let mut l = listen_for_port(7000);
        l.reverse();
        assert_eq!(p2p_port(&l), Some(7000));
        assert_eq!(p2p_port(&listen_for_port(0)), Some(0));
        assert_eq!(p2p_port(&["/ip4/127.0.0.1/tcp/7000".into()]), None);
        assert_eq!(p2p_port(&l[..3]), None);
    }
}
