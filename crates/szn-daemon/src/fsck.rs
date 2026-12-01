//! The data dir must be on a local file system (SPEC §10): SQLite's locking does not work over network file systems.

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

/// The file system type of the mount holding `path`, from `/proc/mounts` (the longest mount point that is a prefix of
/// the path). `None` when it cannot be told (no `/proc`, a path that does not exist).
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
fn unescape(s: &str) -> String {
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

/// Refuses a data dir on a network file system.
pub fn check_local(path: &Path) -> anyhow::Result<()> {
    if let Some(kind) = fs_type(path)
        && is_network(&kind)
    {
        anyhow::bail!(
            "the data folder {} is on a network file system ({kind}); it must be on a local disk (SQLite's locking \
             does not work over the network). Use --data-dir to pick another folder.",
            path.display()
        );
    }
    Ok(())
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

    #[test]
    fn temp_dir_is_local() {
        let d = tempfile::tempdir().unwrap();
        check_local(d.path()).unwrap();
    }
}
