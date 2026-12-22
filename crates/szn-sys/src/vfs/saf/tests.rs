use std::io::{Read, Write};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;

use super::fake::{DirProvider, Fault};
use super::*;
use crate::vfs;

/// A granted `Music` folder: the volume `fake` in a temporary folder, mounted at `/szn-saf-test/<name>/Music`.
struct Tree {
    _tmp: tempfile::TempDir,
    /// The volume's real folder.
    real: PathBuf,
    /// The mounted path of `Music`.
    music: PathBuf,
    journals: PathBuf,
    provider: Arc<DirProvider>,
}

impl Tree {
    fn new(name: &str) -> Tree {
        let tmp = tempfile::tempdir().unwrap();
        let real = tmp.path().join("volume");
        std::fs::create_dir_all(real.join("Music")).unwrap();
        let journals = tmp.path().join("data/tmp/swaps");
        let provider = Arc::new(DirProvider::new("fake", &real));
        let music = PathBuf::from(format!("/szn-saf-test/{name}/Music"));
        let t = Tree { _tmp: tmp, real, music, journals, provider };
        t.mount();
        t
    }

    fn saf(&self) -> io::Result<Saf<Arc<DirProvider>>> {
        Saf::new(self.provider.clone(), self.music.clone(), "fake:Music".into(), self.journals.clone())
    }

    fn mount(&self) -> Arc<Saf<Arc<DirProvider>>> {
        let s = Arc::new(self.saf().unwrap());
        vfs::mount(self.music.clone(), s.clone());
        s
    }

    fn real(&self, rel: &str) -> PathBuf {
        self.real.join("Music").join(rel)
    }

    /// The names in a real folder, sorted.
    fn names(&self, rel: &str) -> Vec<String> {
        let mut v: Vec<String> = std::fs::read_dir(self.real(rel))
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        v.sort();
        v
    }

    fn journals(&self) -> usize {
        std::fs::read_dir(&self.journals).map_or(0, |d| d.count())
    }
}

impl Drop for Tree {
    fn drop(&mut self) {
        vfs::unmount(&self.music);
    }
}

#[test]
fn ids_from_paths() {
    let t = Tree::new("ids");
    let s = t.saf().unwrap();
    assert_eq!(s.id(&t.music).unwrap(), "fake:Music");
    assert_eq!(s.id(&t.music.join("A/b c.flac")).unwrap(), "fake:Music/A/b c.flac");
    assert_eq!(s.id(&t.music.join("A/../B/./x")).unwrap(), "fake:Music/B/x");
    assert_eq!(s.id(Path::new("/elsewhere/x")).unwrap_err().kind(), io::ErrorKind::PermissionDenied);
    assert_eq!(s.id(&t.music.join("../Other")).unwrap_err().kind(), io::ErrorKind::PermissionDenied);
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        let bad = t.music.join(std::ffi::OsStr::from_bytes(b"\xff.flac"));
        assert_eq!(s.id(&bad).unwrap_err().kind(), io::ErrorKind::InvalidInput);
    }
    assert_eq!(child_id("1A2B-3C4D:", "Music"), "1A2B-3C4D:Music");
    assert_eq!(child_id("primary:Music", "a"), "primary:Music/a");
    // A grant whose folder is gone cannot be mounted.
    let gone = Saf::new(t.provider.clone(), t.music.clone(), "fake:Nothing".into(), t.journals.clone());
    assert_eq!(gone.err().unwrap().kind(), io::ErrorKind::NotFound);
}

#[test]
fn reads_and_lists_through_the_provider() {
    let t = Tree::new("reads");
    std::fs::create_dir(t.real("Album")).unwrap();
    std::fs::write(t.real("Album/01.flac"), b"0123456789").unwrap();
    let album = t.music.join("Album");
    let l = vfs::list(&album).unwrap();
    assert_eq!(l.len(), 1);
    assert_eq!((l[0].name.to_str().unwrap(), l[0].kind), ("01.flac", Kind::File));
    let m = l[0].meta.clone().unwrap();
    assert_eq!(m.len(), 10);
    let real = std::fs::metadata(t.real("Album/01.flac")).unwrap();
    assert_eq!(
        m.mtime_ms(),
        real.modified().unwrap().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis() as u64
    );
    assert_eq!(vfs::metadata(&album.join("01.flac")).unwrap(), m);
    assert!(vfs::is_dir(&album) && vfs::is_file(&album.join("01.flac")));
    assert!(!vfs::exists(&album.join("02.flac")));
    assert_eq!(vfs::metadata(&album.join("02.flac")).unwrap_err().kind(), io::ErrorKind::NotFound);
    assert_eq!(vfs::read(&album.join("01.flac")).unwrap(), b"0123456789");
    let mut f = vfs::open(&album.join("01.flac")).unwrap();
    use std::io::{Seek, SeekFrom};
    f.seek(SeekFrom::Start(5)).unwrap();
    let mut s = String::new();
    f.read_to_string(&mut s).unwrap();
    assert_eq!(s, "56789");
    assert!(vfs::open(&album).is_err(), "a folder is not opened");
    assert!(!vfs::watchable(&album) && vfs::local_path(&album).is_none());
    assert_eq!(vfs::canonical(&album.join("../Album/01.flac")).unwrap(), album.join("01.flac"));
    assert!(vfs::canonical(&album.join("none")).is_err());
    // One child query for the listing, nothing per file.
    let before = t.provider.calls();
    vfs::list(&album).unwrap();
    let after = t.provider.calls();
    assert_eq!(after["children"], before["children"] + 1);
    assert_eq!(after.get("stat"), before.get("stat"));
}

