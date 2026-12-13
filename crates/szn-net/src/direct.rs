//! A behaviour that runs only on direct connections (SPEC §8: a relay carries introductions, not the peer
//! protocols). On a relayed connection the wrapped behaviour gets no handler and sees no event: its protocols are not
//! offered there (a peer that asks over a relay is refused at protocol negotiation) and it never sends over one.
//!
//! On a group node it also runs only with the peers its [`Gate`] admits when the connection opens (SPEC §13,
//! Admission); [`DirectOnly::any_path`] keeps the gate but lets relayed connections through.

use std::collections::HashMap;
use std::ops::{Deref, DerefMut};
use std::task::{Context, Poll};

use either::Either;
use libp2p::core::Endpoint;
use libp2p::core::transport::PortUse;
use libp2p::swarm::behaviour::{ConnectionClosed, ConnectionEstablished};
use libp2p::swarm::{
    ConnectionDenied, ConnectionId, FromSwarm, NetworkBehaviour, THandler, THandlerInEvent, THandlerOutEvent, ToSwarm,
    dummy,
};
use libp2p::{Multiaddr, PeerId};

use crate::group::Gate;
use crate::serve::is_relayed;

pub struct DirectOnly<B> {
    inner: B,
    /// The connections the wrapped behaviour does not run on (relayed, or with a peer not admitted), with their peer.
    relayed: HashMap<ConnectionId, PeerId>,
    /// Relayed connections are not left out.
    any_path: bool,
    /// Only admitted peers.
    gate: Option<Gate>,
}

impl<B> DirectOnly<B> {
    pub fn new(inner: B) -> Self {
        Self { inner, relayed: HashMap::new(), any_path: false, gate: None }
    }

    /// Runs only with the peers `gate` admits when a connection opens.
    pub fn gated(mut self, gate: Option<Gate>) -> Self {
        self.gate = gate;
        self
    }

    /// Runs on relayed connections too (only the gate applies).
    pub fn any_path(mut self) -> Self {
        self.any_path = true;
        self
    }

    /// The left-out connections to `peer`, which the wrapped behaviour does not count.
    fn relayed_to(&self, peer: &PeerId) -> usize {
        self.relayed.values().filter(|p| *p == peer).count()
    }

    /// Leaves the connection out when it is relayed (`relayed`) or its peer is not admitted.
    fn leave_out(&mut self, id: ConnectionId, peer: PeerId, relayed: bool) -> bool {
        if relayed && !self.any_path {
            self.relayed.insert(id, peer);
            return true;
        }
        if let Some(g) = &self.gate
            && !g.admits(&peer)
        {
            g.opened_shut(id, peer);
            self.relayed.insert(id, peer);
            return true;
        }
        false
    }

    fn forget(&mut self, id: ConnectionId) -> bool {
        if let Some(g) = &self.gate {
            g.closed(id);
        }
        self.relayed.remove(&id).is_some()
    }
}

impl<B> Deref for DirectOnly<B> {
    type Target = B;
    fn deref(&self) -> &B {
        &self.inner
    }
}

impl<B> DerefMut for DirectOnly<B> {
    fn deref_mut(&mut self) -> &mut B {
        &mut self.inner
    }
}

impl<B: NetworkBehaviour> NetworkBehaviour for DirectOnly<B> {
    type ConnectionHandler = Either<THandler<B>, dummy::ConnectionHandler>;
    type ToSwarm = B::ToSwarm;

    fn handle_pending_inbound_connection(
        &mut self,
        id: ConnectionId,
        local: &Multiaddr,
        remote: &Multiaddr,
    ) -> Result<(), ConnectionDenied> {
        if is_relayed(local) && !self.any_path {
            return Ok(());
        }
        self.inner.handle_pending_inbound_connection(id, local, remote)
    }

    fn handle_established_inbound_connection(
        &mut self,
        id: ConnectionId,
        peer: PeerId,
        local: &Multiaddr,
        remote: &Multiaddr,
    ) -> Result<THandler<Self>, ConnectionDenied> {
        // On the listening end of a circuit the remote address is only `/p2p/<peer>`: the circuit is in the local one.
        if self.leave_out(id, peer, is_relayed(local) || is_relayed(remote)) {
            return Ok(Either::Right(dummy::ConnectionHandler));
        }
        Ok(Either::Left(self.inner.handle_established_inbound_connection(id, peer, local, remote)?))
    }

    fn handle_pending_outbound_connection(
        &mut self,
        id: ConnectionId,
        peer: Option<PeerId>,
        addresses: &[Multiaddr],
        role: Endpoint,
    ) -> Result<Vec<Multiaddr>, ConnectionDenied> {
        self.inner.handle_pending_outbound_connection(id, peer, addresses, role)
    }

    fn handle_established_outbound_connection(
        &mut self,
        id: ConnectionId,
        peer: PeerId,
        addr: &Multiaddr,
        role: Endpoint,
        port_use: PortUse,
    ) -> Result<THandler<Self>, ConnectionDenied> {
        if self.leave_out(id, peer, is_relayed(addr)) {
            return Ok(Either::Right(dummy::ConnectionHandler));
        }
        Ok(Either::Left(self.inner.handle_established_outbound_connection(id, peer, addr, role, port_use)?))
    }

    fn on_swarm_event(&mut self, event: FromSwarm) {
        // The wrapped behaviour sees only the direct connections, and counts only those.
        match event {
            FromSwarm::ConnectionEstablished(e) => {
                if !self.relayed.contains_key(&e.connection_id) {
                    let other_established = e.other_established.saturating_sub(self.relayed_to(&e.peer_id));
                    self.inner.on_swarm_event(FromSwarm::ConnectionEstablished(ConnectionEstablished {
                        other_established,
                        ..e
                    }));
                }
            }
            FromSwarm::ConnectionClosed(e) => {
                if !self.forget(e.connection_id) {
                    let remaining_established = e.remaining_established.saturating_sub(self.relayed_to(&e.peer_id));
                    self.inner
                        .on_swarm_event(FromSwarm::ConnectionClosed(ConnectionClosed { remaining_established, ..e }));
                }
            }
            FromSwarm::AddressChange(e) if self.relayed.contains_key(&e.connection_id) => {}
            // A connection another behaviour denied after this one took it never opens.
            FromSwarm::DialFailure(e) if self.forget(e.connection_id) => {}
            FromSwarm::ListenFailure(e) if self.forget(e.connection_id) => {}
            e => self.inner.on_swarm_event(e),
        }
    }

    fn on_connection_handler_event(&mut self, peer: PeerId, id: ConnectionId, event: THandlerOutEvent<Self>) {
        match event {
            Either::Left(e) => self.inner.on_connection_handler_event(peer, id, e),
            Either::Right(never) => match never {},
        }
    }

    fn poll(&mut self, cx: &mut Context<'_>) -> Poll<ToSwarm<Self::ToSwarm, THandlerInEvent<Self>>> {
        self.inner.poll(cx).map(|e| e.map_in(Either::Left))
    }
}
