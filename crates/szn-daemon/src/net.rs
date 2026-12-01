//! The network layer of the daemon (szn-net), behind [`crate::api::NetApi`].

use crate::run::NetStarter;

/// The network starter `szn daemon` uses.
pub fn starter() -> Option<NetStarter> {
    None
}
