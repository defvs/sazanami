//! The network a phone is on, as its app reports it (`POST /api/network`, SPEC §10), and the switches of the
//! `szn-net` nodes that follow from it and the settings (docs/android/platform.md, "Phone networking"):
//!
//! - serving (pieces and files, announces, relay reservations): off on a metered network while `wifi_only` is on,
//!   with Data Saver on, and with no network; on a phone, also off until the app first reports;
//! - downloads held: on a metered network while `wifi_only` is on, until the user allows downloads there
//!   (`metered_downloads`, kept until the node stops);
//! - local network (mDNS, UPnP, LAN dials): off without the local network permission and on mobile data.
//!
//! A desktop node gets no report: every switch stays on.

use std::sync::Mutex;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use szn_net::SwitchState;

use crate::config::Config;

/// The kinds of network [`Report::kind`] takes.
pub const KINDS: &[&str] = &["unknown", "wifi", "ethernet", "cellular", "vpn", "other", "none"];

/// What the app knows of the device's default network.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Report {
    /// One of [`KINDS`].
    pub kind: String,
    /// The system counts the network metered (`None` until reported).
    pub metered: Option<bool>,
    /// Data Saver is on for the app.
    pub data_saver: bool,
    /// The app may use the local network (Android 17's permission; always on below).
    pub lan_permission: bool,
    /// An opaque name of the network: when it changes, the nodes start over on the new network.
    pub network: Option<String>,
}

impl Default for Report {
    fn default() -> Self {
        Self { kind: "unknown".into(), metered: None, data_saver: false, lan_permission: true, network: None }
    }
}

/// `POST /api/network`: what changed (each field optional).
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReportChange {
    /// See [`Report::kind`].
    pub kind: Option<String>,
    /// See [`Report::metered`].
    pub metered: Option<bool>,
    /// See [`Report::data_saver`].
    pub data_saver: Option<bool>,
    /// See [`Report::lan_permission`].
    pub lan_permission: Option<bool>,
    /// See [`Report::network`].
    pub network: Option<String>,
    /// The user allowed downloads on metered networks until the node stops (or took it back).
    pub metered_downloads: Option<bool>,
}

#[derive(Debug, Default)]
struct State {
    report: Report,
    reported: bool,
    metered_downloads: bool,
    /// Network changes seen (a new `network` name).
    changes: u64,
}

/// The reported network, shared by the public node and the group nodes.
#[derive(Debug, Default)]
pub struct Network {
    state: Mutex<State>,
}

/// What a report changed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Applied {
    /// The device moved to another network.
    pub moved: bool,
    /// The switches before and after.
    pub before: SwitchState,
    /// See `before`.
    pub after: SwitchState,
}

impl Network {
    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The switches for the settings `c`.
    pub fn switches(&self, c: &Config) -> SwitchState {
        let s = self.lock();
        switches(&s, c)
    }

    /// Whether the device is on a metered network.
    pub fn metered(&self) -> bool {
        self.lock().report.metered == Some(true)
    }

    /// How long the sync loop waits between rounds: `metered_sync_interval_secs` on a metered network.
    pub fn sync_interval_secs(&self, c: &Config) -> u64 {
        if self.metered() { c.metered_sync_interval_secs } else { c.sync_interval_secs }
    }

    /// Takes a report.
    pub fn apply(&self, change: &ReportChange, c: &Config) -> anyhow::Result<Applied> {
        if let Some(k) = &change.kind
            && !KINDS.contains(&k.as_str())
        {
            anyhow::bail!("kind: one of {}", KINDS.join(", "));
        }
        let mut s = self.lock();
        let before = switches(&s, c);
        let r = &mut s.report;
        let moved = match (&change.network, &r.network) {
            (Some(new), Some(old)) => new != old,
            _ => false,
        };
        if let Some(k) = &change.kind {
            r.kind = k.clone();
        }
        if let Some(m) = change.metered {
            r.metered = Some(m);
        }
        if let Some(d) = change.data_saver {
            r.data_saver = d;
        }
        if let Some(l) = change.lan_permission {
            r.lan_permission = l;
        }
        if let Some(n) = &change.network {
            r.network = Some(n.clone());
        }
        if let Some(m) = change.metered_downloads {
            s.metered_downloads = m;
        }
        s.reported = true;
        if moved {
            s.changes += 1;
        }
        Ok(Applied { moved, before, after: switches(&s, c) })
    }

