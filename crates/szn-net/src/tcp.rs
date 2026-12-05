//! TCP that dials again from a new port when the pair of ports is taken.
//!
//! A TCP dial leaves from the node's listening port (port reuse, which hole punching needs), so every connection
//! between two nodes uses the same pair of ports. When a connection on that pair already exists, for example the
//! other end's hole-punch dial that reached this node's listener first, the dial cannot connect. Linux then answers
//! "address not available", and libp2p dials again from a new port; macOS and Windows answer "address in use", which
//! libp2p does not handle, so the dial fails and a hole punch with it. This wrapper dials again from a new port on
//! that answer too.

use std::io;
use std::pin::Pin;
use std::task::{Context, Poll};

use futures::FutureExt;
use futures::future::BoxFuture;
use libp2p::Multiaddr;
use libp2p::core::Transport;
use libp2p::core::transport::{DialOpts, ListenerId, PortUse, TransportError, TransportEvent};
use libp2p::tcp;

pub struct Tcp {
    inner: tcp::tokio::Transport,
    config: tcp::Config,
}

impl Tcp {
    pub fn new(config: tcp::Config) -> Self {
        Self { inner: tcp::tokio::Transport::new(config.clone()), config }
    }
}

impl Transport for Tcp {
    type Output = <tcp::tokio::Transport as Transport>::Output;
    type Error = io::Error;
    type ListenerUpgrade = <tcp::tokio::Transport as Transport>::ListenerUpgrade;
    type Dial = BoxFuture<'static, io::Result<Self::Output>>;

    fn listen_on(&mut self, id: ListenerId, addr: Multiaddr) -> Result<(), TransportError<io::Error>> {
        self.inner.listen_on(id, addr)
    }

    fn remove_listener(&mut self, id: ListenerId) -> bool {
        self.inner.remove_listener(id)
    }

    fn dial(&mut self, addr: Multiaddr, opts: DialOpts) -> Result<Self::Dial, TransportError<io::Error>> {
        let dial = self.inner.dial(addr.clone(), opts)?;
        if opts.port_use != PortUse::Reuse {
            return Ok(dial);
        }
        let config = self.config.clone();
        Ok(async move {
            match dial.await {
                Err(e) if e.kind() == io::ErrorKind::AddrInUse => {
                    tracing::debug!(%addr, "the pair of ports is taken, dialing from a new port");
                    // A transport that never listens binds no dial socket to a listening port.
                    let fresh = DialOpts { port_use: PortUse::New, ..opts };
                    match tcp::tokio::Transport::new(config).dial(addr, fresh) {
                        Ok(dial) => dial.await,
                        Err(_) => Err(e),
                    }
                }
                r => r,
            }
        }
        .boxed())
    }

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<TransportEvent<Self::ListenerUpgrade, io::Error>> {
        Pin::new(&mut self.inner).poll(cx)
    }
}
