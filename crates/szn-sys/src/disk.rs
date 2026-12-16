//! Free disk space, and whether a folder is on a network file system (SPEC §10: the data folder must be local, as
//! SQLite's locking does not work over the network).

use std::io;
use std::path::Path;

/// Free bytes for unprivileged users on the volume holding `path`, which must exist: a user folder through
/// [`crate::vfs::free_space`].
pub fn free_space(path: &Path) -> io::Result<u64> {
    crate::vfs::free_space(path)
}

/// Free bytes for unprivileged users on the local file system holding `path`, which must exist.
pub(crate) fn local_free_space(path: &Path) -> io::Result<u64> {
    #[cfg(unix)]
    {
        let st = rustix::fs::statvfs(path)?;
        Ok(st.f_bavail.saturating_mul(st.f_frsize))
    }
    #[cfg(windows)]
    {
        crate::windows::free_space(path)
    }
}

/// The network file system `path` is on, named for a message, or `None` when it is local or cannot be told (a path
/// that does not exist).
///
/// Linux: the file system type of the longest mount point of `/proc/mounts` holding the path, among NFS, SMB/CIFS
/// and the FUSE network file systems. macOS: a file system without the `MNT_LOCAL` flag. Windows: a network drive
/// (a mapped drive letter or a `\\server\share` path).
pub fn network_fs(path: &Path) -> Option<String> {
    #[cfg(target_os = "linux")]
    {
        linux::fs_type(path).filter(|k| linux::is_network(k))
    }
    #[cfg(target_vendor = "apple")]
    {
        // <sys/mount.h>
        const MNT_LOCAL: u32 = 0x0000_1000;
        let st = rustix::fs::statfs(path).ok()?;
        if st.f_flags & MNT_LOCAL != 0 {
            return None;
        }
        fs_type(path)
    }
    #[cfg(windows)]
    {
        crate::windows::network_drive(path)
    }
    #[cfg(not(any(target_os = "linux", target_vendor = "apple", windows)))]
    {
        let _ = path;
        None
    }
}

/// The type of the file system holding `path`, as `/proc/mounts` (Linux) or `statfs` (macOS) names it; `None` when
/// it cannot be told.
#[cfg(any(target_os = "linux", target_vendor = "apple"))]
pub(crate) fn fs_type(path: &Path) -> Option<String> {
    #[cfg(target_os = "linux")]
    {
        linux::fs_type(path)
    }
    #[cfg(target_vendor = "apple")]
    {
        let st = rustix::fs::statfs(path).ok()?;
        let name: Vec<u8> = st.f_fstypename.iter().take_while(|&&c| c != 0).map(|&c| c as u8).collect();
        Some(String::from_utf8_lossy(&name).into_owned())
    }
}

#[cfg(target_os = "linux")]
mod linux {
    use std::path::{Path, PathBuf};

    /// File system types the data dir may not be on.
    const NETWORK: &[&str] = &[
        "nfs",
        "nfs4",
        "cifs",
        "smb3",
        "smbfs",
        "ncpfs",
        "afs",
        "coda",
        "davfs",
        "fuse.sshfs",
        "fuse.rclone",
        "fuse.s3fs",
        "fuse.gcsfuse",
        "fuse.goofys",
        "fuse.davfs2",
        "fuse.smbnetfs",
        "fuse.curlftpfs",
    ];

    /// The file system type of the mount holding `path`, from `/proc/mounts` (the longest mount point that is a
    /// prefix of the path). `None` when it cannot be told (no `/proc`, a path that does not exist).
    #[allow(clippy::disallowed_methods, reason = "the data folder and key files, and /proc")]
    pub fn fs_type(path: &Path) -> Option<String> {
        let path = path.canonicalize().ok()?;
        let mounts = std::fs::read_to_string("/proc/mounts").ok()?;
        let mut best: Option<(usize, String)> = None;
        for line in mounts.lines() {
            let mut f = line.split(' ');
            let (Some(_dev), Some(dir), Some(kind)) = (f.next(), f.next(), f.next()) else { continue };
            let dir = PathBuf::from(unescape(dir));
            if path.starts_with(&dir) {
                let len = dir.as_os_str().len();
                if best.as_ref().is_none_or(|(l, _)| len >= *l) {
                    best = Some((len, kind.to_owned()));
                }
            }
        }
        best.map(|(_, k)| k)
    }

    /// `/proc/mounts` writes space, tab, newline and backslash as `\ooo`.
    pub fn unescape(s: &str) -> String {
        let b = s.as_bytes();
        let mut out = Vec::with_capacity(b.len());
        let mut i = 0;
        while i < b.len() {
            if b[i] == b'\\' && i + 3 < b.len() && b[i + 1..i + 4].iter().all(|c| (b'0'..=b'7').contains(c)) {
                out.push((b[i + 1] - b'0') * 64 + (b[i + 2] - b'0') * 8 + (b[i + 3] - b'0'));
                i += 4;
            } else {
                out.push(b[i]);
                i += 1;
            }
        }
        String::from_utf8_lossy(&out).into_owned()
    }

    /// Whether a file system type is a network one the data dir may not be on.
    pub fn is_network(kind: &str) -> bool {
        NETWORK.contains(&kind) || kind.starts_with("nfs") || kind.starts_with("smb")
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn kinds() {
            assert!(is_network("nfs4"));
            assert!(is_network("cifs"));
            assert!(is_network("fuse.sshfs"));
            assert!(!is_network("ext4"));
            assert!(!is_network("btrfs"));
            assert!(!is_network("tmpfs"));
            assert_eq!(unescape("/mnt/a\\040b"), "/mnt/a b");
            assert_eq!(unescape("/x\\\\"), "/x\\\\");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn temp_dir() {
        let d = tempfile::tempdir().unwrap();
        assert_eq!(network_fs(d.path()), None);
        assert!(free_space(d.path()).unwrap() > 0);
    }
}
