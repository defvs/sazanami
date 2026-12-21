//! Reachability over real networks (SPEC §8, "Reachability"): which addresses peers report are worth keeping, what
//! kind of path a connection is, and what the node knows about its own reachability.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

use libp2p::Multiaddr;
use libp2p::multiaddr::Protocol;
use serde::Serialize;

use crate::serve::ip_of;

/// Where an address leads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scope {
    /// Through a relay (`/p2p-circuit`).
    Relayed,
    /// A DNS name.
    Dns,
    /// A public IP address.
    Global,
    /// A private network: RFC 1918, shared (CGNAT) and unique local IPv6 addresses.
    Lan,
    /// This machine.
    Loopback,
    /// Nothing another machine can dial: unspecified, link-local (no zone), multicast, documentation, reserved.
    Unusable,
}

/// The scope of an address.
pub fn scope(a: &Multiaddr) -> Scope {
    if a.iter().any(|p| matches!(p, Protocol::P2pCircuit)) {
        return Scope::Relayed;
    }
    match a.iter().next() {
        Some(Protocol::Ip4(ip)) => ip4_scope(ip),
        Some(Protocol::Ip6(ip)) => match ip.to_ipv4_mapped() {
            Some(v4) => ip4_scope(v4),
            None => ip6_scope(ip),
        },
        Some(Protocol::Dns(_) | Protocol::Dns4(_) | Protocol::Dns6(_) | Protocol::Dnsaddr(_)) => Scope::Dns,
        _ => Scope::Unusable,
    }
}

/// The scope of an IP address.
pub fn ip_scope(ip: IpAddr) -> Scope {
    match ip {
        IpAddr::V4(v4) => ip4_scope(v4),
        IpAddr::V6(v6) => v6.to_ipv4_mapped().map_or_else(|| ip6_scope(v6), ip4_scope),
    }
}

fn ip4_scope(ip: Ipv4Addr) -> Scope {
    let o = ip.octets();
    if ip.is_loopback() {
        Scope::Loopback
    } else if ip.is_private() || (o[0] == 100 && (o[1] & 0xc0) == 0x40) {
        Scope::Lan
    } else if ip.is_unspecified()
        || o[0] == 0
        || ip.is_link_local()
        || ip.is_multicast()
        || ip.is_broadcast()
        || ip.is_documentation()
        || (o[0] == 192 && o[1] == 0 && o[2] == 0)
        || (o[0] == 198 && (o[1] & 0xfe) == 18)
        || o[0] >= 240
    {
        Scope::Unusable
    } else {
        Scope::Global
    }
}

fn ip6_scope(ip: Ipv6Addr) -> Scope {
    let s = ip.segments();
    if ip.is_loopback() {
        Scope::Loopback
    } else if (s[0] & 0xfe00) == 0xfc00 {
        Scope::Lan
    } else if (s[0] & 0xe000) == 0x2000 && !(s[0] == 0x2001 && s[1] == 0x0db8) {
        // Global unicast (2000::/3), documentation excepted.
        Scope::Global
    } else {
        Scope::Unusable
    }
}

/// Whether an address a peer reported about itself (identify, a provider record) is kept, given the remote address
/// of the connection it came over (`None`: not known). Public addresses, names and relay circuits are always kept;
/// loopback addresses only from a peer on this machine, private ones only from a peer on a private network (the
/// same LAN, or the same machine), so that a node on the internet never dials, stores or passes on its peers'
/// LAN addresses.
pub fn keep_reported(addr: &Multiaddr, via: Option<&Multiaddr>) -> bool {
    let via = via.map(scope);
    match scope(addr) {
        Scope::Global | Scope::Dns | Scope::Relayed => true,
        Scope::Loopback => via == Some(Scope::Loopback),
        Scope::Lan => matches!(via, Some(Scope::Lan | Scope::Loopback)),
        Scope::Unusable => false,
    }
}

/// Whether a node assumed reachable claims one of its listen addresses as an external address: not a relay circuit,
/// and a loopback address only on a node whose settings name a loopback listen address (`on_loopback`,
/// [`listens_on_loopback`]: a node for this machine, such as the local test nodes). A listener on every interface
/// (`0.0.0.0`, `::`) gets the loopback addresses too, and a peer elsewhere that dials one reaches itself.
pub fn claims_listen(addr: &Multiaddr, on_loopback: bool) -> bool {
    match scope(addr) {
        Scope::Relayed => false,
        Scope::Loopback => on_loopback,
        _ => true,
    }
}

