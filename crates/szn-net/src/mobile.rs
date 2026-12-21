//! Networking on a phone (docs/android/platform.md, "Phone networking"): the timers of a phone, which let the radio
//! sleep between batches of work, and the switches an app flips while the node runs when the network changes:
//!
//! - serving: answer `Have`, `/szn/audio/1` and `/szn/blob/1`, announce, and listen through relays (off on mobile
//!   data unless the user allows it);
//! - downloads held: a running download asks nothing of peers and says why ([`crate::Waiting::Metered`]);
//! - local network: mDNS, UPnP and dials to LAN addresses (off without the local network permission, on mobile data
//!   and with no network).
//!
//! A desktop node keeps every switch on and the libraries' timers.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::task::{Context, Poll};
use std::time::{Duration, Instant};

use libp2p::Multiaddr;
use libp2p::PeerId;
use libp2p::core::transport::{DialOpts, ListenerId, PortUse, TransportError, TransportEvent};
use libp2p::core::{Endpoint, Multiaddr as CoreAddr, Transport};
use libp2p::multiaddr::Protocol;
use libp2p::swarm::behaviour::{ExpiredListenAddr, NewListenAddr};
use libp2p::swarm::{
    ConnectionDenied, ConnectionId, FromSwarm, NetworkBehaviour, THandler, THandlerInEvent, THandlerOutEvent, ToSwarm,
    dummy,
};

/// The timers of the libraries the swarm runs. Every keep-alive or probe wakes the radio, which then stays in high
/// power for seconds; a phone batches its work.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Timers {
    /// QUIC keep-alive: sent after this long without packets.
    pub quic_keep_alive: Duration,
    /// QUIC idle timeout: a connection without packets this long closes (the lower of the two ends' counts).
    pub quic_idle: Duration,
    /// Ping on every connection.
    pub ping: Duration,
    /// Identify on every connection (and pushed at once when the listen addresses change, on a phone).
    pub identify: Duration,
    /// Push identify to every connected peer when the listen addresses change.
    pub identify_push: bool,
    /// Kademlia bootstrap (a phone also runs one after a network change).
    pub kad_bootstrap: Duration,
    /// AutoNAT v2: how often a candidate address is tested.
    pub autonat_probe: Duration,
}

impl Timers {
    /// The libraries' defaults.
    pub fn desktop() -> Self {
        Self {
            quic_keep_alive: Duration::from_secs(5),
            quic_idle: Duration::from_secs(10),
            ping: Duration::from_secs(15),
            identify: Duration::from_secs(5 * 60),
            identify_push: false,
            kad_bootstrap: Duration::from_secs(5 * 60),
            autonat_probe: Duration::from_secs(5),
        }
    }

    /// A phone: QUIC keep-alive 25 s and idle timeout 60 s (under the 65 s median a mobile network keeps a UDP
    /// mapping), ping every 2 min, identify every 30 min (pushed on change), Kademlia bootstrap every 30 min (and on
    /// a network change), an AutoNAT probe a minute.
    pub fn phone() -> Self {
        Self {
            quic_keep_alive: Duration::from_secs(25),
            quic_idle: Duration::from_secs(60),
            ping: Duration::from_secs(120),
            identify: Duration::from_secs(30 * 60),
            identify_push: true,
            kad_bootstrap: Duration::from_secs(30 * 60),
            autonat_probe: Duration::from_secs(60),
        }
    }
}

impl Default for Timers {
    fn default() -> Self {
        Self::desktop()
    }
}

/// What the switches are set to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SwitchState {
    /// Serve pieces and files, announce, and listen through relays.
    pub serving: bool,
    /// Running downloads ask nothing of peers.
    pub hold_downloads: bool,
    /// mDNS, UPnP and dials to LAN addresses (each of mDNS and UPnP only when its setting is on).
    pub lan: bool,
}

impl Default for SwitchState {
    /// Everything on, nothing held: a desktop node.
    fn default() -> Self {
        Self { serving: true, hold_downloads: false, lan: true }
    }
}

/// The switches, shared by the swarm task, the responder, the downloads and the LAN gate of the transports.
#[derive(Debug)]
pub(crate) struct Switches {
    serving: AtomicBool,
    hold_downloads: AtomicBool,
    lan: Arc<AtomicBool>,
}

