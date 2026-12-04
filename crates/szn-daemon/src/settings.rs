//! Settings changed while the daemon runs (SPEC §10, `POST /api/settings`): the download folder. A change is written
//! to the settings file (`config.toml`), so that it holds at the next start too.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, anyhow, bail};
use serde_json::{Value, json};

use crate::config::Config;
use crate::state::Node;

/// The download folder is a library folder (shared unless the settings say not), so finished downloads are found and
/// served like the rest of the library. From here on the node names it by its canonical path, as the library does
/// (on macOS the temporary folders, for one, are reached through a link: `/var` is `/private/var`).
pub fn add_download_dir(node: &Node) -> Result<()> {
    let dir = node.download_dir();
    std::fs::create_dir_all(&dir).with_context(|| format!("creating the download folder {}", dir.display()))?;
    let dir = szn_sys::path::canonical(&dir)?;
    node.set_download_dir(dir.clone());
    let shared = node.config.download_dir_shared;
    match node.store.roots()?.into_iter().find(|r| r.path == dir) {
        Some(r) if r.shared == shared => {}
        Some(r) => {
            node.library.remove(r.id)?;
            node.library.add(&dir, shared)?;
        }
        None => {
            node.library.add(&dir, shared)?;
        }
    }
    Ok(())
}

/// `POST /api/settings` with `download_dir`: the folder is made if needed, written to the settings file and used at
/// once. It becomes a library folder; the previous download folder stops being one if it holds no files.
pub fn set_download_dir(node: &Node, path: &Path) -> Result<Value> {
    let _one = node.settings.lock().unwrap_or_else(|e| e.into_inner());
    if !path.is_absolute() {
        bail!("the download folder must be given as an absolute path");
    }
    let dir = resolve(path)?;
    let data = &szn_sys::path::canonical(&node.paths.data).unwrap_or_else(|_| node.paths.data.clone());
    if data.starts_with(&dir) || (dir.starts_with(data) && dir != data.join("downloads")) {
        bail!("the download folder cannot hold the node's data folder or be inside it");
    }
    std::fs::create_dir_all(&dir).with_context(|| format!("creating the download folder {}", dir.display()))?;
    if !dir.is_dir() {
        bail!("{} is not a folder", dir.display());
    }
    let text = dir.to_str().ok_or_else(|| anyhow!("{}: the settings file takes UTF-8 paths only", dir.display()))?;
    write_setting(&node.config_file, "download_dir", &toml::Value::String(text.to_owned()).to_string(), |c| {
        c.download_dir = Some(dir.clone());
    })?;
    let old = node.download_dir();
    node.set_download_dir(dir.clone());
    add_download_dir(node)?;
    if let Ok(old) = szn_sys::path::canonical(&old)
        && old != dir
        && let Some(r) = node.store.roots()?.into_iter().find(|r| r.path == old)
        && node.store.files(r.id)?.is_empty()
        && std::fs::read_dir(&old).is_ok_and(|mut d| d.next().is_none())
    {
        node.library.remove(r.id)?;
    }
    tracing::info!("download folder: {}", dir.display());
    Ok(json!({ "download_dir": dir, "download_dir_shared": node.config.download_dir_shared }))
}

/// `path` with links resolved, the part that does not exist yet included.
fn resolve(path: &Path) -> Result<PathBuf> {
    let mut base = path;
    let mut rest = Vec::new();
    while !base.exists() {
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

/// Sets one top-level key of the settings file to `value` (TOML), keeping the rest of the file as it is. The file
/// written must read back as the settings it held with `change` made, else nothing is written.
fn write_setting(file: &Path, key: &str, value: &str, change: impl FnOnce(&mut Config)) -> Result<()> {
    let old = match std::fs::read_to_string(file) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(e).with_context(|| format!("reading {}", file.display())),
    };
    let mut want: Config = toml::from_str(&old).with_context(|| format!("reading {}", file.display()))?;
    change(&mut want);
    let mut lines = Vec::new();
    let mut done = false;
    for line in old.lines() {
        let is_key = line.trim_start().strip_prefix(key).is_some_and(|rest| rest.trim_start().starts_with('='));
        if is_key {
            if !done {
                lines.push(format!("{key} = {value}"));
                done = true;
            }
            continue;
        }
        lines.push(line.to_owned());
    }
    if !done {
        lines.push(format!("{key} = {value}"));
    }
    let new = lines.join("\n") + "\n";
    let got: Config = toml::from_str(&new).with_context(|| format!("{} could not be changed", file.display()))?;
    if serde_json::to_value(&got)? != serde_json::to_value(&want)? {
        bail!("{} could not be changed: set {key} in it by hand", file.display());
    }
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
    }
    let tmp = tmp_name(file);
    std::fs::write(&tmp, new).with_context(|| format!("writing {}", tmp.display()))?;
    std::fs::rename(&tmp, file).with_context(|| format!("writing {}", file.display()))?;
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

    #[test]
    fn one_key_changes_and_the_rest_stays() {
        let dir = tempfile::tempdir().unwrap();
        let f = dir.path().join("config.toml");
        let set = |v: &str| {
            write_setting(&f, "download_dir", &toml::Value::String(v.into()).to_string(), |c| {
                c.download_dir = Some(v.into())
            })
        };
        set("/music/a").unwrap();
        assert_eq!(std::fs::read_to_string(&f).unwrap(), "download_dir = \"/music/a\"\n");
        std::fs::write(
            &f,
            "# mine\nmdns = false\ndownload_dir_shared = false\ndownload_dir=\"/old\"\nbootstrap = [\n  \"x\",\n]\n",
        )
        .unwrap();
        set("/music/b \"quoted\"").unwrap();
        let text = std::fs::read_to_string(&f).unwrap();
        assert!(text.starts_with("# mine\nmdns = false\ndownload_dir_shared = false\ndownload_dir = "), "{text}");
        let c = Config::load(&f).unwrap();
        assert_eq!(c.download_dir.as_deref(), Some(Path::new("/music/b \"quoted\"")));
        assert!(!c.mdns && !c.download_dir_shared);
        assert_eq!(c.bootstrap, vec!["x".to_string()]);
        // A file the edit would not keep as it was is left alone.
        let odd = "download_dir_note = 1\n";
        std::fs::write(&f, odd).unwrap();
        assert!(set("/music/c").is_err());
        assert_eq!(std::fs::read_to_string(&f).unwrap(), odd);
    }
}
