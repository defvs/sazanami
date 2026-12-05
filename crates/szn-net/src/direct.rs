//! A behaviour that runs only on direct connections (SPEC §8: a relay carries introductions, not the peer
//! protocols). On a relayed connection the wrapped behaviour gets no handler and sees no event: its protocols are not
//! offered there (a peer that asks over a relay is refused at protocol negotiation) and it never sends over one.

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

use crate::serve::is_relayed;

pub struct DirectOnly<B> {
    inner: B,
    /// The relayed connections, with their peer.
    relayed: HashMap<ConnectionId, PeerId>,
}

impl<B> DirectOnly<B> {
    pub fn new(inner: B) -> Self {
        Self { inner, relayed: HashMap::new() }
    }

    /// The relayed connections to `peer`, which the wrapped behaviour does not count.
    fn relayed_to(&self, peer: &PeerId) -> usize {
        self.relayed.values().filter(|p| *p == peer).count()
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
        if is_relayed(local) {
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
        if is_relayed(local) || is_relayed(remote) {
            self.relayed.insert(id, peer);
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
        if is_relayed(addr) {
            self.relayed.insert(id, peer);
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
                if self.relayed.remove(&e.connection_id).is_none() {
                    let remaining_established = e.remaining_established.saturating_sub(self.relayed_to(&e.peer_id));
                    self.inner
                        .on_swarm_event(FromSwarm::ConnectionClosed(ConnectionClosed { remaining_established, ..e }));
                }
            }
            FromSwarm::AddressChange(e) if self.relayed.contains_key(&e.connection_id) => {}
            // A connection another behaviour denied after this one took it never opens.
            FromSwarm::DialFailure(e) if self.relayed.remove(&e.connection_id).is_some() => {}
            FromSwarm::ListenFailure(e) if self.relayed.remove(&e.connection_id).is_some() => {}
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
