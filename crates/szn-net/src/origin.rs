//! What a peer's requests and provider records count against (SPEC §8 "Record store", §9 "Upload slots"): its
//! address, with IPv4 addresses exact and an IPv6 /64 as one address. A peer reached only through a relay counts as
//! the relay's address: its own address is not known, and every peer behind one relay shares that relay's limits.

use std::collections::HashMap;
use std::net::IpAddr;
use std::sync::Mutex;

use libp2p::multiaddr::Protocol;
use libp2p::{Multiaddr, PeerId};

/// An address as the per-address limits count it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum AddrKey {
    /// An IPv4 address (IPv4-mapped IPv6 addresses included).
    V4([u8; 4]),
    /// The /64 of an IPv6 address.
    V6([u8; 8]),
    /// A relay whose address is not known (no direct connection to it, no IP in the circuit address): counted by its
    /// peer ID.
    Peer(PeerId),
}

impl AddrKey {
    /// The key of an IP address.
    pub fn of_ip(ip: IpAddr) -> Self {
        match ip.to_canonical() {
            IpAddr::V4(v4) => Self::V4(v4.octets()),
            IpAddr::V6(v6) => Self::V6(v6.octets()[..8].try_into().expect("8 bytes")),
        }
    }

    /// Bytes for the record store: 4 for IPv4, 8 for a /64, a peer ID's bytes (longer) for [`AddrKey::Peer`].
    pub fn to_bytes(&self) -> Vec<u8> {
        match self {
            Self::V4(b) => b.to_vec(),
            Self::V6(b) => b.to_vec(),
            Self::Peer(p) => p.to_bytes(),
        }
    }

    /// This machine: `127.0.0.0/8`, or `::/64`, which holds `::1` (nothing else in it can be dialled).
    pub fn is_loopback(&self) -> bool {
        match self {
            Self::V4(b) => b[0] == 127,
            Self::V6(b) => *b == [0; 8],
            Self::Peer(_) => false,
        }
    }
}

/// The first IP address of an address: for a relay circuit, the relay's.
pub fn first_ip(a: &Multiaddr) -> Option<IpAddr> {
    a.iter().find_map(|p| match p {
        Protocol::Ip4(ip) => Some(IpAddr::V4(ip)),
        Protocol::Ip6(ip) => Some(IpAddr::V6(ip)),
        _ => None,
    })
}

/// Where a connected peer is: the remote address of its connection (a direct one first; for a relayed one, the
/// circuit address through the relay) and the address key it counts against.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Origin {
    /// The connection's address; on the listening end of a circuit, the circuit address this node listens on.
    pub via: Multiaddr,
    /// What the peer counts against.
    pub key: AddrKey,
}

/// The origin of every connected peer, kept by the swarm task and read by the responder and the downloads.
#[derive(Default)]
pub struct Origins {
    map: Mutex<HashMap<PeerId, Origin>>,
}

impl Origins {
    /// Where `peer` is; `None` when it is not connected.
    pub fn get(&self, peer: &PeerId) -> Option<Origin> {
        self.map.lock().unwrap().get(peer).cloned()
    }

    /// Sets or clears where `peer` is.
    pub fn set(&self, peer: PeerId, o: Option<Origin>) {
        let mut m = self.map.lock().unwrap();
        match o {
            Some(o) => {
                m.insert(peer, o);
            }
            None => {
                m.remove(&peer);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys() {
        let k = |s: &str| AddrKey::of_ip(s.parse().unwrap());
        assert_eq!(k("198.51.100.7"), AddrKey::V4([198, 51, 100, 7]));
        assert_ne!(k("198.51.100.7"), k("198.51.100.8"));
        assert_eq!(k("2001:db8:1:2::1"), k("2001:db8:1:2:ffff::9"));
        assert_ne!(k("2001:db8:1:2::1"), k("2001:db8:1:3::1"));
        assert_eq!(k("::ffff:198.51.100.7"), k("198.51.100.7"));
        assert!(k("127.0.0.2").is_loopback() && k("::1").is_loopback());
        assert!(!k("192.168.1.2").is_loopback() && !k("2001:db8::1").is_loopback());
        assert_eq!(k("2001:db8:1:2::1").to_bytes().len(), 8);
        let relayed: Multiaddr =
            format!("/ip4/198.51.100.9/tcp/1/p2p/{}/p2p-circuit", PeerId::random()).parse().unwrap();
        assert_eq!(first_ip(&relayed), Some("198.51.100.9".parse().unwrap()));
    }
}
