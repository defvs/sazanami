//! Dials without moved addresses (SPEC §8). A Kademlia lookup asks the providers that other nodes list as peers of
//! the query, at the addresses of those nodes' provider records, which it keeps for the query only (libp2p-kad
//! `discovered`): neither the address book nor the routing table holds them. A restored node's old peer ID stays in
//! those records for up to 48 hours at the address the node now answers with its new ID, so each lookup of a key the
//! old ID provided dialled it there again, though a dial had already found the address moved ([`AddressBook::moved`]).
//! [`Unmoved`] takes the moved addresses out of those the wrapped behaviour gives a dial.

use std::ops::{Deref, DerefMut};
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};

use libp2p::core::Endpoint;
use libp2p::core::transport::PortUse;
use libp2p::swarm::{
    ConnectionDenied, ConnectionId, FromSwarm, NetworkBehaviour, THandler, THandlerInEvent, THandlerOutEvent, ToSwarm,
};
use libp2p::{Multiaddr, PeerId};

use crate::serve::AddressBook;

/// A behaviour whose addresses for a dial leave out those where a dial of the peer found another peer.
pub struct Unmoved<B> {
    inner: B,
    book: Arc<Mutex<AddressBook>>,
}

impl<B> Unmoved<B> {
    pub fn new(inner: B, book: Arc<Mutex<AddressBook>>) -> Self {
        Self { inner, book }
    }
}

impl<B> Deref for Unmoved<B> {
    type Target = B;
    fn deref(&self) -> &B {
        &self.inner
    }
}

impl<B> DerefMut for Unmoved<B> {
    fn deref_mut(&mut self) -> &mut B {
        &mut self.inner
    }
}

impl<B: NetworkBehaviour> NetworkBehaviour for Unmoved<B> {
    type ConnectionHandler = THandler<B>;
    type ToSwarm = B::ToSwarm;

    fn handle_pending_inbound_connection(
        &mut self,
        id: ConnectionId,
        local: &Multiaddr,
        remote: &Multiaddr,
    ) -> Result<(), ConnectionDenied> {
        self.inner.handle_pending_inbound_connection(id, local, remote)
    }

    fn handle_established_inbound_connection(
        &mut self,
        id: ConnectionId,
        peer: PeerId,
        local: &Multiaddr,
        remote: &Multiaddr,
    ) -> Result<THandler<Self>, ConnectionDenied> {
        self.inner.handle_established_inbound_connection(id, peer, local, remote)
    }

    fn handle_pending_outbound_connection(
        &mut self,
        id: ConnectionId,
        peer: Option<PeerId>,
        addresses: &[Multiaddr],
        role: Endpoint,
    ) -> Result<Vec<Multiaddr>, ConnectionDenied> {
        let mut addrs = self.inner.handle_pending_outbound_connection(id, peer, addresses, role)?;
        if let Some(p) = peer {
            let book = self.book.lock().unwrap();
            if book.has_moved(&p) {
                let before = addrs.len();
                addrs.retain(|a| !book.is_moved_addr(&p, a));
                if addrs.len() < before {
                    tracing::debug!(peer = %p, "{} moved addresses left out of a dial", before - addrs.len());
                }
            }
        }
        Ok(addrs)
    }

    fn handle_established_outbound_connection(
        &mut self,
        id: ConnectionId,
        peer: PeerId,
        addr: &Multiaddr,
        role: Endpoint,
        port_use: PortUse,
    ) -> Result<THandler<Self>, ConnectionDenied> {
        self.inner.handle_established_outbound_connection(id, peer, addr, role, port_use)
    }

    fn on_swarm_event(&mut self, event: FromSwarm) {
        self.inner.on_swarm_event(event)
    }

    fn on_connection_handler_event(&mut self, peer: PeerId, id: ConnectionId, event: THandlerOutEvent<Self>) {
        self.inner.on_connection_handler_event(peer, id, event)
    }

    fn poll(&mut self, cx: &mut Context<'_>) -> Poll<ToSwarm<Self::ToSwarm, THandlerInEvent<Self>>> {
        self.inner.poll(cx)
    }
}
