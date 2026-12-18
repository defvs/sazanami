//! The node's settings (SPEC §10, Local API): `config.toml` in the system's config folder ([`config_path`]), or in the data dir when
//! `--data-dir` is given, so that several local nodes keep apart.

use std::net::SocketAddr;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

/// Default address of the local API.
pub const DEFAULT_API: &str = "127.0.0.1:7740";

/// Every setting, with its default when the file does not name it.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    /// Address of the local HTTP API. Not loopback: the daemon warns that the token crosses the network unencrypted.
    pub api_listen: SocketAddr,
    /// Extra names the API accepts in the Host header (besides `127.0.0.1:<port>` and `localhost:<port>`).
    pub api_host_names: Vec<String>,
    /// Peer-to-peer listen addresses (multiaddrs); empty: every interface, TCP and QUIC, any port.
    pub p2p_listen: Vec<String>,
    /// Addresses peers can reach this node at that it cannot find out by itself (multiaddrs): a port forwarded by
    /// hand, or mapped by a host to another port. Announced at once, and tested by AutoNAT.
    pub p2p_external: Vec<String>,
    /// Bootstrap peers (multiaddrs with `/p2p/<peer id>`), dialled with the peer cache at start. Default: the
    /// built-in list ([`szn_net::node::BOOTSTRAP`]); `[]` for none.
    pub bootstrap: Vec<String>,
    /// The network profile: `desktop`, or `phone` (the timers of a phone, a DHT client, no AutoNAT server;
    /// docs/android/platform.md). The default is `phone` in the Android app.
    pub net_profile: String,
    /// On a metered network (mobile data, as the app reports it: `POST /api/network`), serve nothing and hold
    /// downloads until the user allows them there.
    pub wifi_only: bool,
    /// Feed sync on a metered network, every this many seconds (`sync_interval_secs` elsewhere).
    pub metered_sync_interval_secs: u64,
    /// Find peers on the LAN by mDNS.
    pub mdns: bool,
    /// Ask the router for a port mapping (UPnP).
    pub upnp: bool,
    /// Serve as a relay when publicly reachable.
    pub relay_server: bool,
    /// Turn relayed connections into direct ones by hole punching (DCUtR).
    pub hole_punching: bool,
    /// Act as a Kademlia server even before AutoNAT confirms reachability (tests on one machine, LAN).
    pub assume_reachable: bool,
    /// Provider announces per hour (SPEC §8).
    pub announce_per_hour: u32,
    /// How often the announcer runs, seconds (it also runs at once after a publish or a mirror change).
    pub announce_tick_secs: u64,
    /// DHT record store disk budget, bytes.
    pub record_budget: u64,
    /// Peers served at once.
    pub upload_slots: u32,
    /// Upload rate limit, bytes per second; 0 for none.
    pub upload_rate: u64,
    /// Where downloads go (a library folder). Default: the user's music folder + `Sazanami`, else
    /// `<data dir>/downloads`.
    pub download_dir: Option<PathBuf>,
    /// Whether the download folder is shared with peers.
    pub download_dir_shared: bool,
    /// Bytes to leave free on the download folder's disk, on top of what a download needs (SPEC §10: 2 × the
    /// estimate + 1 GiB).
    pub download_keep_free: u64,
    /// The name template of downloads (SPEC §10, Downloads); empty: the original folder and file names.
    pub download_name: String,
    /// Which extras downloads write: `auto` (all when the tracks land in a folder of their own, else none), `none`,
    /// `all`, or kinds separated by commas.
    pub download_extras: String,
    /// Embed the release's cover in downloaded tracks that have none.
    pub download_embed_cover: bool,
    /// Apply followed keys' metadata corrections to downloads: the default of the app's download window.
    pub download_apply_corrections: bool,
    /// Feed sync with connected peers, every this many seconds.
    pub sync_interval_secs: u64,
    /// Library rescan, every this many minutes (0: never; the watcher still runs).
    pub rescan_minutes: u64,
    /// Watch library folders for changes.
    pub watch: bool,
    /// Materialised track cache size (decoded tracks of formats that cannot be cut into pieces in place), bytes.
    pub track_cache_bytes: u64,
    /// Outboard cache size, bytes.
    pub outboard_cache_bytes: u64,
    /// Unknown-author entry cache (records found by lookups), bytes.
    pub entry_cache_bytes: u64,
    /// Ask the AccurateRip database about CD records when checking logs.
    pub accuraterip: bool,
    /// Write tag fixes made in the import review into the files too (SPEC §12).
    pub write_tag_fixes: bool,
    /// Make automatic backup copies into `backup_dir` (SPEC §10, Backups).
    pub backup_auto: bool,
    /// The folder of the automatic backup copies.
    pub backup_dir: Option<PathBuf>,
    /// How many automatic backup copies to keep there (the oldest of those the node made go).
    pub backup_keep: u32,
    /// The ffmpeg and ffprobe programs (TAK, APE, WavPack, TTA).
    pub ffmpeg: PathBuf,
    /// See `ffmpeg`.
    pub ffprobe: PathBuf,
}

