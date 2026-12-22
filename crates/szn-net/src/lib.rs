//! Networking for Sazanami (Phase A4).
//!
//! The libp2p swarm, the SQLite-backed Kademlia record store and announce budget (SPEC §8), bootstrap, the peer
//! protocols (§9) and the download scheduler. It works against the `szn-model` traits (`EntryStore`, `BlobStore`,
//! `OutboardStore`, `PieceSource`, `PieceDecoder`, `AnnounceSource`).

#![cfg_attr(test, allow(clippy::disallowed_methods, reason = "unit tests: plain files on the host"))]
#![warn(missing_docs)]

#[cfg(target_os = "android")]
pub mod android;
pub mod announce;
mod autonat;
mod direct;
pub mod download;
pub mod dstore;
pub mod feed;
pub mod group;
pub mod keys;
pub mod limits;
pub mod meter;
pub mod mobile;
mod moved;
pub mod node;
pub mod origin;
pub mod outboard;
pub mod pieces;
mod punch;
pub mod reach;
pub mod records;
pub mod serve;
pub mod served;
mod tcp;
pub mod wire;

pub use download::{ContentProgress, DownloadError, DownloadStats, PeerStats, Waiting};
pub use dstore::{BlobSpec, DownloadId, DownloadInfo, DownloadSpec, DownloadState, TrackSpec};
pub use group::{Gate, GroupHandler, GroupMode};
pub use keys::DhtKey;
pub use mobile::{SwitchState, Timers};
pub use node::{
    AnnounceStatus, AutonatTest, FindError, Found, NetStatus, Node, NodeConfig, NodeError, PeerInfo, RelayListen,
    RequestError, Requester, Traffic, load_keypair,
};
pub use reach::{PathKind, Reachability};
pub use serve::{Request, Response, Stores};
pub use served::{UPLOAD_GAP, Upload};
