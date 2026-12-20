//! Setting the node up (`szn init`, SPEC §10): a new identity, or this phone as one more device of an existing one,
//! from its recovery words or its root key file. The root key file is a document the user picked; the app hands its
//! descriptor over and the key never reaches Kotlin.

use std::fs::File;
use std::path::Path;

use szn_daemon::keys;
use szn_daemon::state::{self, Paths, RootSource};
use szn_model::{KeyRole, SecretKey, fingerprint, key_to_text, phrase};
use zeroize::Zeroize;

use crate::{SznError, fd};

/// The node's identity once set up.
#[derive(Clone, Debug, uniffi::Record)]
pub struct Identity {
    /// The identity key (`szn1…`).
    pub identity: String,
    /// Its fingerprint, as the app shows it.
    pub fingerprint: String,
    /// This phone's device key (`szd1…`).
    pub device: String,
}

/// A new identity: the node's identity and the recovery words of its root key, shown once.
#[derive(Clone, Debug, uniffi::Record)]
pub struct NewIdentity {
    /// The identity.
    pub identity: Identity,
    /// The 24 recovery words, separated by spaces.
    pub words: String,
}

/// Refuses a data folder that holds a node already.
fn refuse_set_up(paths: &Paths) -> Result<(), SznError> {
    if paths.holds_node() {
        return Err(SznError::AlreadySetUp(format!("{} already holds a node", paths.data.display())));
    }
    Ok(())
}

fn init(data: &Path, root: SecretKey, label: Option<String>) -> Result<Identity, SznError> {
    let paths = Paths::new(data);
    let r = state::init(&paths, RootSource::Existing(root), label.filter(|l| !l.trim().is_empty()))
        .map_err(|e| SznError::failed(&e))?;
    tracing::info!("node set up in {}: identity {}", data.display(), fingerprint(&r.identity, KeyRole::Identity));
    Ok(Identity {
        identity: key_to_text(&r.identity, KeyRole::Identity),
        fingerprint: fingerprint(&r.identity, KeyRole::Identity),
        device: key_to_text(&r.device, KeyRole::Device),
    })
}

fn passphrase(p: Option<String>) -> Option<String> {
    p.filter(|p| !p.is_empty())
}

/// A new identity: makes its root key, writes the root key file (encrypted when a passphrase is given) to the
/// adopted descriptor, then sets the node up with it. Nothing is set up when the file cannot be written.
pub(crate) fn create(
    data: &Path,
    root_key_file: File,
    pass: Option<String>,
    label: Option<String>,
) -> Result<NewIdentity, SznError> {
    refuse_set_up(&Paths::new(data))?;
    let key = SecretKey::generate().map_err(|e| SznError::Failed(format!("making the root key: {e}")))?;
    let bytes = keys::root_file_bytes(&key, passphrase(pass).as_deref()).map_err(|e| SznError::failed(&e))?;
    fd::write_all(root_key_file, &bytes)?;
    let words = phrase::to_words(&key.seed());
    let identity = init(data, key, label)?;
    Ok(NewIdentity { identity, words })
}

/// The root key of 24 recovery words.
pub(crate) fn key_of_words(words: &str) -> Result<SecretKey, SznError> {
    let seed = phrase::from_words(words).map_err(|e| SznError::BadWords(format!("{e}")))?;
    Ok(SecretKey::from_seed(&seed))
}

/// A copy of a root key (the copy's bytes are wiped when it is dropped, as the key's).
fn copy(key: &SecretKey) -> SecretKey {
    let mut seed = key.seed();
    let k = SecretKey::from_seed(&seed);
    seed.zeroize();
    k
}

/// An existing identity from its recovery words; the root key file is written back to the adopted descriptor when one
/// is given (encrypted when a passphrase is given), before the node is set up. Returns the root key too, for the
/// restore step that may follow (backup.rs).
pub(crate) fn restore_words(
    data: &Path,
    words: &str,
    root_key_file: Option<File>,
    pass: Option<String>,
    label: Option<String>,
) -> Result<(Identity, SecretKey), SznError> {
    refuse_set_up(&Paths::new(data))?;
    let key = key_of_words(words)?;
    if let Some(f) = root_key_file {
        let bytes = keys::root_file_bytes(&key, passphrase(pass).as_deref()).map_err(|e| SznError::failed(&e))?;
        fd::write_all(f, &bytes)?;
    }
    let kept = copy(&key);
    Ok((init(data, key, label)?, kept))
}

/// The root key in a root key file's bytes.
pub(crate) fn key_of_file(bytes: &[u8], pass: Option<String>) -> Result<SecretKey, SznError> {
    let encrypted = keys::root_bytes_encrypted(bytes);
    let pass = passphrase(pass);
    if encrypted && pass.is_none() {
        return Err(SznError::PassphraseNeeded("The root key file has a passphrase.".into()));
    }
    keys::root_from_bytes(bytes, || Ok(pass.clone().unwrap_or_default())).map_err(|e| {
        if encrypted && format!("{e}").contains("wrong passphrase") {
            SznError::WrongPassphrase("Wrong passphrase for the root key file.".into())
        } else if encrypted {
            SznError::BadKeyFile(format!("{e:#}"))
        } else {
            SznError::BadKeyFile("This is not a root key file.".into())
        }
    })
}

/// An existing identity from its root key file, read from the adopted descriptor. Returns the root key too, as
/// [`restore_words`].
pub(crate) fn restore_file(
    data: &Path,
    root_key_file: File,
    pass: Option<String>,
    label: Option<String>,
) -> Result<(Identity, SecretKey), SznError> {
    refuse_set_up(&Paths::new(data))?;
    let bytes = fd::read_key_file(root_key_file)?;
    let key = key_of_file(&bytes, pass)?;
    let kept = copy(&key);
    Ok((init(data, key, label)?, kept))
}