/// Whether listen settings name a loopback address.
pub fn listens_on_loopback(listen: &[Multiaddr]) -> bool {
    listen.iter().any(|a| scope(a) == Scope::Loopback)
}

/// Whether an address goes into the Kademlia routing table: a direct address [`keep_reported`] keeps. Peers
/// reachable only through a relay are left out of the routing table (Kademlia traffic does not go through relays).
pub fn kad_worthy(addr: &Multiaddr, via: Option<&Multiaddr>) -> bool {
    scope(addr) != Scope::Relayed && keep_reported(addr, via)
}

/// Whether an address of another peer passed on in a `Have` answer (SPEC §9) is kept, given the remote address of
/// the connection to the peer that answered. Stricter than [`keep_reported`]: public addresses and names, and relay
/// circuits through a relay at one, are kept; loopback ones (and circuits through a relay on loopback) only from a
/// peer connected directly over loopback (this machine); private network addresses never (peers on one LAN find each
/// other through mDNS).
pub fn keep_from_have(addr: &Multiaddr, via: Option<&Multiaddr>) -> bool {
    let relay_part = |a: &Multiaddr| a.iter().take_while(|p| !matches!(p, Protocol::P2pCircuit)).collect::<Multiaddr>();
    let s = match scope(addr) {
        Scope::Relayed => scope(&relay_part(addr)),
        s => s,
    };
    match s {
        Scope::Global | Scope::Dns => true,
        Scope::Loopback => via.is_some_and(|v| scope(v) == Scope::Loopback),
        Scope::Relayed | Scope::Lan | Scope::Unusable => false,
    }
}

/// The kind of path a connection takes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PathKind {
    /// A direct connection, dialled or accepted.
    Direct,
    /// Through a relay.
    Relayed,
    /// A direct connection made by hole punching (DCUtR) from a relayed one.
    HolePunched,
}

impl PathKind {
    /// Every kind, in a fixed order.
    pub const ALL: [PathKind; 3] = [PathKind::Direct, PathKind::Relayed, PathKind::HolePunched];

    /// The kind's name.
    pub fn name(self) -> &'static str {
        match self {
            Self::Direct => "direct",
            Self::Relayed => "relayed",
            Self::HolePunched => "hole_punched",
        }
    }
}

/// How long after a hole punch with a peer, or the close of a relayed connection to it, a direct connection to its
/// public address still counts as hole punched.
pub const PUNCH_TWIN_SECS: u64 = 10;

/// The kind of path of a new connection. `relayed`: it goes through a relay; `punched`: hole punching made it;
/// `through_hole`: a relayed or hole-punched connection to the peer is open; `hole_lately`: a hole punch with the
/// peer succeeded, or a relayed connection to it closed, in the last [`PUNCH_TWIN_SECS`]. A peer reached through a
/// relay cannot be dialled from the internet, so a direct connection to its public address that comes then went
/// through the hole: both ends dial at once, and both dials may succeed (the other end's comes in as a second
/// connection, or goes out to an address the hole lets through), and the end whose dial won may close the relayed
/// connection before this end hears of the hole punch. LAN connections stay direct.
pub fn path_kind(relayed: bool, remote: &Multiaddr, punched: bool, through_hole: bool, hole_lately: bool) -> PathKind {
    if relayed {
        PathKind::Relayed
    } else if punched || ((through_hole || hole_lately) && scope(remote) == Scope::Global) {
        PathKind::HolePunched
    } else {
        PathKind::Direct
    }
}

/// What the node knows about its reachability from the internet.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Reachability {
    /// A public address of the node is confirmed (by AutoNAT, a UPnP mapping, or the `p2p_external` setting).
    Public,
    /// AutoNAT tested a public address of the node and peers could not reach it, and none is confirmed.
    Private,
    /// Not known yet: no public address tested or confirmed.
    Unknown,
}

/// The node's verdict from its confirmed external addresses and the public addresses AutoNAT found unreachable.
pub fn reachability<'a>(confirmed: impl IntoIterator<Item = &'a Multiaddr>, public_failures: usize) -> Reachability {
    if confirmed.into_iter().any(|a| matches!(scope(a), Scope::Global | Scope::Dns)) {
        Reachability::Public
    } else if public_failures > 0 {
        Reachability::Private
    } else {
        Reachability::Unknown
    }
}

