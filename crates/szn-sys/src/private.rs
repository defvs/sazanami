//! Files and folders only their owner can read: key files, the API token, the data folder (SPEC §5, §10).
//!
//! Unix: mode 0600 for files, 0700 for folders. Windows: a protected access list giving full access to the user,
//! SYSTEM and the Administrators group only (what the user's profile folder has), wherever the file is.

#![allow(clippy::disallowed_methods, reason = "the data folder and key files: plain files")]

use std::fs::File;
use std::io;
use std::path::Path;

/// What to tell the user to do about a key file other users can read.
#[cfg(unix)]
pub const FIX: &str = "run chmod 600 on it";
/// What to tell the user to do about a key file other users can read.
#[cfg(windows)]
pub const FIX: &str = "remove the other users and groups in its Properties, Security tab (a file on a FAT or exFAT \
                       drive, such as most USB sticks, cannot be protected: copy it into your user folder)";

/// Creates a new file only its owner can read and write; fails when it exists.
pub fn create_new(path: &Path) -> io::Result<File> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(path)
    }
    #[cfg(windows)]
    {
        crate::windows::create_private(path, true)
    }
}

/// Opens a file for writing and truncates it; a file it creates only its owner can read and write.
pub fn create(path: &Path) -> io::Result<File> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(path)
    }
    #[cfg(windows)]
    {
        crate::windows::create_private(path, false)
    }
}

/// Creates a folder and its missing parents, only their owner can open; a folder that exists is left as it is.
pub fn create_dir_all(path: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        std::fs::DirBuilder::new().recursive(true).mode(0o700).create(path)
    }
    #[cfg(windows)]
    {
        crate::windows::create_dir_all_private(path)
    }
}

/// Whether users other than the file's owner may read it (Unix: any group or other permission bit; Windows: an
/// access list entry for anyone but the user, SYSTEM and the Administrators, or no access list at all).
pub fn readable_by_others(path: &Path) -> io::Result<bool> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        Ok(std::fs::metadata(path)?.permissions().mode() & 0o077 != 0)
    }
    #[cfg(windows)]
    {
        crate::windows::readable_by_others(path)
    }
}

/// Whether the file system holding `path` keeps files private to their owner. FAT and exFAT, as most USB sticks and
/// memory cards come, do not: Windows keeps no access lists on them, and Linux and macOS give all their files the
/// modes chosen when the drive was mounted. `true` when it cannot be told.
pub fn keeps_private(path: &Path) -> bool {
    #[cfg(any(target_os = "linux", target_vendor = "apple"))]
    {
        !crate::disk::fs_type(path).is_some_and(|k| is_fat(&k))
    }
    #[cfg(windows)]
    {
        crate::windows::persistent_acls(path).unwrap_or(true)
    }
    #[cfg(not(any(target_os = "linux", target_vendor = "apple", windows)))]
    {
        let _ = path;
        true
    }
}

/// FAT and exFAT, as Linux (`/proc/mounts`, with exfat-fuse) and macOS (`statfs`) name them.
#[cfg(any(target_os = "linux", target_vendor = "apple", test))]
fn is_fat(kind: &str) -> bool {
    matches!(kind, "vfat" | "msdos" | "exfat" | "fuseblk.exfat" | "fuse.exfat")
}

#[cfg(test)]
mod tests {
    use std::io::Write;

    use super::*;

    #[test]
    fn private_files_and_folders() {
        let d = tempfile::tempdir().unwrap();
        let dir = d.path().join("a").join("b");
        create_dir_all(&dir).unwrap();
        create_dir_all(&dir).unwrap();
        let key = dir.join("k.key");
        create_new(&key).unwrap().write_all(b"secret").unwrap();
        assert_eq!(std::fs::read(&key).unwrap(), b"secret");
        assert!(create_new(&key).is_err(), "an existing file is never overwritten");
        assert!(!readable_by_others(&key).unwrap());
        let mut f = create(&key).unwrap();
        f.write_all(b"other").unwrap();
        drop(f);
        assert_eq!(std::fs::read(&key).unwrap(), b"other");
        assert!(!readable_by_others(&key).unwrap());
        #[cfg(windows)]
        {
            let inside = dir.join("token");
            std::fs::write(&inside, b"x").unwrap();
            assert!(!readable_by_others(&inside).unwrap(), "a file made in a private folder inherits its access list");
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(&key).unwrap().permissions().mode() & 0o777, 0o600);
            assert_eq!(std::fs::metadata(&dir).unwrap().permissions().mode() & 0o777, 0o700);
            assert_eq!(std::fs::metadata(d.path().join("a")).unwrap().permissions().mode() & 0o777, 0o700);
            std::fs::set_permissions(&key, std::fs::Permissions::from_mode(0o640)).unwrap();
            assert!(readable_by_others(&key).unwrap());
        }
    }

    #[test]
    fn fat_drives() {
        for k in ["vfat", "msdos", "exfat", "fuseblk.exfat"] {
            assert!(is_fat(k), "{k}");
        }
        for k in ["ext4", "btrfs", "tmpfs", "apfs", "hfs", "ntfs3", "fuseblk", "zfs"] {
            assert!(!is_fat(k), "{k}");
        }
        let d = tempfile::tempdir().unwrap();
        assert!(keeps_private(d.path()), "the temp folder keeps files private");
        // A FAT or exFAT folder to try, when the test has one (CI mounts an image).
        if let Some(fat) = std::env::var_os("SZN_TEST_FAT_DIR") {
            assert!(!keeps_private(Path::new(&fat)), "{} is FAT or exFAT", Path::new(&fat).display());
        }
    }

    /// On Windows, an access list entry for everyone makes a file readable by others (as `icacls` sets it).
    #[cfg(windows)]
    #[test]
    fn everyone_can_read() {
        let d = tempfile::tempdir().unwrap();
        let key = d.path().join("k.key");
        create_new(&key).unwrap().write_all(b"secret").unwrap();
        assert!(!readable_by_others(&key).unwrap());
        let ok = std::process::Command::new("icacls").arg(&key).args(["/grant", "*S-1-1-0:R"]).status().unwrap();
        assert!(ok.success());
        assert!(readable_by_others(&key).unwrap());
    }
}
