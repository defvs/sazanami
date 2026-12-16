//! Key files (SPEC §5, §10): the device key in the data dir, and the root key in a separate file the user moves
//! offline, optionally encrypted with a passphrase (age v1, scrypt recipient). Both are private: mode 0600, or on
//! Windows an access list for the user, SYSTEM and the Administrators only (`szn_sys::private`).
//!
//! The plain form of both is two lines: a header naming the key's role, then the 32-byte ed25519 seed in hex.

#![allow(
    clippy::disallowed_methods,
    reason = "key files: the data folder, or a root key file named on the command line (the Android app hands over bytes)"
)]

use std::io::{Read, Write};
use std::path::Path;

use anyhow::{Context, Result, anyhow, bail};
use szn_model::SecretKey;

const DEVICE_HEADER: &str = "sazanami device key v1";
const ROOT_HEADER: &str = "sazanami root key v1";
const AGE_MAGIC: &[u8] = b"age-encryption.org/v1";

fn encode(header: &str, key: &SecretKey) -> String {
    format!("{header}\n{}\n", hex::encode(key.seed()))
}

fn decode(header: &str, text: &[u8]) -> Result<SecretKey> {
    let text = std::str::from_utf8(text).map_err(|_| anyhow!("not a key file"))?;
    let mut lines = text.lines();
    if lines.next() != Some(header) {
        bail!("not a {header} file");
    }
    let seed = lines.next().ok_or_else(|| anyhow!("key file cut short"))?;
    let seed: [u8; 32] = hex::decode(seed.trim())
        .ok()
        .and_then(|v| v.try_into().ok())
        .ok_or_else(|| anyhow!("the key file's seed is not 32 bytes of hex"))?;
    Ok(SecretKey::from_seed(&seed))
}

/// Writes a new file readable only by the user; refuses to overwrite one.
pub fn write_private(path: &Path, bytes: &[u8]) -> Result<()> {
    let mut f = szn_sys::private::create_new(path).with_context(|| format!("creating {}", path.display()))?;
    f.write_all(bytes)?;
    f.sync_all()?;
    Ok(())
}

/// Whether key files at `path` are taken as they are, whoever can read them: in a portable install on a drive that
/// cannot keep files private (FAT, exFAT), where whoever holds the drive can read them anyway (SPEC §10).
pub fn open_drive(path: &Path) -> bool {
    crate::config::portable_dir().is_some() && !szn_sys::private::keeps_private(path)
}

/// The rule for a key file (SPEC §10, private files): refused when other users can read it, unless the install is
/// portable and its file system cannot keep files private. Each question is asked only when the answer matters.
fn key_file_ok(
    portable: bool,
    keeps_private: impl FnOnce() -> bool,
    readable_by_others: impl FnOnce() -> Result<bool>,
) -> Result<bool> {
    if portable && !keeps_private() {
        return Ok(true);
    }
    Ok(!readable_by_others()?)
}

/// Refuses a key file other users can read (but see [`key_file_ok`]).
fn check_private(path: &Path) -> Result<()> {
    let ok = key_file_ok(
        crate::config::portable_dir().is_some(),
        || szn_sys::private::keeps_private(path),
        || szn_sys::private::readable_by_others(path).with_context(|| format!("reading {}", path.display())),
    )?;
    if !ok {
        bail!("{} can be read by other users; {}", path.display(), szn_sys::private::FIX);
    }
    Ok(())
}

/// Reads a key file, refusing one other users can read.
fn read_private(path: &Path) -> Result<Vec<u8>> {
    check_private(path)?;
    std::fs::read(path).with_context(|| format!("reading {}", path.display()))
}

/// Reads a private text file (the API token).
pub fn read_private_string(path: &Path) -> Result<String> {
    String::from_utf8(read_private(path)?).map_err(|_| anyhow::anyhow!("{} is not text", path.display()))
}

/// Saves the device key.
pub fn save_device(path: &Path, key: &SecretKey) -> Result<()> {
    write_private(path, encode(DEVICE_HEADER, key).as_bytes())
}

/// Loads the device key.
pub fn load_device(path: &Path) -> Result<SecretKey> {
    decode(DEVICE_HEADER, &read_private(path)?)
}

/// Saves the root key, encrypted when a passphrase is given.
pub fn save_root(path: &Path, key: &SecretKey, passphrase: Option<&str>) -> Result<()> {
    write_private(path, &root_file_bytes(key, passphrase)?)
}

/// The bytes of a root key file, encrypted when a passphrase is given: what [`save_root`] writes, for a file the
/// caller writes itself (an Android app, to a document the user picked).
pub fn root_file_bytes(key: &SecretKey, passphrase: Option<&str>) -> Result<Vec<u8>> {
    let plain = encode(ROOT_HEADER, key);
    Ok(match passphrase {
        None => plain.into_bytes(),
        Some(p) => {
            let enc = age::Encryptor::with_user_passphrase(age::secrecy::SecretString::from(p.to_owned()));
            let mut out = Vec::new();
            let mut w = enc.wrap_output(&mut out)?;
            w.write_all(plain.as_bytes())?;
            w.finish()?;
            out
        }
    })
}

