//! Text output of the `szn` commands (the `--json` output is the API's answer as is).

use serde_json::Value;

pub fn s(v: &Value) -> &str {
    v.as_str().unwrap_or_default()
}

/// The first 12 characters of a hex ID.
pub fn short(v: &Value) -> String {
    s(v).chars().take(12).collect()
}

fn color() -> bool {
    std::env::var_os("NO_COLOR").is_none() && szn_sys::term::stdout_colours()
}

/// Marks text: reverse video on a terminal, `[[…]]` elsewhere.
fn mark(text: &str, severity: &str) -> String {
    if color() {
        let c = match severity {
            "blocking" => "1;7;31",
            "warning" => "1;7;33",
            _ => "1;7",
        };
        format!("\x1b[{c}m{text}\x1b[0m")
    } else {
        format!("[[{text}]]")
    }
}

fn bold(text: &str) -> String {
    if color() { format!("\x1b[1m{text}\x1b[0m") } else { text.to_owned() }
}

/// Bytes as KiB/MiB/GiB.
pub fn bytes(n: u64) -> String {
    const U: [&str; 5] = ["B", "KiB", "MiB", "GiB", "TiB"];
    let mut x = n as f64;
    let mut i = 0;
    while x >= 1024.0 && i < U.len() - 1 {
        x /= 1024.0;
        i += 1;
    }
    if i == 0 { format!("{n} B") } else { format!("{x:.1} {}", U[i]) }
}

/// Bytes in decimal units (1 GB = 10^9 bytes), as quotas are set.
pub fn size(n: u64) -> String {
    const U: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut x = n as f64;
    let mut i = 0;
    while x >= 1000.0 && i < U.len() - 1 {
        x /= 1000.0;
        i += 1;
    }
    if i == 0 {
        return format!("{n} B");
    }
    let t = if x < 10.0 { format!("{x:.1}") } else { format!("{x:.0}") };
    format!("{} {}", t.strip_suffix(".0").unwrap_or(&t), U[i])
}