/// Whether peers on IPv4 reach the node without a relay: a public IPv4 address or a DNS name of it is confirmed.
/// Nearly every peer has IPv4, not every one IPv6: a node public on IPv6 only (its IPv4 behind a router with no open
/// port) still listens through relays, so that peers on IPv4 only can reach it and hole punch.
pub fn public_on_ipv4<'a>(confirmed: impl IntoIterator<Item = &'a Multiaddr>) -> bool {
    confirmed.into_iter().any(|a| match a.iter().next() {
        Some(Protocol::Ip4(_)) => scope(a) == Scope::Global,
        Some(Protocol::Ip6(ip)) => ip.to_ipv4_mapped().is_some() && scope(a) == Scope::Global,
        Some(Protocol::Dns(_) | Protocol::Dns4(_) | Protocol::Dnsaddr(_)) => true,
        _ => false,
    })
}

/// Whether the node is reachable directly on some network (a confirmed external address that is not a relay
/// circuit, on a LAN or the internet): it then serves the DHT.
pub fn directly_reachable<'a>(confirmed: impl IntoIterator<Item = &'a Multiaddr>) -> bool {
    confirmed.into_iter().any(|a| matches!(scope(a), Scope::Global | Scope::Dns | Scope::Lan | Scope::Loopback))
}

/// The address of a relay that this node's circuit addresses are made of (`<it>/p2p-circuit/p2p/<this node>`), given
/// the direct connection to it (`conn`, dialled by this node or not) and the addresses it reported. A public one, so
/// that peers outside the relay's network can use them: the connection's when this node dialled a public address,
/// else a public one the relay reported on the connection's IP, else one on IPv4, else any. For a relay with no
/// public address (on the LAN): the connection's when dialled, else one it reported on the connection's IP.
pub fn relay_address(conn: &Multiaddr, dialer: bool, reported: &[Multiaddr]) -> Option<Multiaddr> {
    let public = |a: &Multiaddr| matches!(scope(a), Scope::Global | Scope::Dns);
    if dialer && public(conn) {
        return Some(conn.clone());
    }
    let ip = ip_of(conn);
    let same_ip = |a: &&Multiaddr| ip.is_some() && ip_of(a) == ip;
    let ip4 = |a: &&Multiaddr| matches!(a.iter().next(), Some(Protocol::Ip4(_)));
    let direct = || reported.iter().filter(|a| scope(a) != Scope::Relayed);
    let public_ones = || direct().filter(|a| public(a));
    public_ones()
        .find(same_ip)
        .or_else(|| public_ones().find(ip4))
        .or_else(|| public_ones().next())
        .cloned()
        .or_else(|| dialer.then(|| conn.clone()))
        .or_else(|| direct().find(same_ip).cloned())
}