impl Switches {
    pub(crate) fn new(s: SwitchState) -> Self {
        Self {
            serving: AtomicBool::new(s.serving),
            hold_downloads: AtomicBool::new(s.hold_downloads),
            lan: Arc::new(AtomicBool::new(s.lan)),
        }
    }

    pub(crate) fn get(&self) -> SwitchState {
        SwitchState {
            serving: self.serving(),
            hold_downloads: self.downloads_held(),
            lan: self.lan.load(Ordering::Relaxed),
        }
    }

    /// Sets them; returns the state before.
    pub(crate) fn set(&self, s: SwitchState) -> SwitchState {
        SwitchState {
            serving: self.serving.swap(s.serving, Ordering::Relaxed),
            hold_downloads: self.hold_downloads.swap(s.hold_downloads, Ordering::Relaxed),
            lan: self.lan.swap(s.lan, Ordering::Relaxed),
        }
    }

    pub(crate) fn serving(&self) -> bool {
        self.serving.load(Ordering::Relaxed)
    }

    pub(crate) fn downloads_held(&self) -> bool {
        self.hold_downloads.load(Ordering::Relaxed)
    }

    /// The flag the LAN gates read.
    pub(crate) fn lan_flag(&self) -> Arc<AtomicBool> {
        self.lan.clone()
    }
}

/// Whether an address is on a local network the way Android's local network protection counts it, as far as the
/// address alone tells: private IPv4, link-local, IPv6 unique-local and link-local, `.local` names. Not 100.64/10:
/// carrier NAT and VPNs such as Tailscale, which are not local networks.
pub fn is_lan_addr(a: &Multiaddr) -> bool {
    match a.iter().next() {
        Some(Protocol::Ip4(ip)) => ip.is_private() || ip.is_link_local(),
        Some(Protocol::Ip6(ip)) => {
            let s = ip.segments();
            match ip.to_ipv4_mapped() {
                Some(v4) => v4.is_private() || v4.is_link_local(),
                None => (s[0] & 0xfe00) == 0xfc00 || (s[0] & 0xffc0) == 0xfe80,
            }
        }
        Some(Protocol::Dns(n) | Protocol::Dns4(n) | Protocol::Dns6(n) | Protocol::Dnsaddr(n)) => {
            let n = n.trim_end_matches('.');
            n.len() > 6 && n[n.len() - 6..].eq_ignore_ascii_case(".local")
        }
        _ => false,
    }
}

/// A transport that refuses dials to LAN addresses ([`is_lan_addr`]) while the local network is off: no dial waits
/// for a timeout on a network the system blocks or that is not there.
pub(crate) struct LanGate<T> {
    inner: T,
    lan: Arc<AtomicBool>,
}

impl<T> LanGate<T> {
    pub(crate) fn new(inner: T, lan: Arc<AtomicBool>) -> Self {
        Self { inner, lan }
    }
}

impl<T: Transport + Unpin> Transport for LanGate<T> {
    type Output = T::Output;
    type Error = T::Error;
    type ListenerUpgrade = T::ListenerUpgrade;
    type Dial = T::Dial;

    fn listen_on(&mut self, id: ListenerId, addr: Multiaddr) -> Result<(), TransportError<Self::Error>> {
        self.inner.listen_on(id, addr)
    }

    fn remove_listener(&mut self, id: ListenerId) -> bool {
        self.inner.remove_listener(id)
    }

    fn dial(&mut self, addr: Multiaddr, opts: DialOpts) -> Result<Self::Dial, TransportError<Self::Error>> {
        if !self.lan.load(Ordering::Relaxed) && is_lan_addr(&addr) {
            tracing::trace!(%addr, "local network off: not dialling");
            return Err(TransportError::MultiaddrNotSupported(addr));
        }
        self.inner.dial(addr, opts)
    }