/// A count with thousands separators.
pub fn count(n: u64) -> String {
    let d = n.to_string();
    let mut out = String::new();
    for (i, c) in d.chars().enumerate() {
        if i > 0 && (d.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// What an author uses of its quota, on the measure closest to its limit: `812 MB of 1 GB`; for a trusted key
/// closer to the budget it shares, the budget's: `812 MB of 1 GB, shared by 40 trusted keys`.
pub fn quota(q: &Value) -> String {
    let (used, of) = (q["used"].as_u64().unwrap_or(0), q["of"].as_u64().unwrap_or(0));
    let text = match s(&q["measure"]) {
        "entries" => format!("{} of {} entries", count(used), count(of)),
        "per_day" => format!("{} of {} entries in one day", count(used), count(of)),
        _ => format!("{} of {}", size(used), size(of)),
    };
    match q["pool"]["keys"].as_u64() {
        Some(n) if q["shared"] == true => format!("{text}, shared by {} trusted keys", count(n)),
        _ => text,
    }
}

/// The quota warning of an author (`Near quota: Night Choir: 812 MB of 1 GB`), if near or over.
fn quota_warning(a: &Value) -> Option<String> {
    let label = match s(&a["quota"]["level"]) {
        "near" => "Near quota",
        "over" => "Over quota",
        _ => return None,
    };
    Some(format!("{label}: {}: {}", who(a), quota(&a["quota"])))
}

/// A Unix ms time as UTC.
pub fn time(v: &Value) -> String {
    let Some(ms) = v.as_u64() else { return String::new() };
    let secs = (ms / 1000) as i64;
    let days = secs.div_euclid(86400);
    let rem = secs.rem_euclid(86400);
    // Civil date from days since 1970-01-01 (Howard Hinnant's algorithm).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02} {:02}:{:02}Z", rem / 3600, rem % 3600 / 60)
}

fn duration(frames: &Value, rate: &Value) -> String {
    match (frames.as_u64(), rate.as_u64()) {
        (Some(f), Some(r)) if r > 0 => {
            let t = f / r;
            format!("{}:{:02}", t / 60, t % 60)
        }
        _ => String::new(),
    }
}

/// An author's name, or fingerprint.
fn who(a: &Value) -> String {
    a["name"].as_str().map(str::to_owned).unwrap_or_else(|| s(&a["fp"]).to_owned())
}

/// An author: name or fingerprint, with the class; one the node does not follow or trust, as a member of the node's
/// groups when it is one.
fn author(a: &Value) -> String {
    let who = who(a);
    let groups: Vec<&str> = a["groups"].as_array().into_iter().flatten().filter_map(|g| g["name"].as_str()).collect();
    match a["class"].as_str() {
        Some(c) if c != "unknown" => format!("{who} ({c})"),
        _ if !groups.is_empty() => format!("{who} (member of {})", groups.join(", ")),
        _ => format!("{who} (unknown signer)"),
    }
}

/// `  for <group>` after a record or note of a group (`group`, `{id, name}`); empty for a public one.
fn for_group(group: &Value) -> String {
    group["name"].as_str().map(|n| format!("  for {n}")).unwrap_or_default()
}

/// `szn status`.
pub fn status(v: &Value) {
    let name = v["name"].as_str().map(|n| format!("  \"{n}\"")).unwrap_or_default();
    println!("Identity  {}  ({}){name}", s(&v["identity"]), s(&v["fp"]));
    println!("Device    {}", s(&v["device"]));
    if v["identities"].as_u64().is_some_and(|n| n > 1) {
        let n = v["identities"].as_u64().unwrap_or(1) - 1;
        println!("Others    {n} more {} (szn identity list)", if n == 1 { "identity" } else { "identities" });
    }
    println!("API       http://{}   version {}", s(&v["api"]), s(&v["version"]));
    println!("Data      {}", s(&v["data_dir"]));
    println!("Downloads {}", s(&v["download_dir"]));
    println!("Library   {} folder(s)", v["library_folders"]);
    println!(
        "Entries   {} of yours; cache {} entries, {}",
        v["own_entries"],
        v["cache_entries"],
        bytes(v["cache_bytes"].as_u64().unwrap_or(0))
    );
    println!("Blobs     {} stored, {}", v["stored_blobs"], bytes(v["stored_blob_bytes"].as_u64().unwrap_or(0)));
    println!("Mirror    {}", if v["mirror"] == true { "on" } else { "off" });
    for g in v["groups"].as_array().into_iter().flatten() {
        println!("Group     {}  {}, {}, {} online", s(&g["name"]), s(&g["role"]), s(&g["state"]), g["online"]);
    }
    for w in v["quota_warnings"].as_array().into_iter().flatten().filter_map(quota_warning) {
        println!("{w}");
    }
    let n = &v["net"];
    if n.is_null() {
        println!("Network   not running");
    } else {
        println!("Peer      {}", s(&n["peer_id"]));
        for a in n["listen"].as_array().into_iter().flatten() {
            println!("Listening {}", s(a));
        }
        let relayed = n["relayed_only"].as_u64().unwrap_or(0);
        println!(
            "Peers     {} connected{}, {} in the DHT routing table",
            n["connected"],
            if relayed > 0 { format!(" ({relayed} through a relay only)") } else { String::new() },
            n["routing_peers"]
        );
        let r = &n["reach"];
        if r.is_object() {
            let mut parts = vec![format!("{}, DHT {}", s(&r["reachability"]), s(&r["kad_mode"]))];
            if r["relay_server"] == true {
                parts.push("relaying for others".into());
            }
            let relays = r["relays"].as_array().map_or(0, |l| l.iter().filter(|x| x["reserved"] == true).count());
            if relays > 0 {
                parts.push(format!("reachable through {relays} relays"));
            }
            parts.push(format!("UPnP {}", s(&r["upnp"])));
            println!("Reach     {}", parts.join(", "));
            for a in r["external_addrs"].as_array().into_iter().flatten() {
                println!("External  {}", s(a));
            }
        }
        let a = &n["announce"];
        if a.is_object() {
            println!(
                "Announce  {} keys provided, {} planned, {} over the budget, {} in flight",
                a["provided"], a["kept"], a["dropped"], a["in_flight"]
            );
        }
        let sv = &n["serving"];
        println!("Serving   {} pieces served, {} refused requests", sv["pieces_served"], sv["refused_requests"]);
        let ls = &n["last_sync"];
        if ls.is_object() {
            println!(
                "Sync      {}: {} authors with {} peers, {} new entries",
                time(&ls["at_ms"]),
                ls["authors"],
                ls["peers"].as_array().map_or(0, |p| p.len()),
                ls["stored"]
            );
        }
        if n["downloads_running"].as_u64().unwrap_or(0) > 0 {
            println!("Downloads {} running", n["downloads_running"]);
        }
    }
}

/// `szn peers`.
pub fn peers(v: &Value) {
    if let Some(p) = v["peer"].as_str() {
        println!("Connected to {p}");
        return;
    }
    let list = v["peers"].as_array().cloned().unwrap_or_default();
    if list.is_empty() {
        println!("No peers connected.");
    }
    for p in list {
        let addrs = p["addrs"].as_array().cloned().unwrap_or_default();
        let paths = p["paths"].as_array().cloned().unwrap_or_default();
        let conns: Vec<String> = addrs
            .iter()
            .enumerate()
            .map(|(i, a)| match paths.get(i).and_then(|k| k.as_str()) {
                Some("relayed") => format!("{} (relayed)", s(a)),
                Some("hole_punched") => format!("{} (hole punched)", s(a)),
                _ => s(a).to_string(),
            })
            .collect();
        println!("{}  {}", s(&p["peer"]), conns.join("  "));
    }
}

/// `szn sync`.
pub fn sync(v: &Value) {
    if v["authors"] == 0 {
        println!("No feeds to sync: follow someone first (szn follow <key>).");
        return;
    }
    for p in v["peers"].as_array().into_iter().flatten() {
        if p["running"] == true {
            println!("{}  still syncing", s(&p["peer"]));
            continue;
        }
        let more = if p["more"] == true { ", more at the next round" } else { "" };
        let err = p["error"].as_str().map(|e| format!("  ! {e}")).unwrap_or_default();
        println!("{}  {} new entries{more}{err}", s(&p["peer"]), p["stored"]);
    }
    if v["peers"].as_array().is_none_or(|p| p.is_empty()) {
        println!("No peers to sync with.");
    }
    for w in v["quota_warnings"].as_array().into_iter().flatten().filter_map(quota_warning) {
        println!("{w}");
    }
}

/// `szn library list|status|scan`.
pub fn library(v: &Value, groups: &Value) {
    let list = v["folders"].as_array().cloned().unwrap_or_default();
    if list.is_empty() {
        println!("No library folders; add one with szn library add <folder> --share");
    }
    for f in list {
        println!("{:>3}  {}  ({})", f["id"], s(&f["path"]), sharing(&f, groups));
        println!(
            "     {} files, {} audio, {} tracks ({} distinct), {}{}",
            f["files"],
            f["audio_files"],
            f["tracks"],
            f["pcm_ids"],
            bytes(f["bytes"].as_u64().unwrap_or(0)),
            f["last_scan_ms"].as_u64().map(|_| format!(", scanned {}", time(&f["last_scan_ms"]))).unwrap_or_default()
        );
        if let Some(sc) = f["scanning"].as_object() {
            println!("     scanning: {} of {} files", sc["done"], sc["seen"]);
        }
        let errors = f["errors"].as_array().map(Vec::len).unwrap_or(0);
        if errors > 0 {
            println!("     {errors} problem(s) in the last scan (--json lists them)");
        }
    }
}

/// Who a library folder is shared with: publicly, with groups (named from `groups`, the answer of `GET
/// /api/groups`), both or nobody.
fn sharing(f: &Value, groups: &Value) -> String {
    let names: Vec<String> = f["groups"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(|id| {
            let g = groups["groups"].as_array().into_iter().flatten().find(|g| g["id"] == id);
            g.and_then(|g| g["name"].as_str()).map(str::to_string).unwrap_or_else(|| id[..8.min(id.len())].to_string())
        })
        .collect();
    match (f["shared"] == true, names.is_empty()) {
        (true, true) => "shared".into(),
        (false, true) => "not shared".into(),
        (true, false) => format!("shared, and with the group(s) {}", names.join(", ")),
        (false, false) => format!("shared with the group(s) {} only", names.join(", ")),
    }
}

/// `szn library add`: a folder added, or the sharing of a library folder changed.
pub fn library_added(v: &Value, groups: &Value) {
    let path = s(&v["path"]);
    let shared = sharing(v, groups);
    match (v["added"] == true, v["changed"] == true) {
        (true, _) => println!(
            "Added {path} ({shared}){}",
            if v["scanning"] == true { "; scanning in the background (szn library status)" } else { "" }
        ),
        (false, true) => println!("{path} is now {shared}"),
        (false, false) => println!("{path} is a library folder already ({shared})"),
    }
}

/// The line saying that others cannot download an import's release, from the `sharing` of its view (`None` when
/// they can).
pub fn not_shared(sharing: &Value) -> Option<String> {
    let folder = sharing["folder"].as_str()?;
    Some(if sharing["library"] == true {
        format!("The library folder {folder} is not shared: others cannot download this release.")
    } else {
        format!("{folder} is not in a library folder: others cannot download this release.")
    })
}

/// `szn import --candidates`.
pub fn candidates(v: &Value) {
    let list = v["candidates"].as_array().cloned().unwrap_or_default();
    if list.is_empty() {
        println!("No release folders or ZIPs found in the library folders.");
    }
    for c in list {
        println!(
            "{} {:<8} {:>3} tracks  {}",
            if c["imported"] == true { "✓" } else { " " },
            s(&c["kind"]),
            c["tracks"],
            s(&c["path"])
        );
    }
}

/// The import review: every file, tracks, findings with the text they point at; last, who cannot download the
/// release: the members of `group` (`{id, name}`, the group the record would be for), else others.
pub fn review(v: &Value, full: bool, group: &Value) {
    let r = &v["release"];
    println!("{} {}  {}  ({})", bold("Import"), v["id"], s(&v["path"]), s(&v["state"]));
    if r.is_null() {
        return;
    }
    let mut head = format!("{}  \"{}\" — {}", s(&r["kind"]), s(&r["title"]), s(&r["artist"]));
    for k in ["catalog", "date", "event", "label"] {
        if let Some(x) = r[k].as_str() {
            head.push_str(&format!("  {k}: {x}"));
        }
    }
    println!("{head}");
    let container = match (r["container"]["zip"].as_str(), r["container"]["root"].as_str()) {
        (Some(zip), Some(root)) => format!("  in ZIP \"{zip}\" with top folder \"{root}\""),
        (Some(zip), None) => format!("  in ZIP \"{zip}\" without a top folder"),
        _ => String::new(),
    };
    println!("folder \"{}\"{container}", s(&r["folder"]));
    if let Some(d) = r["digital"].as_object() {
        println!(
            "store {}  {}",
            d.get("store").and_then(Value::as_str).unwrap_or("?"),
            d.get("url").and_then(Value::as_str).unwrap_or("")
        );
    }
    if let Some(sup) = r["supersedes"].as_str() {
        println!("supersedes {sup}");
    }
    let files = v["files"].as_array().cloned().unwrap_or_default();
    println!();
    println!("{} ({})", bold("Files"), files.len());
    for f in &files {
        let dropped = if f["dropped"] == true { "  (dropped)" } else { "" };
        let disc = f["disc"].as_u64().map(|d| format!(" disc {d}")).unwrap_or_default();
        let path = f["path"].as_str().unwrap_or("(snapshot of the audio files' tags)");
        println!("  {:<9} {:>10}  {path}{disc}{dropped}", s(&f["role"]), bytes(f["size"].as_u64().unwrap_or(0)));
    }
    let tracks = v["tracks"].as_array().cloned().unwrap_or_default();
    println!();
    println!("{} ({})", bold("Tracks"), tracks.len());
    for t in &tracks {
        let crc = t["crc32"].as_str().map(|c| format!("  CRC {c}")).unwrap_or_default();
        println!(
            "  {}.{:02}  {:>6}  {}/{}/{}  {}  {}{crc}",
            t["disc"],
            t["n"].as_u64().unwrap_or(0),
            duration(&t["frames"], &t["rate"]),
            t["rate"],
            t["bits"],
            t["channels"],
            short(&t["pcm_id"]),
            s(&t["file"]),
        );
    }
    let findings = v["findings"].as_array().cloned().unwrap_or_default();
    println!();
    println!("{} ({})", bold("Findings"), findings.len());
    let texts = &v["texts"];
    for f in &findings {
        let sev = s(&f["severity"]);
        let tag = match sev {
            "blocking" => "BLOCKING",
            "warning" => "warning",
            "highlight" => "check",
            _ => "info",
        };
        let place = match (f["file"].as_str(), f["span"]["line"].as_u64()) {
            (Some(file), Some(l)) => format!("  {file}:{l}"),
            (Some(file), None) => format!("  {file}"),
            _ => String::new(),
        };
        println!("  {:<8} {}{place}", tag, s(&f["message"]));
        if let (Some(file), true) = (f["file"].as_str(), f["span"].is_object()) {
            let span = &f["span"];
            let line = span["line"].as_u64().unwrap_or(0) as usize;
            if let Some(text) =
                texts[file].as_array().and_then(|l| l.get(line.saturating_sub(1))).and_then(Value::as_str)
            {
                let (a, b) = (span_at(span, "start"), span_at(span, "end"));
                println!("           {line:>4} | {}", highlight(text, &[(a, b, sev.to_owned())]));
            }
        }
    }
    if full {
        if let Some(map) = texts.as_object() {
            for (file, lines) in map {
                println!();
                println!("{}", bold(&format!("── {file}")));
                for (i, l) in lines.as_array().into_iter().flatten().enumerate() {
                    let marks: Vec<(usize, usize, String)> = findings
                        .iter()
                        .filter(|f| {
                            f["file"].as_str() == Some(file) && f["span"]["line"].as_u64() == Some(i as u64 + 1)
                        })
                        .map(|f| {
                            (span_at(&f["span"], "start"), span_at(&f["span"], "end"), s(&f["severity"]).to_owned())
                        })
                        .collect();
                    println!("{:>5} | {}", i + 1, highlight(s(l), &marks));
                }
            }
        }
        if let Some(files) = v["tags"]["files"].as_array() {
            println!();
            println!("{}", bold("── Tags"));
            for f in files {
                println!("  {}  (vendor \"{}\")", s(&f["path"]), s(&f["vendor"]));
                for c in f["comments"].as_array().into_iter().flatten() {
                    println!("      {}", s(c));
                }
                for p in f["pictures"].as_array().into_iter().flatten() {
                    println!("      [picture type {} {} {}x{}]", p["type"], s(&p["mime"]), p["width"], p["height"]);
                }
            }
        }
    }
    if let Some(line) = cannot_download(v, group) {
        println!();
        println!("{line}");
    }
}

/// The import review's last line, from its view: the members of `group` (`{id, name}`, the group the record would be
/// for) cannot download the release, else others cannot (a public record); `None` when they can.
pub fn cannot_download(v: &Value, group: &Value) -> Option<String> {
    if group.is_object() { crate::import::not_shared_with_group(v, group) } else { not_shared(&v["sharing"]) }
}

fn span_at(span: &Value, k: &str) -> usize {
    span[k].as_u64().unwrap_or(0) as usize
}

/// A line with byte ranges marked; its pieces cleaned for a terminal ([`crate::clean`]: the ranges are byte offsets
/// into the line as the API gave it).
fn highlight(line: &str, marks: &[(usize, usize, String)]) -> String {
    let piece = |t: &str| if crate::clean::stdout() { crate::clean::line(t) } else { t.to_owned() };
    let mut marks: Vec<&(usize, usize, String)> = marks
        .iter()
        .filter(|(a, b, _)| a < b && *b <= line.len() && line.is_char_boundary(*a) && line.is_char_boundary(*b))
        .collect();
    marks.sort_by_key(|m| m.0);
    let mut out = String::new();
    let mut at = 0;
    for (a, b, sev) in marks {
        if *a < at {
            continue;
        }
        out.push_str(&piece(&line[at..*a]));
        out.push_str(&mark(&piece(&line[*a..*b]), sev));
        at = *b;
    }
    out.push_str(&piece(&line[at..]));
    out
}

/// `szn search`.
pub fn search(v: &Value) {
    let list = v.as_array().cloned().unwrap_or_default();
    if list.is_empty() {
        println!("Nothing found.");
    }
    for h in list {
        println!("{}  {} — {}   {}", short(&h["entry"]), s(&h["title"]), s(&h["artist"]), author(&h["author"]));
    }
}

fn record_line(r: &Value) -> String {
    let sh = &r["shown"];
    let mut flags = Vec::new();
    if r["retracted"] == true {
        flags.push("retracted".to_owned());
    }
    if let Some(b) = r["superseded_by"].as_str() {
        flags.push(format!("superseded by {}", &b[..12.min(b.len())]));
    }
    if r["visible"] == false && flags.is_empty() {
        flags.push("hidden".to_owned());
    }
    let flags = if flags.is_empty() { String::new() } else { format!("  [{}]", flags.join(", ")) };
    format!(
        "{}  {} \"{}\" — {}  {}  {}{}{flags}",
        short(&r["entry"]),
        s(&r["kind"]),
        s(&sh["title"]),
        s(&sh["artist"]),
        author(&r["author"]),
        time(&r["ts"]),
        for_group(&r["group"]),
    )
}

/// `szn show`.
pub fn show(v: &Value) {
    if let Some(e) = v.get("entry").filter(|e| e.is_object()) {
        println!("{}", serde_json::to_string_pretty(e).unwrap_or_default());
        return;
    }
    let records = &v["records"];
    let top = &records[s(&v["record"])];
    let sh = &top["shown"];
    println!("{} — {}", bold(s(&sh["title"])), s(&sh["artist"]));
    if let Some(g) = top["group"]["name"].as_str() {
        println!("for {g}");
    }
    if let Some(c) = sh["catalog"].as_str() {
        println!("catalog {c}");
    }
    if let Some(corr) = top["corrections"]["album"].as_object().filter(|c| !c.is_empty()) {
        let list: Vec<String> = corr.iter().map(|(k, x)| format!("{k}={}", s(x))).collect();
        println!("corrected by followed keys: {}", list.join(", "));
    }
    println!();
    println!("{}", bold("Versions"));
    for ver in v["versions"].as_array().into_iter().flatten() {
        let reasons: Vec<&str> = ver["reasons"].as_array().into_iter().flatten().map(|r| s(&r["text"])).collect();
        println!("  #{} {}  {}", ver["rank"], short(&ver["version"]), reasons.join("; "));
        for e in ver["records"].as_array().into_iter().flatten() {
            if let Some(r) = records.get(s(e)) {
                println!("      {}", record_line(r));
            }
        }
    }
    let members = v["group"]["members"].as_array().map(Vec::len).unwrap_or(0);
    if members > 1 {
        println!();
        println!("{} ({members} records, joined by:)", bold("Group"));
        for e in v["group"]["edges"].as_array().into_iter().flatten() {
            println!("  {} – {}  {}", short(&e["a"]), short(&e["b"]), e["reason"]);
        }
    }
    let notes = v["notes"].as_array().cloned().unwrap_or_default();
    if !notes.is_empty() {
        println!();
        println!("{}", bold("Notes"));
        for n in notes {
            let applied = if n["applied"] == true { "" } else { "  (not applied)" };
            let fields = n["fields"]
                .as_object()
                .map(|f| f.iter().map(|(k, x)| format!("{k}={}", s(x))).collect::<Vec<_>>().join(", "))
                .unwrap_or_default();
            println!(
                "  {} {}  {}  {}{}{applied}{}",
                short(&n["id"]),
                s(&n["kind"]),
                author(&n["author"]),
                n["text"].as_str().unwrap_or(""),
                if fields.is_empty() { String::new() } else { format!(" [{fields}]") },
                for_group(&n["group"]),
            );
        }
    }
    let also = v["also_on"].as_array().cloned().unwrap_or_default();
    if !also.is_empty() {
        println!();
        println!("{}", bold("Also on"));
        for t in also {
            for r in t["records"].as_array().into_iter().flatten() {
                println!(
                    "  {}.{:02} {}  →  {} \"{}\" — {}",
                    t["disc"],
                    t["n"].as_u64().unwrap_or(0),
                    s(&t["title"]),
                    short(&r["entry"]),
                    s(&r["title"]),
                    s(&r["artist"])
                );
            }
        }
    }
}

fn binding_lines(b: &Value, indent: &str) {
    if b.is_null() {
        return;
    }
    let checks = b["checks"].as_array().cloned().unwrap_or_default();
    let ok = checks.iter().filter(|c| c["ok"] == true).count();
    println!(
        "{indent}{} of {} logged values match{}",
        ok,
        checks.len(),
        if b["ok"] == true { "" } else { "  ← MISMATCH" }
    );
    for c in checks.iter().filter(|c| c["ok"] != true) {
        println!("{indent}  track {}: {} log {} audio {}", c["track"], s(&c["value"]), s(&c["log"]), s(&c["audio"]));
    }
    if let Some(m) = b["missing"].as_array().filter(|m| !m.is_empty()) {
        println!("{indent}tracks not in the log: {}", m.iter().map(Value::to_string).collect::<Vec<_>>().join(", "));
    }
}

/// `szn whois`.
pub fn whois(v: &Value) {
    for t in v["tracks"].as_array().into_iter().flatten() {
        println!(
            "{}  pcm {}  {}/{}/{}  {}{}",
            bold("Track"),
            s(&t["pcm_id"]),
            t["rate"],
            t["bits"],
            t["channels"],
            duration(&t["frames"], &t["rate"]),
            if t["start"].as_u64().unwrap_or(0) > 0 { format!("  from frame {}", t["start"]) } else { String::new() }
        );
        let recs = t["records"].as_array().cloned().unwrap_or_default();
        if recs.is_empty() {
            println!("  no records known");
        }
        for r in recs {
            println!(
                "  {}  \"{}\" — {}  disc {} track {} \"{}\"  {}{}",
                short(&r["entry"]),
                s(&r["title"]),
                s(&r["artist"]),
                r["disc"],
                r["n"],
                s(&r["track_title"]),
                author(&r["author"]),
                if r["visible"] == false { "  [hidden]" } else { "" }
            );
            match r["crc32_matches_record"].as_bool() {
                Some(true) => println!("      this file's CRC32 matches the record"),
                Some(false) => println!("      this file's CRC32 does NOT match the record"),
                None => {}
            }
            for l in r["logs"].as_array().into_iter().flatten() {
                let score = l["score"].as_i64().map(|x| format!("score {x}")).unwrap_or_default();
                println!(
                    "      log {} ({} {}) {score}{}",
                    s(&l["path"]),
                    s(&l["ripper"]),
                    s(&l["version"]),
                    l["problem"].as_str().map(|p| format!("  ! {p}")).unwrap_or_default()
                );
                binding_lines(&l["binding"], "        record: ");
                if !l["this_file"].is_null() {
                    binding_lines(&l["this_file"], "        this file: ");
                }
            }
        }
    }
    if let Some(l) = v["lookups"].as_object() {
        for (k, x) in l {
            println!("lookup {k}: {x}");
        }
    }
}

/// `szn log`.
pub fn log(v: &Value) {
    println!("{} — {}", bold(s(&v["title"])), s(&v["artist"]));
    for l in v["logs"].as_array().into_iter().flatten() {
        println!();
        println!(
            "{} disc {}  {} {}  score {}",
            bold(s(&l["path"])),
            l["disc"],
            s(&l["ripper"]),
            s(&l["version"]),
            l["score"].as_i64().map(|x| x.to_string()).unwrap_or_else(|| "-".into())
        );
        if let Some(p) = l["problem"].as_str() {
            println!("! {p}");
        }
        for d in l["deductions"].as_array().into_iter().flatten() {
            println!("  - {}", s(d));
        }
        binding_lines(&l["binding"], "  ");
        if let Some(ar) = l["accuraterip"].as_array() {
            let ok = ar.iter().filter(|t| t["accurate"] == true).count();
            println!("  AccurateRip: {ok} of {} tracks accurate", ar.len());
        }
        println!();
        if let Some(t) = l["text"].as_str() {
            println!("{t}");
        }
    }
}

/// `szn following`.
pub fn following(v: &Value) {
    println!("{}", bold("Following (priority order)"));
    for (i, f) in v["following"].as_array().into_iter().flatten().enumerate() {
        // What the key uses, or its quota warning when near or over.
        let used = match quota_mark(&f["quota"]) {
            m if m.is_empty() => format!("  {} entries, {}", f["entries"], size(f["blob_bytes"].as_u64().unwrap_or(0))),
            m => m,
        };
        println!("  {}. {}  {}{used}", i + 1, author(f), s(&f["key"]));
    }
    let trusted = v["trusted"].as_array().cloned().unwrap_or_default();
    if !trusted.is_empty() {
        println!("{}", bold("Trusted through them"));
        for t in trusted {
            let by: Vec<String> =
                t["by"].as_array().into_iter().flatten().map(|b| s(b).chars().take(16).collect()).collect();
            println!("  {}  {}  by {}{}", author(&t), s(&t["key"]), by.join(", "), quota_mark(&t["quota"]));
        }
    }
    let blocked = v["blocked"].as_array().cloned().unwrap_or_default();
    if !blocked.is_empty() {
        println!("{}", bold("Blocked"));
        for b in blocked {
            println!("  {}  {}", author(&b), s(&b["key"]));
        }
    }
}

/// `NEAR QUOTA` or `OVER QUOTA`, marked, if the author is near or over its quota.
fn level_mark(q: &Value) -> Option<String> {
    match s(&q["level"]) {
        "near" => Some(mark("NEAR QUOTA", "warning")),
        "over" => Some(mark("OVER QUOTA", "blocking")),
        _ => None,
    }
}

/// `  NEAR QUOTA 812 MB of 1 GB` after a followed or trusted key near or over its quota.
fn quota_mark(q: &Value) -> String {
    level_mark(q).map(|m| format!("  {m} {}", quota(q))).unwrap_or_default()
}

/// `szn limit`: what the author uses of its quota, and whether the limit is the default.
pub fn limit(v: &Value) {
    let q = &v["quota"];
    if q.is_null() {
        println!("{}: no limit", who(v));
        return;
    }
    let default = if q["custom"] == true { "" } else { " (default)" };
    let level = level_mark(q).map(|m| format!("  {m}")).unwrap_or_default();
    println!("{}: {}{default}{level}", who(v), quota(q));
    if s(&q["measure"]) != "blob_bytes" {
        println!("Limit {}{default}", size(q["limit"].as_u64().unwrap_or(0)));
    }
}

/// `szn device list`.
pub fn devices(v: &Value) {
    println!("Identity {}", s(&v["identity"]));
    for d in v["devices"].as_array().into_iter().flatten() {
        println!(
            "  {}  {}  added {}{}{}",
            s(&d["key"]),
            s(&d["fp"]),
            time(&d["added"]),
            d["label"].as_str().map(|l| format!("  \"{l}\"")).unwrap_or_default(),
            if d["revoked"] == true { "  REVOKED" } else { "" }
        );
    }
}

/// `szn identity list`.
pub fn identities(v: &Value) {
    for i in v["identities"].as_array().into_iter().flatten() {
        let name = i["name"].as_str().map(|n| format!("  \"{n}\"")).unwrap_or_default();
        let state = match s(&i["state"]) {
            "waiting" => "  waiting for its device key to be added (szn device add)",
            "revoked" => "  device key revoked",
            _ => "",
        };
        let main = if i["main"] == true { "  main" } else { "" };
        println!("{}  ({}){name}{main}{state}", s(&i["key"]), s(&i["fp"]));
    }
}

/// `szn get` started.
pub fn download_started(v: &Value) {
    let what = if v["state"] == "rebuilding" {
        "everything is here; writing".to_string()
    } else {
        format!("fetching {} of {} tracks and {} files", v["tracks_fetched"], v["tracks"], v["files_fetched"])
    };
    let group = v["group"]["name"].as_str().map(|n| format!(" (group {n})")).unwrap_or_default();
    println!("Download {}{group}: {} ({what}) into {}", v["id"], s(&v["title"]), s(&v["out_dir"]));
}

/// Why a running download fetches nothing (`waiting`, SPEC §10), in words; empty when it fetches.
pub fn waiting_text(d: &Value) -> &'static str {
    let group = d["group"].is_object();
    match (d["waiting"].as_str().unwrap_or_default(), group) {
        ("no_peers", false) => "looking for peers",
        ("no_peers", true) => "no member online",
        ("not_held", false) => "no peer has the rest",
        ("not_held", true) => "no member shares the rest",
        ("busy", _) => "peers busy",
        ("not_answering", _) => "peers not answering",
        _ => "",
    }
}

/// One download's progress line.
pub fn download_line(d: &Value) -> String {
    let total = d["bytes_total"].as_u64().unwrap_or(0);
    let done = d["bytes_done"].as_u64().unwrap_or(0).min(total);
    let pct = (done * 100).checked_div(total).unwrap_or(if d["state"] == "done" { 100 } else { 0 });
    let waiting = waiting_text(d);
    format!(
        "{:>3}  {:<10} {:>3}%  {} / {}  {} peer(s)  {}{}{}",
        d["id"].to_string(),
        s(&d["state"]),
        pct,
        bytes(done),
        bytes(total),
        d["peers"].as_u64().unwrap_or(0),
        s(&d["title"]),
        d["group"]["name"].as_str().map(|n| format!("  [group {n}]")).unwrap_or_default(),
        if waiting.is_empty() { String::new() } else { format!("  ({waiting})") }
    )
}

/// `szn downloads`.
pub fn downloads(v: &Value) {
    let list = v["downloads"].as_array().cloned().unwrap_or_default();
    if list.is_empty() {
        println!("No downloads.");
    }
    for d in list {
        println!("{}", download_line(&d));
        if let Some(o) = d["output"].as_str() {
            println!("     → {o}");
        }
        if let Some(e) = d["error"].as_str() {
            println!("     ! {e}");
        }
        for m in d["missing"].as_array().into_iter().flatten() {
            println!("     missing: {}", s(m));
        }
        for n in d["notes"].as_array().into_iter().flatten() {
            println!("     note: {}", s(n));
        }
    }
}

/// A person of a group: name and fingerprint.
fn person(p: &Value) -> String {
    match p["name"].as_str() {
        Some(n) => format!("{n} ({})", s(&p["fp"])),
        None => s(&p["fp"]).to_owned(),
    }
}

/// One group in a line.
fn group_line(g: &Value) -> String {
    let state = match s(&g["state"]) {
        "joined" => format!("{} members, {} online", g["members"], g["online"]),
        "joining" => match g["error"].as_str() {
            Some(e) => format!("joining: {e}"),
            None => "joining".to_owned(),
        },
        "refused" => format!("refused: {}", s(&g["error"])),
        other => other.to_owned(),
    };
    format!("{}  {}  ({}, {state})", short(&g["id"]), s(&g["name"]), s(&g["role"]))
}

/// `szn group list`.
pub fn groups(v: &Value) {
    let list = v["groups"].as_array().cloned().unwrap_or_default();
    if list.is_empty() {
        println!("No groups. Create one (szn group create <name>) or join one (szn group join <link>).");
    }
    for g in list {
        println!("{}", group_line(&g));
    }
}

/// `szn group create|join|folder`.
pub fn group_summary(v: &Value) {
    println!("{}", group_line(v));
    println!("Founder   {}", person(&v["founder"]));
    println!("As        {}", person(&v["as"]));
    if let Some(f) = v["folder"].as_str() {
        println!("Folder    {f}");
    }
    if let Some(e) = v["expires_ms"].as_u64() {
        println!("Invite    expires {}", time(&serde_json::json!(e)));
    }
}

/// A member row.
fn member_line(m: &Value) -> String {
    let mut tags = vec![s(&m["role"]).to_owned()];
    if m["state"] == "removed" {
        tags.push("removed".into());
    } else if m["online"] == true {
        tags.push("online".into());
    }
    if m["you"] == true {
        tags.push("you".into());
    }
    let name = m["name"].as_str().map(|n| format!("{n}  ")).unwrap_or_default();
    format!("{name}{}  ({})", s(&m["fp"]), tags.join(", "))
}

/// `szn group remove`.
pub fn group_member(v: &Value) {
    println!("{}", member_line(v));
}

/// `szn group invite|cancel`.
pub fn group_invite(v: &Value) {
    let who = v["name"].as_str().map(|n| format!(" for {n}")).unwrap_or_default();
    println!("Invite {}{who}: {}, expires {}", s(&v["id"]), s(&v["state"]), time(&v["expires_ms"]));
    if let Some(l) = v["link"].as_str() {
        println!("{l}");
    }
}

/// `szn group show`.
pub fn group_show(v: &Value) {
    group_summary(&{
        let mut x = v.clone();
        x["members"] =
            v["members"].as_array().map_or(0, |m| m.iter().filter(|m| m["state"] == "member").count()).into();
        x
    });
    println!("Records   {}", v["records"]);
    for m in v["members"].as_array().into_iter().flatten() {
        println!("  {}", member_line(m));
    }
    let invites = v["invites"].as_array().cloned().unwrap_or_default();
    if !invites.is_empty() {
        println!("Invites");
        for i in invites {
            let who = i["name"].as_str().map(|n| format!(" for {n}")).unwrap_or_default();
            let by = if i["used_by"].is_object() { format!(" by {}", person(&i["used_by"])) } else { String::new() };
            println!("  {}{who}: {}{by}, expires {}", s(&i["id"]), s(&i["state"]), time(&i["expires_ms"]));
        }
    }
    let n = &v["net"];
    if n.is_object() {
        println!("Node      {}", s(&n["peer"]));
        for a in n["listen"].as_array().into_iter().flatten() {
            println!("Listening {}", s(a));
        }
        for c in n["connected"].as_array().into_iter().flatten() {
            let relayed = if c["relayed"] == true { " (relayed)" } else { "" };
            println!("Connected {}  {}{relayed}", s(&c["peer"]), s(&c["addr"]));
        }
    } else {
        println!("Node      not running");
    }
}

/// `szn group sync`.
pub fn group_sync(v: &Value) {
    for p in v["peers"].as_array().into_iter().flatten() {
        let err = p["error"].as_str().map(|e| format!("  ! {e}")).unwrap_or_default();
        println!("{}  {} new entries{err}", s(&p["peer"]), p["stored"]);
    }
    if v["peers"].as_array().is_none_or(|p| p.is_empty()) {
        println!("No members connected.");
    }
}

/// `szn backup restore` and `szn init --backup`: what came back.
pub fn restored(v: &Value) {
    let n = |x: &Value| x.as_u64().unwrap_or(0);
    println!(
        "Backup of {} ({}) made {} on {}, version {}",
        s(&v["identity"]),
        s(&v["fp"]),
        time(&v["made"]),
        s(&v["platform"]),
        s(&v["app"])
    );
    println!("Follows    {} added of {}", n(&v["follows"]["added"]), n(&v["follows"]["in_backup"]));
    println!("Limits     {} set of {}", n(&v["limits"]["set"]), n(&v["limits"]["in_backup"]));
    let e = &v["entries"];
    println!(
        "Entries    {} of {}: {} stored, {} here already, {} refused, {} invalid",
        n(&e["stored"]) + n(&e["known"]),
        n(&e["in_backup"]),
        n(&e["stored"]),
        n(&e["known"]),
        n(&e["refused"]),
        n(&e["invalid"]),
    );
    let b = &v["blobs"];
    let left_out = if b["left_out"] == true { " (the backup was made without the small files)" } else { "" };
    println!("Files      {} stored of {}{left_out}", n(&b["stored"]), n(&b["in_backup"]));
    let groups = v["groups"].as_array().cloned().unwrap_or_default();
    if !groups.is_empty() {
        println!("Groups");
        for g in &groups {
            let added = if g["added"] == true { "added" } else { "here already" };
            let invites = match n(&g["invites"]) {
                0 => String::new(),
                k => format!(", {k} invites"),
            };
            println!("  {}  {}, {}, {added}{invites}", s(&g["name"]), s(&g["role"]), s(&g["state"]));
        }
    }
    for i in v["identities"].as_array().into_iter().flatten() {
        println!("Identity   {}  ({})", s(&i["key"]), s(&i["fp"]));
        println!("  Device key  {}", s(&i["device"]));
        println!("  Fingerprint {}", crate::keycmd::grouped(s(&i["device_fp"])));
        match s(&i["state"]) {
            "active" => println!("  Signs as this identity."),
            "revoked" => println!("  This device key was revoked."),
            _ => println!("  Waits for its root key: szn device add {} --root-key <file>", s(&i["device"])),
        }
    }
    let st = &v["settings"];
    if st.is_object() {
        let applied: Vec<&str> = st["applied"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
        println!("Settings   {}", if applied.is_empty() { "none changed".to_owned() } else { applied.join(", ") });
        for k in st["skipped"].as_array().into_iter().flatten() {
            println!("  {} not set: {}", s(&k["key"]), s(&k["why"]));
        }
        let restart: Vec<&str> = st["restart"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
        if !restart.is_empty() {
            println!("  Restart the daemon for {}", restart.join(", "));
        }
    }
    let folders = v["folders"].as_array().cloned().unwrap_or_default();
    if !folders.is_empty() {
        println!("Folders");
        for f in &folders {
            let state = match s(&f["state"]) {
                "added" => "added",
                "kept" => "here already",
                "missing" => "missing",
                "failed" => "failed",
                _ => "not restored",
            };
            let shared = if f["shared"] == true { ", shared" } else { "" };
            let groups = f["groups"].as_array().map_or(0, Vec::len);
            let groups = if groups > 0 { format!(", {groups} groups") } else { String::new() };
            println!("  {}  {state}{shared}{groups}", s(&f["path"]));
        }
    }
    for r in v["revoked"].as_array().into_iter().flatten() {
        println!(
            "Revoked    {}  ({}): {}, {} entries kept",
            s(&r["device"]),
            s(&r["device_fp"]),
            s(&r["outcome"]),
            n(&r["kept"])
        );
    }
}

/// `szn backup status`.
pub fn backup_status(v: &Value) {
    let dir = v["dir"].as_str().unwrap_or("no folder");
    let auto = if v["auto"] == true { "on" } else { "off" };
    println!("Automatic copies  {auto}, {dir}, keeping {}", v["keep"]);
    match &v["last"] {
        Value::Object(_) => println!(
            "Last copy         {}  {}  {}",
            time(&v["last"]["time"]),
            s(&v["last"]["path"]),
            size(v["last"]["size"].as_u64().unwrap_or(0))
        ),
        _ => println!("Last copy         none"),
    }
    if let Some(e) = v["error"].as_str() {
        println!("Error             {e}");
    }
    let sys = &v["system"];
    if sys.is_object() {
        match &sys["last"] {
            Value::Object(l) => {
                let without =
                    if l.get("blobs_left_out") == Some(&Value::Bool(true)) { ", without the small files" } else { "" };
                println!(
                    "System backup     {}  {}{without}",
                    time(&sys["last"]["time"]),
                    size(sys["last"]["size"].as_u64().unwrap_or(0))
                );
            }
            _ => println!("System backup     none"),
        }
        if let Some(e) = sys["error"].as_str() {
            println!("Error             {e}");
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn quota_texts() {
        assert_eq!(size(999), "999 B");
        assert_eq!(size(1_000), "1 KB");
        assert_eq!(size(1_500_000), "1.5 MB");
        assert_eq!(size(812_400_000), "812 MB");
        assert_eq!(size(1_000_000_000), "1 GB");
        assert_eq!(count(7), "7");
        assert_eq!(count(170_000), "170,000");
        assert_eq!(count(1_234_567), "1,234,567");
        let q =
            |measure: &str, used: u64, of: u64| json!({ "level": "near", "measure": measure, "used": used, "of": of });
        assert_eq!(quota(&q("blob_bytes", 812_000_000, 1_000_000_000)), "812 MB of 1 GB");
        assert_eq!(quota(&q("entries", 170_000, 200_000)), "170,000 of 200,000 entries");
        assert_eq!(quota(&q("per_day", 20_000, 20_000)), "20,000 of 20,000 entries in one day");
        let a = json!({ "name": "Night Choir", "quota": q("blob_bytes", 812_000_000, 1_000_000_000) });
        assert_eq!(quota_warning(&a).as_deref(), Some("Near quota: Night Choir: 812 MB of 1 GB"));
        let ok = json!({ "fp": "ab12", "quota": { "level": "ok" } });
        assert_eq!(quota_warning(&ok), None);
        // A trusted key closer to the budget it shares shows the budget's measure.
        let mut pooled = q("blob_bytes", 850_000_000, 1_000_000_000);
        pooled["pool"] = json!({ "keys": 40 });
        assert_eq!(quota(&pooled), "850 MB of 1 GB");
        pooled["shared"] = json!(true);
        assert_eq!(quota(&pooled), "850 MB of 1 GB, shared by 40 trusted keys");
    }

    #[test]
    fn download_lines() {
        let d = |state: &str, done: u64, waiting: Value, group: Value| {
            json!({ "id": 1, "state": state, "bytes_done": done, "bytes_total": 2 << 20, "peers": 1,
                "title": "Lux", "waiting": waiting, "group": group })
        };
        let line = download_line(&d("running", 1 << 19, Value::Null, Value::Null));
        assert!(line.contains(" 25%") && line.ends_with("Lux"), "{line}");
        // Never past the total.
        let line = download_line(&d("running", 2_600_000, Value::Null, Value::Null));
        assert!(line.contains("100%") && line.contains("2.0 MiB / 2.0 MiB"), "{line}");
        let line = download_line(&d("running", 1 << 19, json!("not_held"), Value::Null));
        assert!(line.ends_with("  (no peer has the rest)"), "{line}");
        let g = json!({ "id": "ab", "name": "feur" });
        let line = download_line(&d("running", 1 << 19, json!("not_held"), g.clone()));
        assert!(line.ends_with("[group feur]  (no member shares the rest)"), "{line}");
        assert_eq!(waiting_text(&d("running", 0, json!("no_peers"), g)), "no member online");
        assert_eq!(waiting_text(&d("running", 0, json!("not_answering"), Value::Null)), "peers not answering");
    }

    #[test]
    fn signers_and_groups() {
        let club = json!([{ "id": "aa".repeat(32), "name": "Listening Club" }]);
        let member = json!({ "fp": "ab12", "name": "Erin", "class": "unknown", "groups": club });
        assert_eq!(author(&member), "Erin (member of Listening Club)");
        let followed = json!({ "fp": "ab12", "name": "Alice", "class": "followed", "groups": club });
        assert_eq!(author(&followed), "Alice (followed)");
        assert_eq!(author(&json!({ "fp": "ab12", "class": "unknown" })), "ab12 (unknown signer)");
        let r = json!({
            "entry": "cd".repeat(32), "kind": "cd", "shown": { "title": "Glass", "artist": "Tide" },
            "author": member, "ts": 0, "group": club[0],
        });
        assert!(record_line(&r).contains("Erin (member of Listening Club)"), "{}", record_line(&r));
        assert!(record_line(&r).ends_with("  for Listening Club"), "{}", record_line(&r));
        let mut public = r.clone();
        public["group"] = Value::Null;
        assert!(!record_line(&public).contains(" for "), "{}", record_line(&public));
    }

    #[test]
    fn who_cannot_download() {
        let id = "aa".repeat(32);
        let club = json!({ "id": id, "name": "Listening Club" });
        // In a library folder shared with the group only.
        let mut v = json!({
            "sharing": { "folder": "/music/club", "library": true },
            "shared_with": { "folder": "/music/club", "public": false, "groups": [id] },
        });
        assert_eq!(cannot_download(&v, &club), None);
        assert_eq!(
            cannot_download(&v, &Value::Null).as_deref(),
            Some("The library folder /music/club is not shared: others cannot download this release.")
        );
        // Shared publicly, not with the group.
        v["sharing"] = Value::Null;
        v["shared_with"] = json!({ "folder": "/music/all", "public": true, "groups": [] });
        assert_eq!(
            cannot_download(&v, &club).as_deref(),
            Some(
                "Members of Listening Club cannot download this release: its folder is not shared with the group. To \
                 share it: szn library add /music/all --group 'Listening Club'"
            )
        );
        assert_eq!(cannot_download(&v, &Value::Null), None);
        // In no library folder.
        v["sharing"] = json!({ "folder": "/home/u/rips", "library": false, "others": 0 });
        v["shared_with"] = Value::Null;
        assert_eq!(
            cannot_download(&v, &club).as_deref(),
            Some(
                "Members of Listening Club cannot download this release: its folder is not shared with the group. To \
                 share it: szn library add /home/u/rips --no-share --group 'Listening Club'"
            )
        );
    }
}