#[test]
fn creates_checked_and_never_renamed() {
    let t = Tree::new("creates");
    let d = t.music.join("New/Deep");
    vfs::create_dir_all(&d).unwrap();
    vfs::create_dir_all(&d).unwrap();
    assert!(t.real("New/Deep").is_dir());
    assert_eq!(vfs::create_dir(&d).unwrap_err().kind(), io::ErrorKind::AlreadyExists);
    let f = d.join("a.flac");
    let mut w = vfs::create_new(&f).unwrap();
    w.write_all(b"hello").unwrap();
    drop(w);
    assert_eq!(std::fs::read(t.real("New/Deep/a.flac")).unwrap(), b"hello");
    // Taken, also by case: the provider's `a (1).flac` is deleted again.
    assert_eq!(vfs::create_new(&f).unwrap_err().kind(), io::ErrorKind::AlreadyExists);
    assert_eq!(vfs::create_new(&d.join("A.FLAC")).unwrap_err().kind(), io::ErrorKind::AlreadyExists);
    assert_eq!(vfs::create_dir(&d.join("A.flac")).unwrap_err().kind(), io::ErrorKind::AlreadyExists);
    assert_eq!(t.names("New/Deep"), ["a.flac"]);
    // Read and write without truncating.
    let mut rw = vfs::open_rw(&f).unwrap();
    rw.write_all(b"J").unwrap();
    drop(rw);
    assert_eq!(vfs::read(&f).unwrap(), b"Jello");
    // The staging folder holds `.nomedia`.
    let staging = crate::staging::new_dir(&t.music).unwrap();
    let name = staging.file_name().unwrap().to_str().unwrap().to_owned();
    assert_eq!(t.names(&name), [".nomedia"]);
    // A name the provider would change is refused, not changed.
    assert_eq!(vfs::create_new(&d.join("what?.flac")).unwrap_err().kind(), io::ErrorKind::AlreadyExists);
    assert_eq!(t.names("New/Deep"), ["a.flac"]);
    // Removing.
    assert_eq!(vfs::remove_dir(&t.music.join("New")).unwrap_err().kind(), io::ErrorKind::DirectoryNotEmpty);
    assert_eq!(vfs::remove_file(&d).unwrap_err().kind(), io::ErrorKind::IsADirectory);
    assert_eq!(vfs::remove_dir_all(&f).unwrap_err().kind(), io::ErrorKind::NotADirectory);
    vfs::remove_file(&f).unwrap();
    vfs::remove_dir(&d).unwrap();
    vfs::remove_dir_all(&t.music.join("New")).unwrap();
    vfs::remove_dir_all(&staging).unwrap();
    assert!(t.names("").is_empty());
    assert_eq!(vfs::create_dir(&t.music).unwrap_err().kind(), io::ErrorKind::PermissionDenied);
}