    fn poll(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<TransportEvent<Self::ListenerUpgrade, Self::Error>> {
        std::pin::Pin::new(&mut self.inner).poll(cx)
    }
}

/// How long a behaviour switched off keeps running so that it can clean up (UPnP removes its mappings).
const DRAIN: Duration = Duration::from_secs(10);

type Make<B> = Box<dyn Fn() -> std::io::Result<B> + Send>;

/// mDNS, on a runtime of its own ([`OwnRuntime`]).
pub(crate) type Mdns = OwnRuntime<libp2p::mdns::tokio::Behaviour>;

/// Builds mDNS for the node `peer`.
pub(crate) fn mdns(peer: PeerId) -> Make<Mdns> {
    Box::new(move || OwnRuntime::new("szn-mdns", || libp2p::mdns::tokio::Behaviour::new(Default::default(), peer)))
}

/// A behaviour whose tasks run on a runtime of its own, of one thread, shut down when the behaviour is dropped.
/// libp2p-mdns spawns one task per interface (its sockets, its queries, its answers with the node's addresses) and
/// aborts it only when the interface goes down: dropped on its own, mDNS switched off would keep running, one more
/// set of tasks per restart (docs/android/platform.md: mDNS stops with the local network switch).
pub(crate) struct OwnRuntime<B> {
    /// `None` only while dropped.
    inner: Option<B>,
    rt: Option<tokio::runtime::Runtime>,
}

impl<B> OwnRuntime<B> {
    /// Builds the behaviour with `make`, on a new runtime whose thread is named `name`.
    pub(crate) fn new(name: &str, make: impl FnOnce() -> std::io::Result<B>) -> std::io::Result<Self> {
        let rt =
            tokio::runtime::Builder::new_multi_thread().worker_threads(1).thread_name(name).enable_all().build()?;
        let made = {
            let _in = rt.enter();
            make()
        };
        match made {
            Ok(b) => Ok(Self { inner: Some(b), rt: Some(rt) }),
            Err(e) => {
                // Dropping a runtime waits for its threads, which a task of another runtime may not do.
                rt.shutdown_background();
                Err(e)
            }
        }
    }

    /// Runs `f` on the behaviour, in its runtime: what it spawns runs there.
    fn with<R>(&mut self, f: impl FnOnce(&mut B) -> R) -> R {
        let _in = self.rt.as_ref().expect("until dropped").enter();
        f(self.inner.as_mut().expect("until dropped"))
    }
}

impl<B> Drop for OwnRuntime<B> {
    fn drop(&mut self) {
        if let Some(rt) = self.rt.take() {
            {
                let _in = rt.enter();
                drop(self.inner.take());
            }
            // Its tasks are dropped (their sockets closed) as the thread stops.
            rt.shutdown_background();
        }
    }
}

impl<B: NetworkBehaviour> NetworkBehaviour for OwnRuntime<B> {
    type ConnectionHandler = B::ConnectionHandler;
    type ToSwarm = B::ToSwarm;

    fn handle_pending_inbound_connection(
        &mut self,
        id: ConnectionId,
        local: &CoreAddr,
        remote: &CoreAddr,
    ) -> Result<(), ConnectionDenied> {
        self.with(|b| b.handle_pending_inbound_connection(id, local, remote))
    }

    fn handle_established_inbound_connection(
        &mut self,
        id: ConnectionId,
        peer: PeerId,
        local: &CoreAddr,
        remote: &CoreAddr,
    ) -> Result<THandler<Self>, ConnectionDenied> {
        self.with(|b| b.handle_established_inbound_connection(id, peer, local, remote))
    }

    fn handle_pending_outbound_connection(
        &mut self,
        id: ConnectionId,
        peer: Option<PeerId>,
        addrs: &[CoreAddr],
        role: Endpoint,
    ) -> Result<Vec<CoreAddr>, ConnectionDenied> {
        self.with(|b| b.handle_pending_outbound_connection(id, peer, addrs, role))
    }

    fn handle_established_outbound_connection(
        &mut self,
        id: ConnectionId,
        peer: PeerId,
        addr: &CoreAddr,
        role: Endpoint,
        port_use: PortUse,
    ) -> Result<THandler<Self>, ConnectionDenied> {
        self.with(|b| b.handle_established_outbound_connection(id, peer, addr, role, port_use))
    }

    fn on_swarm_event(&mut self, e: FromSwarm) {
        self.with(|b| b.on_swarm_event(e))
    }

    fn on_connection_handler_event(&mut self, peer: PeerId, id: ConnectionId, e: THandlerOutEvent<Self>) {
        self.with(|b| b.on_connection_handler_event(peer, id, e))
    }