    /// `GET /api/network`.
    pub fn view(&self, c: &Config) -> Value {
        let s = self.lock();
        let sw = switches(&s, c);
        json!({
            "profile": c.net_profile,
            "wifi_only": c.wifi_only,
            "reported": s.reported,
            "kind": s.report.kind,
            "metered": s.report.metered,
            "data_saver": s.report.data_saver,
            "lan_permission": s.report.lan_permission,
            "network": s.report.network,
            "metered_downloads": s.metered_downloads,
            "serving": sw.serving,
            "downloads_held": sw.hold_downloads,
            "lan": sw.lan,
            "sync_interval_secs": if s.report.metered == Some(true) {
                c.metered_sync_interval_secs
            } else {
                c.sync_interval_secs
            },
            "network_changes": s.changes,
        })
    }
}

impl crate::api::network::NetNetwork for super::Net {
    fn network(&self) -> Value {
        self.network.view(&self.node.settings())
    }

    fn set_network(&self, change: ReportChange) -> anyhow::Result<Value> {
        let live = self.node.settings();
        let a = self.network.apply(&change, &live)?;
        if a.moved {
            tracing::info!("the device moved to another network");
        }
        for (_, p2p) in self.all_p2p() {
            if a.moved {
                p2p.network_changed();
            }
            p2p.set_switches(a.after);
        }
        // A new network, or one where the node does more: sync soon (the radio is up anyway).
        if a.moved || a.before != a.after {
            self.wake.notify_one();
        }
        Ok(self.network.view(&live))
    }
}

/// Settings changed: the switches follow `wifi_only`.
pub(super) fn settings_changed(net: &super::Net, old: &Config, new: &Config) {
    if old.wifi_only != new.wifi_only {
        let s = net.network.switches(new);
        for (_, p2p) in net.all_p2p() {
            p2p.set_switches(s);
        }
    }
}

fn switches(s: &State, c: &Config) -> SwitchState {
    let r = &s.report;
    let metered = r.metered == Some(true);
    let serving = if s.reported {
        r.kind != "none" && !r.data_saver && !(c.wifi_only && metered)
    } else {
        // A phone serves once its app said on which network it is.
        !c.is_phone()
    };
    SwitchState {
        serving,
        hold_downloads: c.wifi_only && metered && !s.metered_downloads,
        lan: r.lan_permission && r.kind != "cellular" && r.kind != "none",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn change(kind: &str, metered: bool) -> ReportChange {
        ReportChange { kind: Some(kind.into()), metered: Some(metered), ..Default::default() }
    }

    #[test]
    fn desktop_keeps_everything_on() {
        let n = Network::default();
        let c = Config::desktop();
        assert_eq!(n.switches(&c), SwitchState::default());
        assert_eq!(n.sync_interval_secs(&c), 300);
    }

    #[test]
    fn phone_follows_the_network() {
        let n = Network::default();
        let mut c = Config::phone();
        let s = n.switches(&c);
        assert!(!s.serving && !s.hold_downloads && s.lan, "no serving before the first report");

        let a = n.apply(&ReportChange { network: Some("100".into()), ..change("wifi", false) }, &c).unwrap();
        assert!(!a.moved, "the first report is no move");
        assert_eq!(a.after, SwitchState::default());

        let a = n.apply(&ReportChange { network: Some("101".into()), ..change("cellular", true) }, &c).unwrap();
        assert!(a.moved);
        assert_eq!(a.after, SwitchState { serving: false, hold_downloads: true, lan: false });
        assert_eq!(n.sync_interval_secs(&c), 900);

        let a = n.apply(&ReportChange { metered_downloads: Some(true), ..Default::default() }, &c).unwrap();
        assert!(!a.moved && !a.after.hold_downloads && !a.after.serving, "downloads allowed, still no serving");

        c.wifi_only = false;
        assert!(n.switches(&c).serving, "wifi_only off: serving on mobile data too");

        n.apply(&ReportChange { data_saver: Some(true), ..change("wifi", false) }, &c).unwrap();
        assert!(!n.switches(&c).serving, "no serving with Data Saver");
        n.apply(&ReportChange { data_saver: Some(false), lan_permission: Some(false), ..Default::default() }, &c)
            .unwrap();
        let s = n.switches(&c);
        assert!(s.serving && !s.lan, "no local network without the permission");

        assert!(n.apply(&change("satellite", false), &c).is_err());
        let v = n.view(&c);
        assert_eq!((v["kind"].as_str(), v["network_changes"].as_u64()), (Some("wifi"), Some(1)));
    }
}