#[test]
fn renames_and_moves() {
    let t = Tree::new("renames");
    std::fs::create_dir_all(t.real("A")).unwrap();
    std::fs::create_dir_all(t.real("B")).unwrap();
    std::fs::write(t.real("A/x"), b"x").unwrap();
    let (a, b) = (t.music.join("A"), t.music.join("B"));
    // In one folder.
    vfs::rename(&a.join("x"), &a.join("y")).unwrap();
    assert_eq!(t.names("A"), ["y"]);
    // To another folder, same name, then another name.
    vfs::rename(&a.join("y"), &b.join("y")).unwrap();
    vfs::rename(&b.join("y"), &a.join("z.flac")).unwrap();
    assert!(t.names("B").is_empty());
    assert_eq!(t.names("A"), ["z.flac"]);
    // A case-only rename is the same file under its new name.
    vfs::rename(&a.join("z.flac"), &a.join("Z.flac")).unwrap();
    assert_eq!(t.names("A"), ["Z.flac"]);
    assert_eq!(vfs::read(&a.join("Z.flac")).unwrap(), b"x");
    // A folder moves too.
    vfs::rename(&a, &b.join("A2")).unwrap();
    assert_eq!(t.names("B/A2"), ["Z.flac"]);
    // Nothing to move, or a folder in the way.
    assert_eq!(vfs::rename(&b.join("none"), &b.join("x")).unwrap_err().kind(), io::ErrorKind::NotFound);
    std::fs::write(t.real("B/f"), b"f").unwrap();
    assert_eq!(vfs::rename(&b.join("f"), &b.join("A2")).unwrap_err().kind(), io::ErrorKind::IsADirectory);
    assert_eq!(vfs::rename(&b.join("A2"), &b.join("f")).unwrap_err().kind(), io::ErrorKind::NotADirectory);
    // Out of the grant: refused, as rename(2) across file systems.
    let other = tempfile::tempdir().unwrap();
    assert_eq!(vfs::rename(&b.join("f"), &other.path().join("f")).unwrap_err().kind(), io::ErrorKind::CrossesDevices);
    assert_eq!(t.journals(), 0);
}

#[test]
fn renames_without_replacing() {
    let t = Tree::new("rename-new");
    std::fs::create_dir_all(t.real("Album")).unwrap();
    std::fs::write(t.real("Album/01.flac"), b"old").unwrap();
    let album = t.music.join("Album");
    let staging = crate::staging::new_dir(&t.music).unwrap();
    let mut w = crate::staging::create_new(&staging.join("0.part")).unwrap();
    w.write_all(b"new").unwrap();
    drop(w);
    // A name taken, also by case (looked at first, or found taken by the move): both stay as they were.
    for to in ["01.flac", "01.FLAC"] {
        let e = vfs::rename_new(&staging.join("0.part"), &album.join(to)).unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::AlreadyExists, "{to}: {e}");
        assert_eq!(t.names("Album"), ["01.flac"], "{to}");
        assert_eq!(std::fs::read(t.real("Album/01.flac")).unwrap(), b"old", "{to}");
        assert_eq!(vfs::read(&staging.join("0.part")).unwrap(), b"new", "{to}");
    }
    // A new name: moved, from another folder and in one folder.
    vfs::rename_new(&staging.join("0.part"), &album.join("02.flac")).unwrap();
    vfs::rename_new(&album.join("02.flac"), &album.join("03.flac")).unwrap();
    assert_eq!(t.names("Album"), ["01.flac", "03.flac"]);
    assert_eq!(std::fs::read(t.real("Album/03.flac")).unwrap(), b"new");
    let e = vfs::rename_new(&album.join("03.flac"), &album.join("01.flac")).unwrap_err();
    assert_eq!(e.kind(), io::ErrorKind::AlreadyExists);
    assert_eq!(t.names("Album"), ["01.flac", "03.flac"]);
    assert_eq!(
        vfs::rename_new(&album.join("none"), &album.join("04.flac")).unwrap_err().kind(),
        io::ErrorKind::NotFound
    );
    vfs::remove_dir_all(&staging).unwrap();
    assert_eq!(t.journals(), 0);
}

#[test]
fn replaces_by_a_swap() {
    let t = Tree::new("swap");
    std::fs::create_dir_all(t.real("Album")).unwrap();
    std::fs::write(t.real("Album/01.flac"), b"old").unwrap();
    let album = t.music.join("Album");
    // Beside it (a tag fix's copy).
    std::fs::write(t.real("Album/.01.flac.abc.szn-tmp"), b"new").unwrap();
    vfs::rename(&album.join(".01.flac.abc.szn-tmp"), &album.join("01.flac")).unwrap();
    assert_eq!(t.names("Album"), ["01.flac"]);
    assert_eq!(std::fs::read(t.real("Album/01.flac")).unwrap(), b"new");
    // From a staging folder (a rebuild with "replace").
    let staging = crate::staging::new_dir(&t.music).unwrap();
    let mut w = crate::staging::create_new(&staging.join("0.part")).unwrap();
    w.write_all(b"newer").unwrap();
    drop(w);
    vfs::rename(&staging.join("0.part"), &album.join("01.flac")).unwrap();
    assert_eq!(std::fs::read(t.real("Album/01.flac")).unwrap(), b"newer");
    assert_eq!(t.names("Album"), ["01.flac"]);
    assert_eq!(vfs::list(&staging).unwrap().len(), 1, "only .nomedia left");
    vfs::remove_dir_all(&staging).unwrap();
    assert_eq!(t.journals(), 0);
}

