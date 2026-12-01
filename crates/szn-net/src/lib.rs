//! Networking for Sazanami (Phase A4).
//!
//! The libp2p swarm, the SQLite-backed Kademlia record store and announce budget (SPEC §8), bootstrap, the peer
//! protocols (§9) and the download scheduler. It works against the `szn-model` traits (`EntryStore`, `BlobStore`,
//! `OutboardStore`, `PieceSource`, `PieceDecoder`).
