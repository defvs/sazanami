//! The Android app's native library: the node (`szn-daemon`) run in the app's process, and the client the app's
//! Kotlin code reaches it with.
//!
//! The app talks to the node only through the local API (SPEC §10) on loopback, through [`SznNode::request`]: the
//! request proofs are made here with the API token, which never leaves this library, and answers without the
//! daemon's proof are refused, as `szn_daemon::client` does for the `szn` command and the desktop app. Calls that are
//! not API requests are the node's lifecycle, where the API is not up yet: set up an identity (new, from the recovery
//! words, from a root key file), start, stop, restart, and the node's state; and the calls that hold a root key: the
//! identities added in Settings, and the steps of a restore from a backup file (backup.rs).
//!
//! The Kotlin bindings are generated with UniFFI (proc-macros, no UDL) by `szn-mobile-bindgen`. Rust panics are
//! caught at the FFI edge by UniFFI (the call fails with an internal error) and on the node's thread (the state goes
//! to [`NodeState::Failed`]); both are logged.

#![cfg_attr(test, allow(clippy::disallowed_methods, reason = "unit tests: plain files on the host"))]

uniffi::setup_scaffolding!();

mod api;
mod backup;
#[cfg(target_os = "android")]
mod context;
mod error;
mod fd;
mod identity;
mod log;
mod node;
mod roots;
#[cfg(target_os = "android")]
mod storage;

pub use api::ApiAnswer;
pub use backup::{BackupContents, BackupFile};
pub use error::SznError;
pub use identity::{Identity, NewIdentity};
pub use node::{NodeListener, NodeState, SznNode};

/// The version of the node in this library (the workspace's version).
#[uniffi::export]
pub fn node_version() -> String {
    env!("CARGO_PKG_VERSION").to_owned()
}
