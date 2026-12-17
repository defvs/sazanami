//! The errors the app sees: one flat type, each variant a case the app handles differently, with a message to show.

/// What went wrong. In Kotlin: `SznException.<Variant>`, with the message.
#[derive(Debug, thiserror::Error, uniffi::Error)]
#[uniffi(flat_error)]
pub enum SznError {
    /// The data folder holds a node already (setting up an identity again).
    #[error("{0}")]
    AlreadySetUp(String),
    /// The data folder holds no node yet (starting it).
    #[error("{0}")]
    NoNode(String),
    /// The root key file has a passphrase and none was given.
    #[error("{0}")]
    PassphraseNeeded(String),
    /// The passphrase does not open the root key file.
    #[error("{0}")]
    WrongPassphrase(String),
    /// The file is not a root key file.
    #[error("{0}")]
    BadKeyFile(String),
    /// The recovery words are not 24 words of the list with a good checksum.
    #[error("{0}")]
    BadWords(String),
    /// The file is not a backup this version opens, is another identity's, or is damaged (the message says which).
    #[error("{0}")]
    BadBackup(String),
    /// The node is not running (an API request).
    #[error("{0}")]
    NotRunning(String),
    /// The node did not answer, or what answered is not this node (no proof made with the token).
    #[error("{0}")]
    Unreachable(String),
    /// The request cannot be sent as given (a method other than GET and POST, a GET with a body).
    #[error("{0}")]
    BadRequest(String),
    /// Anything else (a file that cannot be written, a store that cannot be made).
    #[error("{0}")]
    Failed(String),
}

impl SznError {
    /// [`SznError::Failed`] with an error's whole chain.
    pub(crate) fn failed(e: &anyhow::Error) -> Self {
        Self::Failed(format!("{e:#}"))
    }
}
