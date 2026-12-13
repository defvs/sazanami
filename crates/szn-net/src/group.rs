//! Group mode (SPEC §13, Group nodes): a node that runs for one private group. It runs the peer protocols only with
//! the peers its [`Gate`] admits (the group nodes of the group's members); every other peer gets identify, ping, hole
//! punching and `/szn/group/1`, over which it presents its credentials to the daemon's [`GroupHandler`]. It has no
//! DHT, no mDNS and no bootstrap list, and offers its relay (for hole punching) and AutoNAT to admitted peers only.

use std::collections::{HashMap, HashSet};
use std::fmt;
use std::sync::{Arc, Mutex, RwLock};

use libp2p::PeerId;
use libp2p::swarm::ConnectionId;

use crate::wire::{GroupRequest, GroupResponse};

/// The peers a group node admits, shared between the daemon (which sets them from the group's `peer` entries) and
/// the swarm (which checks them when a connection opens). Cheap to clone.
#[derive(Clone, Default)]
pub struct Gate {
    inner: Arc<GateInner>,
}

#[derive(Default)]
struct GateInner {
    admitted: RwLock<HashSet<PeerId>>,
    /// Open connections that were opened while their peer was not admitted: they run no peer protocol.
    shut: Mutex<HashMap<ConnectionId, PeerId>>,
}

impl fmt::Debug for Gate {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Gate({} admitted)", self.inner.admitted.read().unwrap_or_else(|e| e.into_inner()).len())
    }
}

impl Gate {
    /// A gate that admits nobody.
    pub fn new() -> Self {
        Self::default()
    }

    /// Whether `peer` is admitted.
    pub fn admits(&self, peer: &PeerId) -> bool {
        self.inner.admitted.read().unwrap_or_else(|e| e.into_inner()).contains(peer)
    }

    /// Admits exactly `peers`; returns those admitted before that no longer are.
    pub fn set(&self, peers: HashSet<PeerId>) -> Vec<PeerId> {
        let mut a = self.inner.admitted.write().unwrap_or_else(|e| e.into_inner());
        let gone = a.difference(&peers).copied().collect();
        *a = peers;
        gone
    }

    /// Admits one more peer.
    pub fn admit(&self, peer: PeerId) {
        self.inner.admitted.write().unwrap_or_else(|e| e.into_inner()).insert(peer);
    }

    /// The admitted peers.
    pub fn admitted(&self) -> Vec<PeerId> {
        self.inner.admitted.read().unwrap_or_else(|e| e.into_inner()).iter().copied().collect()
    }

    /// Whether a connection to `peer` opened before it was admitted is still open (that connection runs no peer
    /// protocol: the peer needs a new one).
    pub fn shut_out(&self, peer: &PeerId) -> bool {
        self.inner.shut.lock().unwrap_or_else(|e| e.into_inner()).values().any(|p| p == peer)
    }

    /// Whether the connection was opened while its peer was not admitted.
    pub(crate) fn is_shut(&self, id: &ConnectionId) -> bool {
        self.inner.shut.lock().unwrap_or_else(|e| e.into_inner()).contains_key(id)
    }

    pub(crate) fn opened_shut(&self, id: ConnectionId, peer: PeerId) {
        self.inner.shut.lock().unwrap_or_else(|e| e.into_inner()).insert(id, peer);
    }

    pub(crate) fn closed(&self, id: ConnectionId) {
        self.inner.shut.lock().unwrap_or_else(|e| e.into_inner()).remove(&id);
    }
}

/// Answers `/szn/group/1` requests: the daemon checks invites and credentials against its store. Called on a blocking
/// thread. An `Admitted` answer's `fresh` is set by the node (from whether the peer's connection was opened before it
/// was admitted).
pub trait GroupHandler: Send + Sync + 'static {
    /// Answers one request of `peer`.
    fn handle(&self, peer: PeerId, req: GroupRequest) -> GroupResponse;
}

/// How a node runs for a group ([`crate::NodeConfig::group`]).
#[derive(Clone)]
pub struct GroupMode {
    /// The peers admitted to the peer protocols.
    pub gate: Gate,
    /// Answers `/szn/group/1`.
    pub handler: Arc<dyn GroupHandler>,
}

impl fmt::Debug for GroupMode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("GroupMode").field("gate", &self.gate).finish_non_exhaustive()
    }
}
