//! Files written in a folder other users may write to (a download folder), before they are moved into place (SPEC
//! §10, "Rebuilding the release"): a fresh folder with a random name only the user can open, and files created new,
//! never through a link.
//!
//! On Windows the folder keeps the access list it inherits from its parent: a private one would stay on the files
//! moved out of it. Its random name, and files created new (`CREATE_NEW` fails on any name that exists, a link
//! included), keep a file planted there from being written through; making a link needs a privilege there.

use std::fs::File;
use std::io;
use std::path::{Path, PathBuf};

/// A random name: `prefix`, 32 hex digits from the system's random source, `suffix`.
pub fn random_name(prefix: &str, suffix: &str) -> io::Result<String> {
    let mut b = [0u8; 16];
    getrandom::fill(&mut b).map_err(|e| io::Error::other(format!("random: {e}")))?;
    let hex: String = b.iter().map(|x| format!("{x:02x}")).collect();
    Ok(format!("{prefix}{hex}{suffix}"))
}

/// Makes the folder `path`, only its owner can open on Unix (mode 0700); fails when the name exists (a folder, a
/// file or a link).
pub fn create_dir(path: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        std::fs::DirBuilder::new().mode(0o700).create(path)
    }
    #[cfg(windows)]
    {
        std::fs::create_dir(path)
    }
}

/// Makes a new folder with a random hidden name (`.szn-<32 hex digits>`) in `parent` ([`create_dir`]).
pub fn new_dir(parent: &Path) -> io::Result<PathBuf> {
    let path = parent.join(random_name(".szn-", "")?);
    create_dir(&path)?;
    Ok(path)
}

/// Creates a new file for writing; fails when the name exists, a link included (never followed: Unix `O_EXCL` and
/// `O_NOFOLLOW`, Windows `CREATE_NEW`).
pub fn create_new(path: &Path) -> io::Result<File> {
    let mut o = std::fs::OpenOptions::new();
    o.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        o.custom_flags(rustix::fs::OFlags::NOFOLLOW.bits() as i32);
    }
    o.open(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_random_and_never_reused() {
        let t = tempfile::tempdir().unwrap();
        let a = new_dir(t.path()).unwrap();
        let b = new_dir(t.path()).unwrap();
        assert_ne!(a, b);
        let name = a.file_name().unwrap().to_str().unwrap();
        assert!(name.starts_with(".szn-") && name.len() == 5 + 32, "{name}");
        assert_eq!(create_dir(&a).unwrap_err().kind(), io::ErrorKind::AlreadyExists);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(&a).unwrap().permissions().mode() & 0o777, 0o700);
        }
        let f = a.join("0.part");
        drop(create_new(&f).unwrap());
        assert_eq!(create_new(&f).unwrap_err().kind(), io::ErrorKind::AlreadyExists);
    }

    #[cfg(unix)]
    #[test]
    fn links_are_never_followed() {
        let t = tempfile::tempdir().unwrap();
        let victim = t.path().join("victim");
        std::fs::write(&victim, b"precious").unwrap();
        let link = t.path().join("planted");
        std::os::unix::fs::symlink(&victim, &link).unwrap();
        assert!(create_new(&link).is_err());
        let dangling = t.path().join("dangling");
        std::os::unix::fs::symlink(t.path().join("nowhere"), &dangling).unwrap();
        assert!(create_new(&dangling).is_err());
        assert!(!t.path().join("nowhere").exists());
        assert!(create_dir(&link).is_err());
        assert_eq!(std::fs::read(&victim).unwrap(), b"precious");
    }
}
