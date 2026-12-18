//! How the apps name what a restore did with the settings (`settings` of `POST /api/backup/restore`'s answer): each
//! `config.toml` key by its name on the Settings pages, and why one was not set, in plain words. One table, for the
//! desktop app and the Android app alike.

/// Each setting a backup can hold, with its name on the Settings pages. A name that says little out of its section
/// ("Folder", "Keep") takes the section's word.
pub const SETTING_NAMES: &[(&str, &str)] = &[
    ("api_listen", "API address"),
    ("api_host_names", "API host names"),
    ("p2p_listen", "Listen addresses"),
    ("p2p_external", "External addresses"),
    ("bootstrap", "Bootstrap peers"),
    ("net_profile", "Network profile"),
    ("wifi_only", "Share and download on Wi-Fi only"),
    ("metered_sync_interval_secs", "Sync on mobile data every"),
    ("mdns", "Find peers on the local network (mDNS)"),
    ("upnp", "Map the port on the router (UPnP)"),
    ("relay_server", "Relay for other peers when reachable"),
    ("hole_punching", "Hole punching"),
    ("assume_reachable", "Serve the DHT before reachability is confirmed"),
    ("announce_per_hour", "Announces"),
    ("announce_tick_secs", "Announce every"),
    ("record_budget", "DHT records"),
    ("upload_slots", "Upload slots"),
    ("upload_rate", "Upload limit"),
    ("download_dir", "Download folder"),
    ("download_dir_shared", "Share what is downloaded"),
    ("download_keep_free", "Keep free for downloads"),
    ("download_name", "Name template of downloads"),
    ("download_extras", "Extras of downloads"),
    ("download_embed_cover", "Embed cover"),
    ("download_apply_corrections", "Apply suggested corrections"),
    ("sync_interval_secs", "Sync every"),
    ("rescan_minutes", "Rescan every"),
    ("watch", "Watch the folders for changes"),
    ("track_cache_bytes", "Track cache"),
    ("outboard_cache_bytes", "Outboard cache"),
    ("entry_cache_bytes", "Entry cache"),
    ("accuraterip", "Check logs against AccurateRip"),
    ("write_tag_fixes", "Write tag fixes into my files"),
    ("backup_auto", "Automatic copies"),
    ("backup_dir", "Folder of the automatic copies"),
    ("backup_keep", "Automatic copies kept"),
    ("ffmpeg", "ffmpeg"),
    ("ffprobe", "ffprobe"),
];

/// A setting's name on the Settings pages; the key itself for one this version does not know.
pub fn setting_name(key: &str) -> &str {
    SETTING_NAMES.iter().find(|(k, _)| *k == key).map_or(key, |(_, n)| n)
}

/// Why a restore did not set `key` (a `why` of the report's `settings.skipped`), in plain words: `missing` (a folder or
/// program not found here), `made on <system>` (a setting of the computer the backup was made on), `unknown` (one a
/// newer version has); anything else is the settings check's own message, without the key it starts with and with
/// the settings it names in brackets by their names.
pub fn not_set_why(key: &str, why: &str) -> String {
    if why == "missing" {
        return if cfg!(target_os = "android") { "not on this phone" } else { "not on this computer" }.to_owned();
    }
    if why == "unknown" {
        return "not in this version of Sazanami".to_owned();
    }
    if let Some(system) = why.strip_prefix("made on ") {
        return format!("made on {}", system_name(system));
    }
    let mut out = why.strip_prefix(key).and_then(|w| w.strip_prefix(": ")).unwrap_or(why).to_owned();
    for (k, n) in SETTING_NAMES {
        out = out.replace(&format!("({k})"), &format!("({n})"));
    }
    out
}

/// A system's name as people write it (`linux`: Linux).
pub fn system_name(system: &str) -> &str {
    match system {
        "linux" => "Linux",
        "macos" => "macOS",
        "windows" => "Windows",
        "android" => "Android",
        other => other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;

    /// Every setting has a name of its own: a new one gets a name with it.
    #[test]
    fn every_setting_is_named_once() {
        let json = serde_json::to_value(Config::default()).unwrap();
        let keys: Vec<&String> = json.as_object().unwrap().keys().collect();
        for k in &keys {
            need_name(k);
        }
        assert_eq!(SETTING_NAMES.len(), keys.len(), "a name for a key that is no setting");
        let mut names: Vec<&str> = SETTING_NAMES.iter().map(|(_, n)| *n).collect();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), SETTING_NAMES.len(), "two settings named alike");
    }

    fn need_name(key: &str) {
        assert!(SETTING_NAMES.iter().any(|(k, _)| *k == key), "no name for the setting {key}");
    }

    #[test]
    fn names_and_reasons() {
        assert_eq!(setting_name("upload_slots"), "Upload slots");
        assert_eq!(setting_name("backup_dir"), "Folder of the automatic copies");
        assert_eq!(setting_name("from_a_newer_version"), "from_a_newer_version");
        assert_eq!(not_set_why("backup_dir", "missing"), "not on this computer");
        assert_eq!(not_set_why("api_listen", "made on android"), "made on Android");
        assert_eq!(not_set_why("api_listen", "made on plan9"), "made on plan9");
        assert_eq!(not_set_why("from_a_newer_version", "unknown"), "not in this version of Sazanami");
        assert_eq!(not_set_why("upload_slots", "upload_slots: at least 1"), "at least 1");
        assert_eq!(
            not_set_why("backup_auto", "backup_auto: choose the folder first (backup_dir)"),
            "choose the folder first (Folder of the automatic copies)"
        );
        assert_eq!(not_set_why("download_dir", "/x is not a folder"), "/x is not a folder");
    }
}