/// Runs `f`, which the provider's injected crash stops in the middle.
fn crash(f: impl FnOnce()) {
    let hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(|_| {}));
    let r = catch_unwind(AssertUnwindSafe(f));
    std::panic::set_hook(hook);
    assert!(r.is_err(), "the crash happened");
}

#[test]
fn a_swap_cut_short_is_finished_at_the_next_mount() {
    for (nth, what) in [(1, "before the old file is aside"), (2, "with the old file aside")] {
        let t = Tree::new(&format!("crash{nth}"));
        std::fs::create_dir_all(t.real("Album")).unwrap();
        std::fs::write(t.real("Album/01.flac"), b"old").unwrap();
        std::fs::write(t.real("Album/.01.flac.x.szn-tmp"), b"new").unwrap();
        let album = t.music.join("Album");
        t.provider.inject("rename", nth, Fault::Panic);
        crash(|| {
            let _ = vfs::rename(&album.join(".01.flac.x.szn-tmp"), &album.join("01.flac"));
        });
        assert_eq!(t.journals(), 1, "{what}");
        // The app starts again: the folder is mounted again.
        let s = t.mount();
        assert!(s.recovery_errors().is_empty(), "{what}: {:?}", s.recovery_errors());
        assert_eq!(t.names("Album"), ["01.flac"], "{what}");
        assert_eq!(std::fs::read(t.real("Album/01.flac")).unwrap(), b"new", "{what}");
        assert_eq!(t.journals(), 0, "{what}");
    }
}

#[test]
fn a_swap_from_another_folder_cut_short_is_finished_or_left() {
    // (op, nth, the new bytes in place after the next mount)
    for (op, nth, done) in [("rename", 1, false), ("move_to", 1, false), ("rename", 2, true), ("rename", 3, true)] {
        let what = format!("{op} {nth}");
        let t = Tree::new(&format!("crash-{op}{nth}"));
        std::fs::create_dir_all(t.real("Album/.szn-stage")).unwrap();
        std::fs::write(t.real("Album/01.flac"), b"old").unwrap();
        std::fs::write(t.real("Album/.szn-stage/1.part"), b"new").unwrap();
        let album = t.music.join("Album");
        t.provider.inject(op, nth, Fault::Panic);
        crash(|| {
            let _ = vfs::rename(&album.join(".szn-stage/1.part"), &album.join("01.flac"));
        });
        assert_eq!(t.journals(), 1, "{what}");
        let s = t.mount();
        assert!(s.recovery_errors().is_empty(), "{what}: {:?}", s.recovery_errors());
        assert_eq!(t.names("Album"), [".szn-stage", "01.flac"], "{what}");
        let now = std::fs::read(t.real("Album/01.flac")).unwrap();
        assert_eq!(now, if done { &b"new"[..] } else { &b"old"[..] }, "{what}");
        assert_eq!(t.journals(), 0, "{what}");
    }
}

#[test]
fn a_swap_whose_new_file_is_gone_is_undone() {
    let t = Tree::new("undo");
    std::fs::create_dir_all(t.real("Album")).unwrap();
    std::fs::write(t.real("Album/01.flac"), b"old").unwrap();
    std::fs::write(t.real("Album/.01.flac.x.szn-tmp"), b"new").unwrap();
    let album = t.music.join("Album");
    t.provider.inject("rename", 2, Fault::Panic);
    crash(|| {
        let _ = vfs::rename(&album.join(".01.flac.x.szn-tmp"), &album.join("01.flac"));
    });
    std::fs::remove_file(t.real("Album/.01.flac.x.szn-tmp")).unwrap();
    t.mount();
    assert_eq!(t.names("Album"), ["01.flac"]);
    assert_eq!(std::fs::read(t.real("Album/01.flac")).unwrap(), b"old");
    assert_eq!(t.journals(), 0);
    // A journal for another folder is left for that folder's mount.
    let other = Swap { folder: "/szn-saf-test/elsewhere".into(), name: "a".into(), aside: "b".into(), new: "c".into() };
    write_journal(&t.journals, &other, "0123").unwrap();
    t.mount();
    assert_eq!(t.journals(), 1);
    assert_eq!(Swap::decode(&other.encode()), Some(other));
}

