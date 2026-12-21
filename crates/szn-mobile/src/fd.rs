//! File descriptors the app hands over: the documents the user picked with Android's file pickers (the root key file
//! to write or read, a backup file), opened by the app (`ContentResolver.openFileDescriptor`) and detached
//! (`ParcelFileDescriptor.detachFd`), so this library owns and closes them. The key never passes through Kotlin.
//!
//! Every call that takes one adopts it ([`adopt`]) before anything else, so that it is closed whatever happens next
//! (the node not running, a folder set up already, bad words): nobody else would close it.

use std::fs::File;
use std::io::{Read, Write};

use crate::SznError;

/// The largest root key file read (a plain one is about 90 bytes, an encrypted one a few hundred).
const KEY_FILE_MAX: u64 = 64 << 10;

/// Takes ownership of a descriptor the app detached.
#[cfg(unix)]
#[allow(unsafe_code)]
pub(crate) fn adopt(fd: i32) -> Result<File, SznError> {
    use std::os::fd::{FromRawFd, OwnedFd};
    if fd < 0 {
        return Err(SznError::Failed(format!("no file to use (descriptor {fd})")));
    }
    // SAFETY: the app hands over an open descriptor it detached from its ParcelFileDescriptor and no longer uses or
    // closes; from here this library is its only owner, and the File closes it when dropped.
    let owned = unsafe { OwnedFd::from_raw_fd(fd) };
    Ok(File::from(owned))
}

#[cfg(not(unix))]
pub(crate) fn adopt(fd: i32) -> Result<File, SznError> {
    Err(SznError::Failed(format!("file descriptors are an Android feature (descriptor {fd})")))
}

/// Writes all of `bytes` (a root key file) to an adopted descriptor and closes it.
pub(crate) fn write_all(f: File, bytes: &[u8]) -> Result<(), SznError> {
    write_file(f, bytes, "the root key file")
}

/// Writes all of `bytes` (`what`, for the error) to an adopted descriptor and closes it.
pub(crate) fn write_file(mut f: File, bytes: &[u8], what: &str) -> Result<(), SznError> {
    f.write_all(bytes).and_then(|()| f.flush()).map_err(|e| SznError::Failed(format!("writing {what}: {e}")))?;
    // Documents providers may not support fsync on their descriptors (pipes); the write itself is what counts.
    let _ = f.sync_all();
    Ok(())
}

/// Reads a root key file from an adopted descriptor and closes it.
pub(crate) fn read_key_file(f: File) -> Result<Vec<u8>, SznError> {
    let mut bytes = Vec::new();
    f.take(KEY_FILE_MAX + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| SznError::Failed(format!("reading the root key file: {e}")))?;
    if bytes.len() as u64 > KEY_FILE_MAX {
        return Err(SznError::BadKeyFile("This is not a root key file.".into()));
    }
    Ok(bytes)
}

#[cfg(all(test, unix))]
pub(crate) mod tests {
    use std::os::fd::IntoRawFd;
    use std::path::Path;

    /// A descriptor of a new file opened for writing, as the app's save picker gives.
    pub fn for_writing(path: &Path) -> i32 {
        std::fs::File::create(path).unwrap().into_raw_fd()
    }

    /// A descriptor of a file opened for reading, as the app's open picker gives.
    pub fn for_reading(path: &Path) -> i32 {
        std::fs::File::open(path).unwrap().into_raw_fd()
    }

    /// [`for_writing`], adopted.
    pub fn writing(path: &Path) -> std::fs::File {
        super::adopt(for_writing(path)).unwrap()
    }

    /// [`for_reading`], adopted.
    pub fn reading(path: &Path) -> std::fs::File {
        super::adopt(for_reading(path)).unwrap()
    }

    #[test]
    fn round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("k");
        super::write_all(writing(&p), b"hello").unwrap();
        assert_eq!(super::read_key_file(reading(&p)).unwrap(), b"hello");
        std::fs::write(&p, vec![b'x'; 70 << 10]).unwrap();
        assert!(matches!(super::read_key_file(reading(&p)), Err(crate::SznError::BadKeyFile(_))));
        assert!(super::adopt(-1).is_err());
    }
}
