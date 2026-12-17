//! Multi-node tests on localhost (127.0.0.1 and ::1). Every scenario runs four times: QUIC and TCP, IPv4 and IPv6.

#![allow(clippy::disallowed_methods, reason = "tests: plain files on the host")]

mod common;

mod dht;
mod download;
mod feed;
mod group;
mod have;
mod limits;
mod relay;
mod stall;
mod switches;
