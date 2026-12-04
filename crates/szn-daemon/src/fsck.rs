//! The data dir must be on a local file system (SPEC §10): SQLite's locking does not work over network file systems.

use std::path::Path;

/// Refuses a data dir on a network file system.
pub fn check_local(path: &Path) -> anyhow::Result<()> {
    if let Some(kind) = szn_sys::disk::network_fs(path) {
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
    fn temp_dir_is_local() {
        let d = tempfile::tempdir().unwrap();
        check_local(d.path()).unwrap();
    }
}