/// [`Config::net_profile`] values.
pub const PROFILES: &[&str] = &["desktop", "phone"];

impl Default for Config {
    /// The desktop defaults; in the Android app, [`Config::phone`].
    fn default() -> Self {
        if cfg!(target_os = "android") { Self::phone() } else { Self::desktop() }
    }
}

impl Config {
    /// The defaults of a desktop node.
    pub fn desktop() -> Self {
        Self {
            api_listen: DEFAULT_API.parse().expect("valid default"),
            api_host_names: Vec::new(),
            p2p_listen: Vec::new(),
            p2p_external: Vec::new(),
            bootstrap: szn_net::node::BOOTSTRAP.iter().map(|a| a.to_string()).collect(),
            net_profile: "desktop".into(),
            wifi_only: true,
            metered_sync_interval_secs: 900,
            mdns: true,
            upnp: true,
            relay_server: true,
            hole_punching: true,
            assume_reachable: false,
            announce_per_hour: 300,
            announce_tick_secs: 60,
            record_budget: 1_000_000_000,
            upload_slots: 8,
            upload_rate: 0,
            download_dir: None,
            download_dir_shared: true,
            download_keep_free: 0,
            download_name: String::new(),
            download_extras: "auto".into(),
            download_embed_cover: false,
            download_apply_corrections: false,
            sync_interval_secs: 300,
            rescan_minutes: 60,
            watch: true,
            track_cache_bytes: 4 << 30,
            outboard_cache_bytes: 1 << 30,
            entry_cache_bytes: 256 << 20,
            accuraterip: true,
            write_tag_fixes: true,
            backup_auto: false,
            backup_dir: None,
            backup_keep: 7,
            ffmpeg: "ffmpeg".into(),
            ffprobe: "ffprobe".into(),
        }
    }

    /// The defaults of a phone (docs/android/platform.md, findings "Phone network"): the `phone` profile, no LAN
    /// discovery, UPnP or relay serving until turned on, and the announcer every 5 min.
    pub fn phone() -> Self {
        Self {
            net_profile: "phone".into(),
            mdns: false,
            upnp: false,
            relay_server: false,
            announce_tick_secs: 300,
            ..Self::desktop()
        }
    }

    /// Whether the node runs with a phone's profile.
    pub fn is_phone(&self) -> bool {
        self.net_profile == "phone"
    }

    /// Reads the file, or the defaults when it does not exist.
    #[allow(clippy::disallowed_methods, reason = "the settings file, in the data folder or given on the command line")]
    pub fn load(path: &Path) -> Result<Self> {
        match std::fs::read_to_string(path) {
            Ok(text) => {
                let c: Self = toml::from_str(&text).with_context(|| format!("reading {}", path.display()))?;
                c.check().with_context(|| format!("reading {}", path.display()))?;
                Ok(c)
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(e).with_context(|| format!("reading {}", path.display())),
        }
    }

    /// Checks the settings that have a syntax of their own.
    pub fn check(&self) -> Result<()> {
        if !PROFILES.contains(&self.net_profile.as_str()) {
            anyhow::bail!("net_profile: one of {}", PROFILES.join(", "));
        }
        if !self.download_name.is_empty() {
            szn_audio::naming::Template::parse(&self.download_name)
                .map_err(|e| anyhow::anyhow!("download_name: {e}"))?;
        }
        szn_audio::rebuild::Extras::parse(&self.download_extras)
            .map_err(|e| anyhow::anyhow!("download_extras: {e}"))?;
        if self.backup_keep == 0 {
            anyhow::bail!("backup_keep: at least 1");
        }
        if self.backup_dir.as_deref().is_some_and(|d| !d.is_absolute()) {
            anyhow::bail!("backup_dir: an absolute path");
        }
        Ok(())
    }

    /// The download folder for a node whose data dir is `data`.
    pub fn download_dir(&self, data: &Path) -> PathBuf {
        if let Some(d) = &self.download_dir {
            return d.clone();
        }
        match dirs::audio_dir() {
            Some(m) if !is_custom_data_dir(data) && portable_dir().is_none() => m.join("Sazanami"),
            _ => data.join("downloads"),
        }
    }
}

/// Whether `data` is not the default data dir (a test or extra local node): its downloads stay inside it.
fn is_custom_data_dir(data: &Path) -> bool {
    default_data_dir().is_none_or(|d| d != data)
}

/// The name of the file that makes a portable install (SPEC §10): beside the running program (`szn` or the app), it
/// makes that folder hold the node's data (in `data`), its settings and new root key files, and nothing go to the
/// user's profile. The Windows zip has one.
pub const PORTABLE_MARKER: &str = "portable";

/// The folder of the running program when it is a portable install.
#[allow(clippy::disallowed_methods, reason = "the program's own folder")]
pub fn portable_dir() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let dir = exe.parent()?;
    dir.join(PORTABLE_MARKER).is_file().then(|| dir.to_path_buf())
}

