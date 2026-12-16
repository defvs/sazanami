//! The AutoNAT (v2) client, split by network scope (SPEC §8, "Reachability").
//!
//! libp2p's client asks a random connected server to dial each candidate address back. Two things go wrong with it
//! on a home network:
//!
//! - A server on the same LAN reaches a public address of the router through hairpin NAT (the router loops the
//!   connection back and rewrites its source to its own LAN address), so it vouches for a public address that a
//!   firewall on this machine may close to the internet. Public addresses are therefore tested only through servers
//!   reached over a public address, and private ones only through servers on the LAN or this machine: one client
//!   for each side. A server dialled at a public IP of this node's own (one a candidate or confirmed address has) is
//!   behind the same router, reached through hairpin NAT: it counts as local. Its dial back would come in from the
//!   router's LAN address, which the public client never sees, so it would report the address unreachable.
//! - The swarm passes on no candidate it has already confirmed, so addresses confirmed without a test (a UPnP
//!   mapping, a configured external address) were never tested. Every confirmed public address is handed to the
//!   public client as a candidate; one AutoNAT has confirmed is only reported again, not tested again.
//!
//! Connections through a relay serve neither client: their remote address is the relay's.

use std::collections::{HashMap, HashSet};
use std::net::IpAddr;
use std::task::{Context, Poll};

use either::Either;
use libp2p::autonat::v2::client::{Behaviour as Client, Config, Event};
use libp2p::core::Endpoint;
use libp2p::core::transport::PortUse;
use libp2p::multiaddr::Protocol;
use libp2p::swarm::behaviour::{
    ConnectionClosed, ConnectionEstablished, ExternalAddrConfirmed, NewExternalAddrCandidate,
};
use libp2p::swarm::{
    ConnectionDenied, ConnectionId, FromSwarm, NetworkBehaviour, THandler, THandlerInEvent, THandlerOutEvent, ToSwarm,
    dummy,
};
use libp2p::{Multiaddr, PeerId};
use rand::rngs::StdRng;

use crate::reach::{self, Scope};

/// Which client tests an address, or uses a connection to a server.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Side {
    /// Public addresses and names.
    Public,
    /// LAN and loopback addresses.
    Local,
}

fn ip(a: &Multiaddr) -> Option<IpAddr> {
    match a.iter().next()? {
        Protocol::Ip4(ip) => Some(IpAddr::V4(ip)),
        Protocol::Ip6(ip) => Some(IpAddr::V6(ip)),
        _ => None,
    }
}

fn side(a: &Multiaddr) -> Option<Side> {
    match reach::scope(a) {
        Scope::Global | Scope::Dns => Some(Side::Public),
        Scope::Lan | Scope::Loopback => Some(Side::Local),
        Scope::Relayed | Scope::Unusable => None,
    }
}

type Inner = THandler<Client<StdRng>>;

/// Two AutoNAT clients, one per [`Side`].
pub(crate) struct Autonat {
    public: Client<StdRng>,
    local: Client<StdRng>,
    /// The side of each connection that has a client's handler.
    conns: HashMap<ConnectionId, Side>,
    /// Public IPs of this node's own (from candidates and confirmed addresses).
    own: HashSet<IpAddr>,
}

impl Autonat {
    /// `probe`: how often each client tests a candidate address.
    pub(crate) fn new(probe: std::time::Duration) -> Self {
        let client = || Client::new(rand::make_rng::<StdRng>(), Config::default().with_probe_interval(probe));
        Self { public: client(), local: client(), conns: HashMap::new(), own: HashSet::new() }
    }

    /// The side of a connection, from its remote address.
    fn conn_side(&self, remote: &Multiaddr) -> Option<Side> {
        match side(remote)? {
            Side::Public if ip(remote).is_some_and(|ip| self.own.contains(&ip)) => Some(Side::Local),
            s => Some(s),
        }
    }

    fn learn(&mut self, a: &Multiaddr) {
        if side(a) == Some(Side::Public)
            && let Some(ip) = ip(a)
        {
            self.own.insert(ip);
        }
    }

    fn client(&mut self, s: Side) -> &mut Client<StdRng> {
        match s {
            Side::Public => &mut self.public,
            Side::Local => &mut self.local,
        }
    }

    fn wrap(s: Side, h: Inner) -> Either<Either<Inner, Inner>, dummy::ConnectionHandler> {
        Either::Left(match s {
            Side::Public => Either::Left(h),
            Side::Local => Either::Right(h),
        })
    }
}

impl NetworkBehaviour for Autonat {
    type ConnectionHandler = Either<Either<Inner, Inner>, dummy::ConnectionHandler>;
    type ToSwarm = Event;

