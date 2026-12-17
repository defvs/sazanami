//! The Sazanami node daemon and its local HTTP API (Phase B).
//!
//! [`state::Node`] holds a node's data dir (store, keys, library); [`api`] serves the local HTTP API (SPEC §10) that
//! the `szn` command and the app use; [`run`] starts and stops the daemon.

#![cfg_attr(test, allow(clippy::disallowed_methods, reason = "unit tests: plain files on the host"))]

pub mod actions;
pub mod api;
pub mod apiproof;
pub mod backup;
pub mod browse;
pub mod catalog;
pub mod checks;
pub mod client;
pub mod config;
pub mod fsck;
pub mod imports;
pub mod keys;
pub mod librarian;
pub mod library;
pub mod net;
pub mod play;
pub mod private_groups;
pub mod resolve;
pub mod rootkey;
pub mod run;
pub mod settings;
pub mod show;
pub mod state;
pub mod tagfix;
pub mod views;
pub mod whois;