    fn poll(&mut self, cx: &mut Context<'_>) -> Poll<ToSwarm<Self::ToSwarm, THandlerInEvent<Self>>> {
        self.with(|b| b.poll(cx))
    }
}

/// A behaviour without connection handlers (mDNS, UPnP) that can be switched on and off while the swarm runs, unlike
/// libp2p's `Toggle`, which is fixed when the swarm is built. Switched on, it is built anew and told the listen
/// addresses; switched off, it is told they expired and dropped [`DRAIN`] later, unless it is not to drain.
pub(crate) struct Switchable<B> {
    /// Builds the behaviour; `None` when its setting is off (never switched on).
    make: Option<Make<B>>,
    inner: Option<B>,
    drain: bool,
    draining: Option<(B, Instant)>,
    listen: Vec<(ListenerId, Multiaddr)>,
}

impl<B> Switchable<B>
where
    B: NetworkBehaviour<ConnectionHandler = dummy::ConnectionHandler>,
{
    /// `make` is `None` when the behaviour's setting is off; `drain` keeps a behaviour switched off running a little.
    pub(crate) fn new(make: Option<Make<B>>, on: bool, drain: bool) -> Self {
        let mut s = Self { make, inner: None, drain, draining: None, listen: Vec::new() };
        s.set(on);
        s
    }

    /// Whether it runs.
    pub(crate) fn is_on(&self) -> bool {
        self.inner.is_some()
    }

    /// Switches it on or off (on only when its setting is). Returns whether it runs.
    pub(crate) fn set(&mut self, on: bool) -> bool {
        match (on, self.inner.is_some()) {
            (true, false) => {
                let Some(make) = &self.make else { return false };
                match make() {
                    Ok(mut b) => {
                        for (id, addr) in &self.listen {
                            b.on_swarm_event(FromSwarm::NewListenAddr(NewListenAddr { listener_id: *id, addr }));
                        }
                        self.inner = Some(b);
                    }
                    Err(e) => tracing::warn!("could not start: {e}"),
                }
            }
            (false, true) => {
                let mut b = self.inner.take().expect("checked");
                if self.drain {
                    for (id, addr) in &self.listen {
                        b.on_swarm_event(FromSwarm::ExpiredListenAddr(ExpiredListenAddr { listener_id: *id, addr }));
                    }
                    self.draining = Some((b, Instant::now() + DRAIN));
                }
            }
            _ => {}
        }
        self.inner.is_some()
    }

    /// Builds it anew if it runs (a new network: a new gateway, new interfaces).
    pub(crate) fn restart(&mut self) {
        if self.is_on() {
            self.set(false);
            self.set(true);
        }
    }

    #[cfg(test)]
    fn draining(&self) -> bool {
        self.draining.is_some()
    }
}

impl<B> NetworkBehaviour for Switchable<B>
where
    B: NetworkBehaviour<ConnectionHandler = dummy::ConnectionHandler>,
{
    type ConnectionHandler = dummy::ConnectionHandler;
    type ToSwarm = B::ToSwarm;

    fn handle_pending_inbound_connection(
        &mut self,
        id: ConnectionId,
        local: &CoreAddr,
        remote: &CoreAddr,
    ) -> Result<(), ConnectionDenied> {
        match &mut self.inner {
            Some(b) => b.handle_pending_inbound_connection(id, local, remote),
            None => Ok(()),
        }
    }

    fn handle_established_inbound_connection(
        &mut self,
        id: ConnectionId,
        peer: PeerId,
        local: &CoreAddr,
        remote: &CoreAddr,
    ) -> Result<THandler<Self>, ConnectionDenied> {
        match &mut self.inner {
            Some(b) => b.handle_established_inbound_connection(id, peer, local, remote),
            None => Ok(dummy::ConnectionHandler),
        }
    }

    fn handle_pending_outbound_connection(
        &mut self,
        id: ConnectionId,
        peer: Option<PeerId>,
        addrs: &[CoreAddr],
        role: Endpoint,
    ) -> Result<Vec<CoreAddr>, ConnectionDenied> {
        match &mut self.inner {
            Some(b) => b.handle_pending_outbound_connection(id, peer, addrs, role),
            None => Ok(Vec::new()),
        }
    }

    fn handle_established_outbound_connection(
        &mut self,
        id: ConnectionId,
        peer: PeerId,
        addr: &CoreAddr,
        role: Endpoint,
        port_use: PortUse,
    ) -> Result<THandler<Self>, ConnectionDenied> {
        match &mut self.inner {
            Some(b) => b.handle_established_outbound_connection(id, peer, addr, role, port_use),
            None => Ok(dummy::ConnectionHandler),
        }
    }

    fn on_swarm_event(&mut self, e: FromSwarm) {
        match &e {
            FromSwarm::NewListenAddr(l) => self.listen.push((l.listener_id, l.addr.clone())),
            FromSwarm::ExpiredListenAddr(l) => self.listen.retain(|(id, a)| !(*id == l.listener_id && a == l.addr)),
            FromSwarm::ListenerClosed(l) => self.listen.retain(|(id, _)| *id != l.listener_id),
            _ => {}
        }
        if let Some(b) = &mut self.inner {
            b.on_swarm_event(e);
        }
        if let Some((b, _)) = &mut self.draining {
            b.on_swarm_event(e);
        }
    }

    fn on_connection_handler_event(&mut self, _peer: PeerId, _id: ConnectionId, e: THandlerOutEvent<Self>) {
        match e {}
    }

    fn poll(&mut self, cx: &mut Context<'_>) -> Poll<ToSwarm<Self::ToSwarm, THandlerInEvent<Self>>> {
        if let Some(b) = &mut self.inner
            && let Poll::Ready(e) = b.poll(cx)
        {
            return Poll::Ready(e);
        }
        if let Some((b, until)) = &mut self.draining {
            if Instant::now() >= *until {
                self.draining = None;
            } else if let Poll::Ready(e) = b.poll(cx) {
                return Poll::Ready(e);
            }
        }
        Poll::Pending
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn a(s: &str) -> Multiaddr {
        s.parse().unwrap()
    }

    #[test]
    fn lan_addresses() {
        for s in [
            "/ip4/192.168.1.20/tcp/4001",
            "/ip4/10.0.0.2/udp/4001/quic-v1",
            "/ip4/172.20.0.5/tcp/1",
            "/ip4/169.254.3.4/tcp/1",
            "/ip6/fd12::1/tcp/1",
            "/ip6/fe80::1/tcp/1",
            "/ip6/::ffff:192.168.0.1/tcp/1",
            "/dns4/printer.local/tcp/1",
        ] {
            assert!(is_lan_addr(&a(s)), "{s}");
        }
        for s in [
            "/ip4/203.0.113.7/tcp/41000",
            "/ip4/100.101.102.103/tcp/1",
            "/ip4/127.0.0.1/tcp/1",
            "/ip6/2a01:e0a::1/udp/1/quic-v1",
            "/ip6/::1/tcp/1",
            "/dns4/example.org/tcp/1",
            "/dns4/local/tcp/1",
        ] {
            assert!(!is_lan_addr(&a(s)), "{s}");
        }
    }

    #[test]
    fn phone_timers_let_the_radio_sleep() {
        let (d, p) = (Timers::desktop(), Timers::phone());
        assert!(p.quic_keep_alive < p.quic_idle, "keep-alives must come before the idle timeout");
        assert!(p.quic_idle <= Duration::from_secs(65));
        for (a, b) in [
            (d.quic_keep_alive, p.quic_keep_alive),
            (d.ping, p.ping),
            (d.identify, p.identify),
            (d.kad_bootstrap, p.kad_bootstrap),
            (d.autonat_probe, p.autonat_probe),
        ] {
            assert!(b > a);
        }
        assert_eq!(Timers::default(), d);
    }

    #[test]
    fn switches() {
        let s = Switches::new(SwitchState::default());
        assert_eq!(s.get(), SwitchState { serving: true, hold_downloads: false, lan: true });
        let flag = s.lan_flag();
        let before = s.set(SwitchState { serving: false, hold_downloads: true, lan: false });
        assert_eq!(before, SwitchState::default());
        assert!(!s.serving() && s.downloads_held() && !flag.load(Ordering::Relaxed));
    }

    /// A stand-in behaviour that counts the listen addresses it was told of.
    #[derive(Default)]
    struct Count {
        addrs: Vec<Multiaddr>,
    }

    impl NetworkBehaviour for Count {
        type ConnectionHandler = dummy::ConnectionHandler;
        type ToSwarm = ();

        fn handle_established_inbound_connection(
            &mut self,
            _: ConnectionId,
            _: PeerId,
            _: &CoreAddr,
            _: &CoreAddr,
        ) -> Result<THandler<Self>, ConnectionDenied> {
            Ok(dummy::ConnectionHandler)
        }

        fn handle_established_outbound_connection(
            &mut self,
            _: ConnectionId,
            _: PeerId,
            _: &CoreAddr,
            _: Endpoint,
            _: PortUse,
        ) -> Result<THandler<Self>, ConnectionDenied> {
            Ok(dummy::ConnectionHandler)
        }

        fn on_swarm_event(&mut self, e: FromSwarm) {
            match e {
                FromSwarm::NewListenAddr(l) => self.addrs.push(l.addr.clone()),
                FromSwarm::ExpiredListenAddr(l) => self.addrs.retain(|a| a != l.addr),
                _ => {}
            }
        }

        fn on_connection_handler_event(&mut self, _: PeerId, _: ConnectionId, e: THandlerOutEvent<Self>) {
            match e {}
        }

        fn poll(&mut self, _: &mut Context<'_>) -> Poll<ToSwarm<(), THandlerInEvent<Self>>> {
            Poll::Pending
        }
    }

    #[test]
    fn switchable_replays_listen_addresses() {
        let mut s = Switchable::new(Some(Box::new(|| Ok(Count::default()))), false, true);
        assert!(!s.is_on() && s.make.is_some());
        let addr = a("/ip4/192.168.1.2/tcp/4001");
        let id = ListenerId::next();
        s.on_swarm_event(FromSwarm::NewListenAddr(NewListenAddr { listener_id: id, addr: &addr }));
        assert!(s.set(true));
        assert_eq!(s.inner.as_ref().unwrap().addrs, vec![addr.clone()]);
        assert!(!s.set(false));
        assert!(s.draining(), "a behaviour that drains keeps running a little");
        assert!(s.draining.as_ref().unwrap().0.addrs.is_empty(), "told its addresses expired");
        s.restart();
        assert!(!s.is_on(), "restart leaves a behaviour switched off off");
        assert!(s.set(true));
        s.restart();
        assert!(s.is_on());

        let mut off = Switchable::<Count>::new(None, true, false);
        assert!(!off.is_on() && off.make.is_none() && !off.set(true), "its setting is off");
    }
}

/// What a behaviour switched off leaves running.
#[cfg(test)]
mod hunt_lead {
    use super::*;

    /// Sockets this process holds.
    fn sockets() -> usize {
        std::fs::read_dir("/proc/self/fd")
            .unwrap()
            .flatten()
            .filter(|e| std::fs::read_link(e.path()).is_ok_and(|l| l.to_string_lossy().starts_with("socket:")))
            .count()
    }

    /// Polls the behaviour for a while, as the swarm does.
    async fn run_for<B: NetworkBehaviour<ConnectionHandler = dummy::ConnectionHandler>>(
        b: &mut Switchable<B>,
        d: Duration,
    ) {
        let end = tokio::time::Instant::now() + d;
        while tokio::time::Instant::now() < end {
            std::future::poll_fn(|cx| {
                while b.poll(cx).is_ready() {}
                Poll::Ready(())
            })
            .await;
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    /// mDNS switched off (a phone leaves Wi-Fi, or `network_changed` restarts it) is dropped without draining, and
    /// libp2p-mdns runs one detached task per interface, aborted only when the interface goes down: its runtime
    /// ([`OwnRuntime`]) stops them, with their sockets, and no set is left behind per restart. Run it where no other
    /// mDNS host answers and no other test opens sockets (an empty network namespace with one dummy interface, see the
    /// `ignore` reason), so that the count is this behaviour's and a task is not ended by a discovered peer.
    #[tokio::test(flavor = "multi_thread")]
    #[ignore = "needs a network namespace with one multicast interface: run the lib test binary as unshare -rn sh -c \
                'ip link add d0 type dummy && ip link set d0 multicast on && ip addr add 10.99.0.1/24 dev d0 && \
                ip link set d0 up && ip link set lo up && exec <binary> --ignored hunt_lead'"]
    async fn mdns_switched_off_stops_its_interface_tasks() {
        let before = sockets();
        let mut b = Switchable::new(Some(mdns(PeerId::random())), true, false);
        run_for(&mut b, Duration::from_secs(2)).await;
        let on = sockets();
        assert!(on > before, "mDNS opened no socket: no interface with an IPv4 address other than loopback?");
        for _ in 0..3 {
            b.restart();
            run_for(&mut b, Duration::from_secs(1)).await;
        }
        b.set(false);
        run_for(&mut b, Duration::from_secs(2)).await;
        let off = sockets();
        assert_eq!(
            off, before,
            "sockets: {before} before mDNS, {on} with it, {off} after 3 restarts and switching it off"
        );
    }
}