    fn handle_established_inbound_connection(
        &mut self,
        id: ConnectionId,
        peer: PeerId,
        local_addr: &Multiaddr,
        remote_addr: &Multiaddr,
    ) -> Result<THandler<Self>, ConnectionDenied> {
        let Some(s) = self.conn_side(remote_addr) else { return Ok(Either::Right(dummy::ConnectionHandler)) };
        let h = self.client(s).handle_established_inbound_connection(id, peer, local_addr, remote_addr)?;
        self.conns.insert(id, s);
        Ok(Self::wrap(s, h))
    }

    fn handle_established_outbound_connection(
        &mut self,
        id: ConnectionId,
        peer: PeerId,
        addr: &Multiaddr,
        role_override: Endpoint,
        port_use: PortUse,
    ) -> Result<THandler<Self>, ConnectionDenied> {
        let Some(s) = self.conn_side(addr) else { return Ok(Either::Right(dummy::ConnectionHandler)) };
        let h = self.client(s).handle_established_outbound_connection(id, peer, addr, role_override, port_use)?;
        self.conns.insert(id, s);
        Ok(Self::wrap(s, h))
    }

    fn on_swarm_event(&mut self, event: FromSwarm) {
        match event {
            // The side was chosen with the handler: the client that has the handler hears of the connection.
            FromSwarm::ConnectionEstablished(e @ ConnectionEstablished { connection_id, .. }) => {
                if let Some(&s) = self.conns.get(&connection_id) {
                    self.client(s).on_swarm_event(FromSwarm::ConnectionEstablished(e));
                }
            }
            FromSwarm::ConnectionClosed(e @ ConnectionClosed { connection_id, .. }) => {
                if let Some(s) = self.conns.remove(&connection_id) {
                    self.client(s).on_swarm_event(FromSwarm::ConnectionClosed(e));
                }
            }
            FromSwarm::NewExternalAddrCandidate(e @ NewExternalAddrCandidate { addr }) => {
                self.learn(addr);
                if let Some(s) = side(addr) {
                    self.client(s).on_swarm_event(FromSwarm::NewExternalAddrCandidate(e));
                }
            }
            FromSwarm::ExternalAddrConfirmed(ExternalAddrConfirmed { addr }) => {
                self.learn(addr);
                if side(addr) == Some(Side::Public) {
                    self.public.on_swarm_event(FromSwarm::NewExternalAddrCandidate(NewExternalAddrCandidate { addr }));
                }
            }
            _ => {}
        }
    }

    fn on_connection_handler_event(&mut self, peer: PeerId, id: ConnectionId, e: THandlerOutEvent<Self>) {
        match e {
            Either::Left(Either::Left(e)) => self.public.on_connection_handler_event(peer, id, e),
            Either::Left(Either::Right(e)) => self.local.on_connection_handler_event(peer, id, e),
            Either::Right(e) => match e {},
        }
    }

    fn poll(&mut self, cx: &mut Context<'_>) -> Poll<ToSwarm<Self::ToSwarm, THandlerInEvent<Self>>> {
        if let Poll::Ready(e) = self.public.poll(cx) {
            return Poll::Ready(e.map_in(|e| Either::Left(Either::Left(e))));
        }
        if let Poll::Ready(e) = self.local.poll(cx) {
            return Poll::Ready(e.map_in(|e| Either::Left(Either::Right(e))));
        }
        Poll::Pending
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sides() {
        let m = |s: &str| s.parse::<Multiaddr>().unwrap();
        assert_eq!(side(&m("/ip4/82.1.2.3/tcp/1")), Some(Side::Public));
        assert_eq!(side(&m("/dns4/example.org/tcp/1")), Some(Side::Public));
        // The router's LAN address: where hairpinned connections come from.
        assert_eq!(side(&m("/ip4/192.168.1.254/tcp/1")), Some(Side::Local));
        assert_eq!(side(&m("/ip4/127.0.0.1/udp/1/quic-v1")), Some(Side::Local));
        assert_eq!(
            side(&m("/ip4/82.1.2.3/tcp/1/p2p/12D3KooWGzBVTm2QLzEJmvxKSVYKxhSuBtrnNpbcHPPuwSFaAopn/p2p-circuit")),
            None
        );
        // A server behind the same router as this node, dialled at the router's public IP.
        let mut a = Autonat::new(std::time::Duration::from_secs(5));
        assert_eq!(a.conn_side(&m("/ip4/82.1.2.3/tcp/2")), Some(Side::Public));
        a.learn(&m("/ip4/82.1.2.3/udp/1/quic-v1"));
        a.learn(&m("/ip4/192.168.1.4/udp/1/quic-v1"));
        assert_eq!(a.conn_side(&m("/ip4/82.1.2.3/tcp/2")), Some(Side::Local));
        assert_eq!(a.conn_side(&m("/ip4/82.1.2.4/tcp/2")), Some(Side::Public));
        assert_eq!(a.own.len(), 1);
    }
}
