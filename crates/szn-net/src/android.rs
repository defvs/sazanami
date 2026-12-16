//! Android: where the node's DNS servers come from.
//!
//! On Android hickory reads the system's DNS servers from the app's `ConnectivityManager` through JNI, with the app's
//! context (`ndk-context`); without one it panics. A `szn` run from a shell (adb, Termux) has no app, so the node
//! takes public resolvers instead, unless the app that embeds the node said it set its context up
//! ([`android_context_ready`]). DNS is only for `/dns` addresses: the bootstrap list holds IP addresses.

use std::sync::atomic::{AtomicBool, Ordering};

use libp2p::dns::{ResolverConfig, ResolverOpts};

static CONTEXT_READY: AtomicBool = AtomicBool::new(false);

/// Says that this process is an Android app whose context `ndk-context` holds (initialised before the node starts),
/// so the node reads the system's DNS servers through it.
pub fn android_context_ready() {
    CONTEXT_READY.store(true, Ordering::SeqCst);
}

/// The DNS servers of a node started now.
pub(crate) fn dns_config() -> (ResolverConfig, ResolverOpts) {
    if CONTEXT_READY.load(Ordering::SeqCst) {
        match hickory_resolver::system_conf::read_system_conf() {
            Ok(c) => return c,
            Err(e) => tracing::warn!("cannot read the system's DNS servers ({e}); using Cloudflare's"),
        }
    }
    (ResolverConfig::udp_and_tcp(&hickory_resolver::config::CLOUDFLARE), ResolverOpts::default())
}
