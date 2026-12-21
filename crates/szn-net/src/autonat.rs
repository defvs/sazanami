//! The AutoNAT (v2) client, split by network scope (SPEC §8, "Reachability").
//!
//! libp2p's client asks a random connected server to dial each candidate address back. Three things go wrong with
//! it:
//!
//! - A server on the same LAN reaches a public address of the router through hairpin NAT (the router loops the
//!   connection back and rewrites its source to its own LAN address), so it vouches for a public address that a
//!   firewall on this machine may close to the internet. Public addresses are therefore tested only through servers
//!   reached over a public address, and private ones only through servers on the LAN or this machine: one client
//!   for each side. A server dialled at a public IP of this node's own (one a confirmed address has) is behind the
//!   same router, reached through hairpin NAT: it counts as local. Its dial back would come in from the router's LAN
//!   address, which the public client never sees, so it would report the address unreachable. A candidate does not
//!   count: it is only what a peer says it sees, and a peer naming a server's IP would leave that server testing
//!   nothing public.
//! - The swarm passes on no candidate it has already confirmed, so addresses confirmed without a test (a UPnP
//!   mapping, a configured external address) were never tested. Every confirmed public address is handed to the
//!   public client as a candidate; one AutoNAT has confirmed is only reported again, not tested again.
//! - The client keeps each candidate's verdict for good and tests only candidates it has not tested: after a network
//!   change an address tested on an earlier network would never be tested again. A network change builds both
//!   clients anew ([`Autonat::reset`]).
//!
//! Connections through a relay serve neither client: their remote address is the relay's.

use std::collections::{HashMap, HashSet};
use std::net::IpAddr;
use std::task::{Context, Poll};
use std::time::Duration;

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
    probe: Duration,
    /// The side of each connection that has a handler of the current clients.
    conns: HashMap<ConnectionId, Side>,
    /// Connections opened before the clients were built anew ([`Autonat::reset`]): their handlers report to clients
    /// that are gone, so what they report is dropped.
    stale: HashSet<ConnectionId>,
    /// Public IPs of this node's own (from confirmed addresses).
    own: HashSet<IpAddr>,
}

fn new_client(probe: Duration) -> Client<StdRng> {
    Client::new(rand::make_rng::<StdRng>(), Config::default().with_probe_interval(probe))
}

impl Autonat {
    /// `probe`: how often each client tests a candidate address.
    pub(crate) fn new(probe: Duration) -> Self {
        Self {
            public: new_client(probe),
            local: new_client(probe),
            probe,
            conns: HashMap::new(),
            stale: HashSet::new(),
            own: HashSet::new(),
        }
    }

    /// Starts over on a new network (docs/android/platform.md, "Network changes"): both clients are built anew,
    /// without candidates, verdicts or servers, and the own IPs are forgotten. `confirmed`: the external addresses
    /// kept (configured ones), handed to the new clients as confirmed ones are.
    ///
    /// The connections open now keep handlers of the old clients, and serve neither new one (a server's support is
    /// reported once per connection): the bootstrap peers, dialled again on a network change, and every connection
    /// opened from now on do.
    pub(crate) fn reset<'a>(&mut self, confirmed: impl IntoIterator<Item = &'a Multiaddr>) {
        self.public = new_client(self.probe);
        self.local = new_client(self.probe);
        self.stale.extend(self.conns.drain().map(|(id, _)| id));
        self.own.clear();
        for addr in confirmed {
            self.confirmed(addr);
        }
    }

    /// An external address was confirmed: a public one's IP is this node's, and the public client tests it too.
    fn confirmed(&mut self, addr: &Multiaddr) {
        if side(addr) == Some(Side::Public) {
            if let Some(ip) = ip(addr) {
                self.own.insert(ip);
            }
            self.public.on_swarm_event(FromSwarm::NewExternalAddrCandidate(NewExternalAddrCandidate { addr }));
        }
    }

    /// The side of a connection, from its remote address.
    fn conn_side(&self, remote: &Multiaddr) -> Option<Side> {
        match side(remote)? {
            Side::Public if ip(remote).is_some_and(|ip| self.own.contains(&ip)) => Some(Side::Local),
            s => Some(s),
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
                } else {
                    self.stale.remove(&connection_id);
                }
            }
            FromSwarm::NewExternalAddrCandidate(e @ NewExternalAddrCandidate { addr }) => {
                if let Some(s) = side(addr) {
                    self.client(s).on_swarm_event(FromSwarm::NewExternalAddrCandidate(e));
                }
            }
            FromSwarm::ExternalAddrConfirmed(ExternalAddrConfirmed { addr }) => self.confirmed(addr),
            _ => {}
        }
    }

    fn on_connection_handler_event(&mut self, peer: PeerId, id: ConnectionId, e: THandlerOutEvent<Self>) {
        // A test started before a network change ends unheard; a server's dial back for it finds no nonce.
        if self.stale.contains(&id) {
            return;
        }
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
        a.confirmed(&m("/ip4/82.1.2.3/udp/1/quic-v1"));
        a.confirmed(&m("/ip4/192.168.1.4/udp/1/quic-v1"));
        assert_eq!(a.conn_side(&m("/ip4/82.1.2.3/tcp/2")), Some(Side::Local));
        assert_eq!(a.conn_side(&m("/ip4/82.1.2.4/tcp/2")), Some(Side::Public));
        assert_eq!(a.own.len(), 1);
    }

    /// A candidate is only what a peer says it sees: a peer reporting a server's IP as this node's observed address
    /// does not make that server count as local. A confirmed address does, until a network change.
    #[test]
    fn own_ips_only_from_confirmed_addresses() {
        let m = |s: &str| s.parse::<Multiaddr>().unwrap();
        let mut a = Autonat::new(std::time::Duration::from_secs(5));
        let server = m("/ip4/82.1.2.3/udp/4001/quic-v1");
        let told = m("/ip4/82.1.2.3/udp/1/quic-v1");
        a.on_swarm_event(FromSwarm::NewExternalAddrCandidate(NewExternalAddrCandidate { addr: &told }));
        assert_eq!(a.conn_side(&server), Some(Side::Public), "a candidate made a server count as local");
        let mine = m("/ip4/82.1.2.4/udp/1/quic-v1");
        a.on_swarm_event(FromSwarm::ExternalAddrConfirmed(ExternalAddrConfirmed { addr: &mine }));
        assert_eq!(a.conn_side(&m("/ip4/82.1.2.4/tcp/2")), Some(Side::Local));
        a.reset([]);
        assert_eq!(a.conn_side(&m("/ip4/82.1.2.4/tcp/2")), Some(Side::Public), "a network change forgets the own IPs");
        // A configured address, kept across the change, still counts.
        a.reset([&mine]);
        assert_eq!(a.conn_side(&m("/ip4/82.1.2.4/tcp/2")), Some(Side::Local));
    }
}