#[test]
fn a_swap_that_fails_leaves_the_old_file() {
    let t = Tree::new("fail");
    std::fs::create_dir_all(t.real("Album")).unwrap();
    std::fs::write(t.real("Album/01.flac"), b"old").unwrap();
    std::fs::write(t.real("Album/.01.flac.x.szn-tmp"), b"new").unwrap();
    let album = t.music.join("Album");
    t.provider.inject("rename", 2, Fault::Fail);
    assert!(vfs::rename(&album.join(".01.flac.x.szn-tmp"), &album.join("01.flac")).is_err());
    assert_eq!(t.names("Album"), [".01.flac.x.szn-tmp", "01.flac"]);
    assert_eq!(std::fs::read(t.real("Album/01.flac")).unwrap(), b"old");
    assert_eq!(t.journals(), 0);
}

#[cfg(unix)]
#[test]
fn free_space_through_a_probe_file() {
    let t = Tree::new("free");
    std::fs::create_dir_all(t.real("Album")).unwrap();
    std::fs::write(t.real("Album/01.flac"), b"x").unwrap();
    let n = vfs::free_space(&t.music.join("Album")).unwrap();
    assert!(n > 0);
    assert!(vfs::free_space(&t.music.join("Album/01.flac")).unwrap() > 0);
    assert_eq!(t.names("Album"), ["01.flac"], "the probe is gone");
    assert!(vfs::free_space(&t.music.join("none")).is_err());
}

#[test]
fn a_document_picked_alone_is_read_only() {
    let t = Tree::new("picked");
    std::fs::write(t.real("rip.zip"), b"PK zip").unwrap();
    let path = mount_picked(t.provider.clone(), &t.provider.id_of("Music/rip.zip"), "Some rip.zip").unwrap();
    assert!(path.starts_with(PICKED) && path.ends_with("Some rip.zip"));
    let dir = path.parent().unwrap();
    assert_eq!(vfs::read(&path).unwrap(), b"PK zip");
    assert_eq!(vfs::metadata(&path).unwrap().len(), 6);
    assert!(vfs::is_dir(dir));
    let names: Vec<_> = vfs::list(dir).unwrap().into_iter().map(|e| e.name).collect();
    assert_eq!(names, ["Some rip.zip"]);
    for e in [
        vfs::create_new(&dir.join(".x.szn-tmp")).unwrap_err(),
        vfs::rename(&path, &dir.join("other.zip")).unwrap_err(),
        vfs::remove_file(&path).unwrap_err(),
        vfs::open_rw(&path).unwrap_err(),
    ] {
        assert_eq!(e.kind(), io::ErrorKind::PermissionDenied, "{e}");
        assert!(e.to_string().contains("picked alone"), "{e}");
    }
    assert_eq!(vfs::metadata(&dir.join("other")).unwrap_err().kind(), io::ErrorKind::NotFound);
    assert!(mount_picked(t.provider.clone(), &t.provider.id_of("Music/none.zip"), "none.zip").is_err());
    assert!(mount_picked(t.provider.clone(), &t.provider.id_of("Music/rip.zip"), "../x").is_err());
    assert!(vfs::unmount(dir));
}

#[test]
fn a_folder_is_mounted_with_what_could_not_be_finished() {
    let t = Tree::new("mount");
    std::fs::create_dir_all(t.real("Album")).unwrap();
    std::fs::write(t.real("Album/01.flac"), b"old").unwrap();
    // A swap whose old file went aside and whose new file is gone, and the name taken again since: left as it is.
    let swap = Swap {
        folder: t.music.join("Album"),
        name: "01.flac".into(),
        aside: ".szn-old-0123456789abcdef".into(),
        new: ".szn-new-0123456789abcdef".into(),
    };
    std::fs::write(t.real("Album/.szn-old-0123456789abcdef"), b"older").unwrap();
    std::fs::write(t.real("Album/.szn-new-0123456789abcdef"), b"new").unwrap();
    write_journal(&t.journals, &swap, "0123456789abcdef").unwrap();
    let problems = mount_tree(t.provider.clone(), t.music.clone(), "fake:Music", t.journals.clone()).unwrap();
    assert_eq!(problems.len(), 1, "{problems:?}");
    assert!(problems[0].contains("01.flac"), "{problems:?}");
    assert_eq!(t.journals(), 1, "kept for a later try");
    assert_eq!(vfs::read(&t.music.join("Album/01.flac")).unwrap(), b"old");
    // Not a folder: refused.
    assert!(
        mount_tree(t.provider.clone(), t.music.join("Album/01.flac"), "fake:Music/Album/01.flac", t.journals.clone())
            .is_err()
    );
}