/// The peer ID of the relay of a circuit address (`…/p2p/<relay>/p2p-circuit…`).
pub fn relay_of(a: &Multiaddr) -> Option<libp2p::PeerId> {
    let mut last = None;
    for p in a.iter() {
        match p {
            Protocol::P2p(id) => last = Some(id),
            Protocol::P2pCircuit => return last,
            _ => {}
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn m(s: &str) -> Multiaddr {
        s.parse().unwrap()
    }

    #[test]
    fn relay_address_is_public_when_one_is_known() {
        let lan = m("/ip4/192.168.1.3/tcp/41000");
        let v4 = m("/ip4/82.1.2.3/tcp/41000");
        let v4q = m("/ip4/82.1.2.3/udp/41000/quic-v1");
        let v6 = m("/ip6/2a01:e0a::1/tcp/41000");
        let circuit = m(&format!("/ip4/82.9.9.9/tcp/1/p2p/{}/p2p-circuit", libp2p::PeerId::random()));
        // Dialled at a public address: that one.
        assert_eq!(relay_address(&v4q, true, &[lan.clone(), v4.clone()]), Some(v4q.clone()));
        // Dialled on the LAN (a relay on this node's network): a public one it reported, IPv4 first.
        let reported = [circuit.clone(), lan.clone(), v6.clone(), v4.clone()];
        assert_eq!(relay_address(&lan, true, &reported), Some(v4.clone()));
        assert_eq!(relay_address(&lan, true, &[lan.clone(), v6.clone()]), Some(v6.clone()));
        // Accepted from a public address: one it reported on that IP.
        let from = m("/ip4/82.1.2.3/tcp/52000");
        assert_eq!(relay_address(&from, false, &[v6.clone(), v4.clone()]), Some(v4.clone()));
        // No public address: the LAN one, dialled or reported on the connection's IP; never a circuit.
        assert_eq!(relay_address(&lan, true, std::slice::from_ref(&circuit)), Some(lan.clone()));
        let in_lan = m("/ip4/192.168.1.3/tcp/52000");
        assert_eq!(relay_address(&in_lan, false, &[circuit.clone(), lan.clone()]), Some(lan.clone()));
        assert_eq!(relay_address(&in_lan, false, &[circuit]), None);
    }

    #[test]
    fn scopes() {
        for (a, s) in [
            ("/ip4/82.1.2.3/tcp/1", Scope::Global),
            ("/ip4/192.168.1.4/udp/1/quic-v1", Scope::Lan),
            ("/ip4/10.0.0.1/tcp/1", Scope::Lan),
            ("/ip4/172.17.0.1/tcp/1", Scope::Lan),
            ("/ip4/100.64.0.9/tcp/1", Scope::Lan),
            ("/ip4/127.0.0.1/tcp/1", Scope::Loopback),
            ("/ip4/0.0.0.0/tcp/1", Scope::Unusable),
            ("/ip4/169.254.1.1/tcp/1", Scope::Unusable),
            ("/ip4/203.0.113.5/tcp/1", Scope::Unusable),
            ("/ip6/2a01:e0a::1/tcp/1", Scope::Global),
            ("/ip6/2001:db8::1/tcp/1", Scope::Unusable),
            ("/ip6/fd00::1/tcp/1", Scope::Lan),
            ("/ip6/fe80::1/tcp/1", Scope::Unusable),
            ("/ip6/::1/tcp/1", Scope::Loopback),
            ("/ip6/::ffff:192.168.0.1/tcp/1", Scope::Lan),
            ("/dns4/example.org/tcp/1", Scope::Dns),
            (
                "/ip4/82.1.2.3/tcp/1/p2p/12D3KooWGzBVTm2QLzEJmvxKSVYKxhSuBtrnNpbcHPPuwSFaAopn/p2p-circuit",
                Scope::Relayed,
            ),
        ] {
            assert_eq!(scope(&m(a)), s, "{a}");
        }
    }

    /// Many-node hunt NODES-3: a node assumed reachable that listens on every interface does not claim the loopback
    /// addresses its listeners get (a peer elsewhere dialling one reaches itself); one that listens on loopback by its
    /// settings (the local tests) does.
    #[test]
    fn listen_addresses_claimed() {
        let any = [m("/ip4/0.0.0.0/udp/4001/quic-v1"), m("/ip6/::/tcp/4001")];
        assert!(!listens_on_loopback(&any));
        assert!(listens_on_loopback(&[m("/ip4/127.0.0.1/tcp/0")]));
        assert!(listens_on_loopback(&[m("/ip6/::1/udp/0/quic-v1")]));
        let circuit = m("/ip4/82.1.2.3/tcp/1/p2p/12D3KooWGzBVTm2QLzEJmvxKSVYKxhSuBtrnNpbcHPPuwSFaAopn/p2p-circuit");
        for on_loopback in [false, true] {
            assert!(claims_listen(&m("/ip4/10.231.0.15/udp/4001/quic-v1"), on_loopback));
            assert!(claims_listen(&m("/ip4/82.1.2.3/tcp/4001"), on_loopback));
            assert!(!claims_listen(&circuit, on_loopback));
            assert_eq!(claims_listen(&m("/ip4/127.0.0.1/udp/4001/quic-v1"), on_loopback), on_loopback);
            assert_eq!(claims_listen(&m("/ip6/::1/tcp/4001"), on_loopback), on_loopback);
        }
    }

    #[test]
    fn reported_addresses() {
        let wan = m("/ip4/82.1.2.3/udp/4001/quic-v1");
        let lan = m("/ip4/192.168.1.4/tcp/4001");
        let lo = m("/ip4/127.0.0.1/tcp/4001");
        let circuit = m("/ip4/82.1.2.3/tcp/1/p2p/12D3KooWGzBVTm2QLzEJmvxKSVYKxhSuBtrnNpbcHPPuwSFaAopn/p2p-circuit");
        // From a peer on the internet: only its public addresses and circuits.
        assert!(keep_reported(&wan, Some(&wan)));
        assert!(!keep_reported(&lan, Some(&wan)));
        assert!(!keep_reported(&lo, Some(&wan)));
        assert!(keep_reported(&circuit, Some(&wan)));
        assert!(!kad_worthy(&circuit, Some(&wan)));
        // Over a relay: the same.
        assert!(!keep_reported(&lan, Some(&circuit)));
        // From the LAN: private addresses too, not loopback.
        assert!(keep_reported(&lan, Some(&lan)));
        assert!(!keep_reported(&lo, Some(&lan)));
        // From this machine: everything usable.
        assert!(keep_reported(&lo, Some(&lo)) && keep_reported(&lan, Some(&lo)) && kad_worthy(&lo, Some(&lo)));
        assert!(!keep_reported(&m("/ip6/fe80::1/tcp/1"), Some(&lan)));
        assert!(!keep_reported(&lan, None) && keep_reported(&wan, None));
        // Addresses passed on in `Have` answers: never a private one, loopback only from this machine.
        assert!(keep_from_have(&wan, Some(&wan)) && keep_from_have(&wan, None));
        assert!(!keep_from_have(&lan, Some(&lan)) && !keep_from_have(&lan, Some(&lo)));
        assert!(keep_from_have(&lo, Some(&lo)) && !keep_from_have(&lo, Some(&wan)) && !keep_from_have(&lo, None));
        assert!(keep_from_have(&circuit, Some(&wan)));
        assert!(!keep_from_have(
            &m(&format!("/ip4/192.168.1.2/tcp/1/p2p/{}/p2p-circuit", libp2p::PeerId::random())),
            Some(&wan)
        ));
        assert!(!keep_from_have(&m("/ip6/fe80::1/tcp/1"), Some(&lo)));
    }

    #[test]
    fn verdicts() {
        let wan = m("/ip4/82.1.2.3/tcp/1");
        let lan = m("/ip4/192.168.1.4/tcp/1");
        let circuit = m("/ip4/82.1.2.3/tcp/1/p2p/12D3KooWGzBVTm2QLzEJmvxKSVYKxhSuBtrnNpbcHPPuwSFaAopn/p2p-circuit");
        assert_eq!(reachability([&wan], 3), Reachability::Public);
        assert_eq!(reachability([&lan, &circuit], 1), Reachability::Private);
        assert_eq!(reachability([&lan], 0), Reachability::Unknown);
        let v6 = m("/ip6/2a01:e0a::1/tcp/1");
        assert_eq!(reachability([&v6, &lan], 0), Reachability::Public);
        assert!(!public_on_ipv4([&v6, &lan, &circuit]), "public on IPv6 only");
        assert!(public_on_ipv4([&v6, &wan]));
        assert!(public_on_ipv4([&m("/ip6/::ffff:82.1.2.3/tcp/1")]));
        assert!(public_on_ipv4([&m("/dns/node.example.org/tcp/1")]));
        assert!(!public_on_ipv4([&m("/dns6/node.example.org/tcp/1")]));
        assert!(directly_reachable([&circuit, &lan]));
        assert!(!directly_reachable([&circuit]));
        assert_eq!(relay_of(&circuit).unwrap().to_string(), "12D3KooWGzBVTm2QLzEJmvxKSVYKxhSuBtrnNpbcHPPuwSFaAopn");
        assert_eq!(relay_of(&wan), None);
    }

    #[test]
    fn path_kinds() {
        let wan = m("/ip4/82.1.2.3/udp/4001/quic-v1");
        let lan = m("/ip4/192.168.1.4/udp/4001/quic-v1");
        assert_eq!(path_kind(true, &wan, false, true, true), PathKind::Relayed);
        assert_eq!(path_kind(false, &wan, true, false, false), PathKind::HolePunched);
        // The other end's dial of a hole punch, before or after this end's, or after the relayed connection closed.
        assert_eq!(path_kind(false, &wan, false, true, false), PathKind::HolePunched);
        assert_eq!(path_kind(false, &wan, false, false, true), PathKind::HolePunched);
        assert_eq!(path_kind(false, &wan, false, false, false), PathKind::Direct);
        // A peer found on the LAN while a relayed connection is open.
        assert_eq!(path_kind(false, &lan, false, true, true), PathKind::Direct);
    }
}