/// Checks 24 recovery words without setting anything up, for the setup screen.
#[uniffi::export]
pub fn check_recovery_words(words: String) -> Result<(), SznError> {
    key_of_words(&words).map(|_| ())
}

/// Whether the root key file behind a descriptor has a passphrase (the descriptor is read and closed; open the
/// document again to restore from it).
#[uniffi::export]
pub fn root_key_file_locked(root_key_fd: i32) -> Result<bool, SznError> {
    Ok(keys::root_bytes_encrypted(&fd::read_key_file(fd::adopt(root_key_fd)?)?))
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::fd::tests::{for_reading, reading, writing};

    #[test]
    fn new_identity_words_and_file() {
        let tmp = tempfile::tempdir().unwrap();
        let data = tmp.path().join("node");
        let file = tmp.path().join("root.key");
        let made = create(&data, writing(&file), None, Some("Pixel".into())).unwrap();
        assert!(Paths::new(&data).holds_node());
        assert_eq!(made.words.split(' ').count(), 24);
        assert!(made.identity.identity.starts_with("szn1"), "{:?}", made.identity);
        assert!(made.identity.device.starts_with("szd1"), "{:?}", made.identity);
        // The words and the file are the same root key, and it is the node's identity.
        let from_words = key_of_words(&made.words).unwrap();
        let from_file = key_of_file(&std::fs::read(&file).unwrap(), None).unwrap();
        assert_eq!(from_words.public(), from_file.public());
        assert_eq!(key_to_text(&from_words.public(), KeyRole::Identity), made.identity.identity);
        // Again on the same folder: refused, and the descriptor is not touched.
        let again = tmp.path().join("again.key");
        let e = create(&data, writing(&again), None, None).unwrap_err();
        assert!(matches!(e, SznError::AlreadySetUp(_)), "{e:?}");
        assert_eq!(std::fs::read(&again).unwrap().len(), 0);
    }

    #[test]
    fn passphrase_file_restores_on_another_node() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("root.key");
        let made = create(&tmp.path().join("a"), writing(&file), Some("tide pool".into()), None).unwrap();
        assert!(root_key_file_locked(for_reading(&file)).unwrap());
        let b = tmp.path().join("b");
        let e = restore_file(&b, reading(&file), None, None).unwrap_err();
        assert!(matches!(e, SznError::PassphraseNeeded(_)), "{e:?}");
        let e = restore_file(&b, reading(&file), Some("low tide".into()), None).unwrap_err();
        assert!(matches!(e, SznError::WrongPassphrase(_)), "{e:?}");
        assert!(!Paths::new(&b).holds_node());
        let (id, root) = restore_file(&b, reading(&file), Some("tide pool".into()), None).unwrap();
        assert_eq!(id.identity, made.identity.identity);
        assert_eq!(key_to_text(&root.public(), KeyRole::Identity), id.identity);
        assert_ne!(id.device, made.identity.device);
    }

    #[test]
    fn words_restore_and_write_the_file_back() {
        let tmp = tempfile::tempdir().unwrap();
        let made = create(&tmp.path().join("a"), writing(&tmp.path().join("root.key")), None, None).unwrap();
        let e = restore_words(&tmp.path().join("b"), "tide pool", None, None, None).unwrap_err();
        assert!(matches!(e, SznError::BadWords(_)), "{e:?}");
        assert!(check_recovery_words(made.words.clone()).is_ok());
        let back = tmp.path().join("back.key");
        let (id, root) = restore_words(&tmp.path().join("b"), &made.words, Some(writing(&back)), None, None).unwrap();
        assert_eq!(key_to_text(&root.public(), KeyRole::Identity), id.identity);
        assert_eq!(id.identity, made.identity.identity);
        assert!(!root_key_file_locked(for_reading(&back)).unwrap());
        let k = key_of_file(&std::fs::read(&back).unwrap(), None).unwrap();
        assert_eq!(key_to_text(&k.public(), KeyRole::Identity), made.identity.identity);
        // Not a key file.
        std::fs::write(&back, b"hello").unwrap();
        let e = restore_file(&tmp.path().join("c"), reading(&back), None, None).unwrap_err();
        assert!(matches!(e, SznError::BadKeyFile(_)), "{e:?}");
    }
}

#[cfg(all(test, unix))]
mod hunt_plat {
    use super::*;
    use crate::fd::tests::writing;

    /// APPS-24: a setup that fails part way (here the database cannot be made, as on a full disk) leaves `identities/`
    /// behind: the folder "holds a node" from then on, so every new try is refused (`AlreadySetUp`), and the app,
    /// which takes a folder that holds a node for set up, goes to the node's start, which fails, with no way back
    /// to the setup short of clearing the app's storage.
    #[test]
    #[ignore = "hunt: APPS-24"]
    fn a_failed_setup_leaves_no_half_made_node() {
        let tmp = tempfile::tempdir().unwrap();
        let data = tmp.path().join("node");
        std::fs::create_dir_all(Paths::new(&data).store()).unwrap();
        assert!(create(&data, writing(&tmp.path().join("root.key")), None, None).is_err());
        assert!(!Paths::new(&data).holds_node(), "a failed setup left a node behind");
        // What the user sees next: the space is back, they try again.
        std::fs::remove_dir(Paths::new(&data).store()).unwrap();
        let again = create(&data, writing(&tmp.path().join("root2.key")), None, None);
        assert!(again.is_ok(), "{:?}", again.err());
    }
}