/// Whether the bytes of a root key file are passphrase-encrypted.
pub fn root_bytes_encrypted(bytes: &[u8]) -> bool {
    bytes.starts_with(AGE_MAGIC)
}

/// Whether a root key file is passphrase-encrypted.
pub fn root_is_encrypted(path: &Path) -> Result<bool> {
    // Only the start of the file is read: the key itself stays out of memory.
    check_private(path)?;
    let mut head = Vec::with_capacity(AGE_MAGIC.len());
    std::fs::File::open(path)
        .and_then(|f| f.take(AGE_MAGIC.len() as u64).read_to_end(&mut head))
        .with_context(|| format!("reading {}", path.display()))?;
    Ok(head == AGE_MAGIC)
}

/// Loads the root key; `passphrase` is asked for only when the file is encrypted.
pub fn load_root(path: &Path, passphrase: impl FnOnce() -> Result<String>) -> Result<SecretKey> {
    root_from_bytes(&read_private(path)?, passphrase)
}

/// Reads the root key from the bytes of a root key file (one the caller read itself, from a document the user
/// picked); `passphrase` is asked for only when the file is encrypted.
pub fn root_from_bytes(bytes: &[u8], passphrase: impl FnOnce() -> Result<String>) -> Result<SecretKey> {
    if !bytes.starts_with(AGE_MAGIC) {
        return decode(ROOT_HEADER, bytes);
    }
    let pass = age::secrecy::SecretString::from(passphrase()?);
    let d = age::Decryptor::new(bytes).map_err(|e| anyhow!("reading the root key file: {e}"))?;
    if !d.is_scrypt() {
        bail!("the root key file is encrypted to a recipient, not a passphrase");
    }
    let id = age::scrypt::Identity::new(pass);
    let mut r = d
        .decrypt(std::iter::once(&id as &dyn age::Identity))
        .map_err(|_| anyhow!("wrong passphrase for the root key file"))?;
    let mut plain = Vec::new();
    r.read_to_end(&mut plain)?;
    decode(ROOT_HEADER, &plain)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn key_file_rule() {
        let never = || -> bool { panic!("not asked outside a portable install") };
        let unread = || -> Result<bool> { panic!("not asked on a FAT drive in a portable install") };
        // Outside a portable install: refused when others can read it, whatever the drive.
        assert!(!key_file_ok(false, never, || Ok(true)).unwrap());
        assert!(key_file_ok(false, never, || Ok(false)).unwrap());
        // Portable, on a drive that keeps files private (NTFS, ext4, APFS): the same.
        assert!(!key_file_ok(true, || true, || Ok(true)).unwrap());
        assert!(key_file_ok(true, || true, || Ok(false)).unwrap());
        // Portable, on FAT or exFAT: taken as it is.
        assert!(key_file_ok(true, || false, unread).unwrap());
        // A file that cannot be read is an error, not a pass.
        assert!(key_file_ok(true, || true, || Err(anyhow!("gone"))).is_err());
        // The tests run outside a portable install.
        assert!(crate::config::portable_dir().is_none());
        assert!(!open_drive(&std::env::temp_dir()));
    }

    #[test]
    fn round_trips() {
        let d = tempfile::tempdir().unwrap();
        let k = SecretKey::generate().unwrap();
        let p = d.path().join("device.key");
        save_device(&p, &k).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(&p).unwrap().permissions().mode() & 0o777, 0o600);
        }
        assert!(!szn_sys::private::readable_by_others(&p).unwrap());
        assert_eq!(load_device(&p).unwrap().public(), k.public());
        assert!(save_device(&p, &k).is_err(), "never overwrites");

        let r = d.path().join("root.key");
        save_root(&r, &k, None).unwrap();
        assert!(!root_is_encrypted(&r).unwrap());
        assert_eq!(load_root(&r, || unreachable!()).unwrap().public(), k.public());

        let e = d.path().join("root-enc.key");
        save_root(&e, &k, Some("correct horse")).unwrap();
        assert!(root_is_encrypted(&e).unwrap());
        assert!(!String::from_utf8_lossy(&std::fs::read(&e).unwrap()).contains(&hex::encode(k.seed())));
        assert_eq!(load_root(&e, || Ok("correct horse".into())).unwrap().public(), k.public());
        assert!(load_root(&e, || Ok("wrong".into())).is_err());
        assert!(load_device(&r).is_err(), "a root key is not a device key");

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o644)).unwrap();
        }
        #[cfg(windows)]
        {
            let ok = std::process::Command::new("icacls").arg(&p).args(["/grant", "*S-1-5-32-545:R"]).status();
            assert!(ok.unwrap().success());
        }
        assert!(load_device(&p).is_err(), "other users can read it");
    }
}
