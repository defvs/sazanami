//! The error type the shared traits return.

/// Errors of the shared types and traits. Crates keep their own detailed error types internally and map them to
/// these categories at the trait boundary.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    /// Malformed hex text (IDs and prefixes).
    #[error("bad hex: {0}")]
    Hex(String),
    /// Malformed key text (bech32m, SPEC §1).
    #[error("bad key: {0}")]
    Key(String),
    /// Bytes that fail a format: CBOR (SPEC §5), FLAC streams, protocol messages.
    #[error("bad encoding: {0}")]
    Encoding(String),
    /// A signature that does not verify.
    #[error("bad signature")]
    Signature,
    /// Data that breaks a rule of SPEC: entry validity, release validity, path rules, size limits.
    #[error("invalid: {0}")]
    Invalid(String),
    /// Data that does not match its hash, outboard or record (a piece, a blob, an outboard root, a decoded file).
    #[error("verification failed: {0}")]
    Verify(String),
    /// A valid input this version does not handle (for example 20-bit audio, SPEC §2).
    #[error("unsupported: {0}")]
    Unsupported(String),
    /// An I/O error.
    #[error(transparent)]
    Io(#[from] std::io::Error),
    /// An error inside an implementation (SQLite, a decoder, a closed channel).
    #[error(transparent)]
    Backend(Box<dyn std::error::Error + Send + Sync>),
}

/// `Result` with [`Error`].
pub type Result<T, E = Error> = std::result::Result<T, E>;