/// `$XDG_DATA_HOME/sazanami` (macOS: `~/Library/Application Support/sazanami`; Windows: `%LOCALAPPDATA%\sazanami`,
/// not the roaming profile, which a domain copies at every logon); in a portable install, `data` beside the program.
pub fn default_data_dir() -> Option<PathBuf> {
    match portable_dir() {
        Some(p) => Some(p.join("data")),
        None => dirs::data_local_dir().map(|d| d.join("sazanami")),
    }
}

/// Where the config of a node is: `<data dir>/config.toml` when a data dir is given or the install is portable, else
/// `$XDG_CONFIG_HOME/sazanami/config.toml` (macOS: `~/Library/Application Support/sazanami/config.toml`; Windows:
/// `%APPDATA%\sazanami\config.toml`).
pub fn config_path(data_dir_given: Option<&Path>) -> Option<PathBuf> {
    match data_dir_given {
        Some(d) => Some(d.join("config.toml")),
        None if portable_dir().is_some() => default_data_dir().map(|d| d.join("config.toml")),
        None => dirs::config_dir().map(|c| c.join("sazanami").join("config.toml")),
    }
}

/// The folder new root key files go to by default: the home folder, or the portable install's folder.
pub fn default_root_key_dir() -> Option<PathBuf> {
    portable_dir().or_else(dirs::home_dir)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_and_overrides() {
        let c: Config = toml::from_str("mdns = false\napi_listen = \"127.0.0.1:0\"").unwrap();
        assert!(!c.mdns);
        assert_eq!(c.api_listen.port(), 0);
        assert_eq!(c.announce_per_hour, 300);
        assert!(toml::from_str::<Config>("nope = 1").is_err());
        let round = toml::to_string(&Config::default()).unwrap();
        assert!(toml::from_str::<Config>(&round).is_ok());
        assert_eq!((c.download_name.as_str(), c.download_extras.as_str(), c.download_embed_cover), ("", "auto", false));
    }

    #[test]
    fn phone_defaults() {
        let (d, p) = (Config::desktop(), Config::phone());
        assert_eq!(Config::default().net_profile, "desktop");
        assert!(!d.is_phone() && p.is_phone());
        assert!(d.mdns && d.upnp && d.relay_server);
        assert!(!p.mdns && !p.upnp && !p.relay_server);
        assert_eq!((p.announce_tick_secs, p.sync_interval_secs, p.metered_sync_interval_secs), (300, 300, 900));
        assert!(p.wifi_only && d.wifi_only);
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        std::fs::write(&path, "net_profile = \"tablet\"").unwrap();
        assert!(format!("{:#}", Config::load(&path).unwrap_err()).contains("net_profile"));
    }

    #[test]
    fn bootstrap_is_the_built_in_list_unless_given() {
        let c = Config::default();
        assert!(!c.bootstrap.is_empty());
        for a in &c.bootstrap {
            let m: libp2p::Multiaddr = a.parse().unwrap_or_else(|e| panic!("{a}: {e}"));
            assert!(m.iter().any(|p| matches!(p, libp2p::multiaddr::Protocol::P2p(_))), "{a} has no /p2p/");
        }
        let none: Config = toml::from_str("bootstrap = []").unwrap();
        assert!(none.bootstrap.is_empty());
    }

    #[test]
    fn download_settings_checked() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        std::fs::write(
            &path,
            "download_name = \"%label%/%album%/%tracknum%. %track%\"\ndownload_extras = \"log,cue\"\n",
        )
        .unwrap();
        let c = Config::load(&path).unwrap();
        assert_eq!(c.download_extras, "log,cue");
        for bad in ["download_name = \"%nope%\"", "download_extras = \"tags\""] {
            std::fs::write(&path, bad).unwrap();
            let e = format!("{:#}", Config::load(&path).unwrap_err());
            assert!(e.contains(bad.split(' ').next().unwrap()), "{e}");
        }
    }
}
