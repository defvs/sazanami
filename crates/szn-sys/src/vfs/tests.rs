use std::io::{Seek, SeekFrom, Write};
#[cfg(unix)]
use std::sync::Mutex;

use super::*;

/// A backend serving a made-up folder (`/szn-vfs-test/<n>`) from a real one, counting its calls: what reaches it
/// went through the router. Mounts and fences are Android's (Unix paths), so these tests run on Unix only.
#[cfg(unix)]
struct Remap {
    virt: PathBuf,
    real: PathBuf,
    calls: Mutex<Vec<&'static str>>,
}

#[cfg(unix)]
impl Remap {
    fn real(&self, at: &Path) -> PathBuf {
        self.real.join(at.strip_prefix(&self.virt).expect("below the mount"))
    }
    fn note(&self, what: &'static str) {
        self.calls.lock().unwrap().push(what);
    }
}

#[cfg(unix)]
impl Backend for Remap {
    fn list(&self, dir: &Path) -> io::Result<Vec<Entry>> {
        self.note("list");
        Std.list(&self.real(dir))
    }
    fn metadata(&self, at: &Path) -> io::Result<Metadata> {
        self.note("metadata");
        Std.metadata(&self.real(at))
    }
    fn symlink_metadata(&self, at: &Path) -> io::Result<Metadata> {
        self.note("symlink_metadata");
        Std.symlink_metadata(&self.real(at))
    }
    fn open(&self, at: &Path) -> io::Result<File> {
        self.note("open");
        Std.open(&self.real(at))
    }
    fn open_rw(&self, at: &Path) -> io::Result<File> {
        self.note("open_rw");
        Std.open_rw(&self.real(at))
    }
    fn create_new(&self, at: &Path) -> io::Result<File> {
        self.note("create_new");
        Std.create_new(&self.real(at))
    }
    fn create_dir(&self, at: &Path) -> io::Result<()> {
        self.note("create_dir");
        Std.create_dir(&self.real(at))
    }
    fn create_private_dir(&self, at: &Path) -> io::Result<()> {
        self.note("create_private_dir");
        Std.create_private_dir(&self.real(at))
    }
    fn rename(&self, from: &Path, to: &Path) -> io::Result<()> {
        self.note("rename");
        Std.rename(&self.real(from), &self.real(to))
    }
    fn remove_file(&self, at: &Path) -> io::Result<()> {
        self.note("remove_file");
        Std.remove_file(&self.real(at))
    }
    fn remove_dir(&self, at: &Path) -> io::Result<()> {
        self.note("remove_dir");
        Std.remove_dir(&self.real(at))
    }
    fn remove_dir_all(&self, at: &Path) -> io::Result<()> {
        self.note("remove_dir_all");
        Std.remove_dir_all(&self.real(at))
    }
    fn copy_permissions(&self, _from: &Path, _to: &Path) -> io::Result<()> {
        self.note("copy_permissions");
        Ok(())
    }
    fn free_space(&self, at: &Path) -> io::Result<u64> {
        self.note("free_space");
        Std.free_space(&self.real(at))
    }
    fn canonical(&self, at: &Path) -> io::Result<PathBuf> {
        self.note("canonical");
        let p = absolute_lexical(at);
        Std.metadata(&self.real(&p))?;
        Ok(p)
    }
    fn watchable(&self, _at: &Path) -> bool {
        false
    }
    fn local_path(&self, _at: &Path) -> Option<PathBuf> {
        None
    }
}

#[cfg(unix)]
fn remap(name: &str) -> (tempfile::TempDir, Arc<Remap>) {
    let t = tempfile::tempdir().unwrap();
    let virt = PathBuf::from(format!("/szn-vfs-test/{name}"));
    let b = Arc::new(Remap { virt: virt.clone(), real: t.path().to_path_buf(), calls: Mutex::new(Vec::new()) });
    mount(virt, b.clone());
    (t, b)
}

#[test]
fn std_lists_with_metadata() {
    let t = tempfile::tempdir().unwrap();
    std::fs::write(t.path().join("a.flac"), b"12345").unwrap();
    std::fs::create_dir(t.path().join("Disc 1")).unwrap();
    let mut l = list(t.path()).unwrap();
    l.sort_by(|a, b| a.name.cmp(&b.name));
    assert_eq!(l.len(), 2);
    assert_eq!((l[0].name.to_str().unwrap(), l[0].kind), ("Disc 1", Kind::Dir));
    assert!(l[0].meta.as_ref().unwrap().is_dir());
    assert_eq!((l[1].name.to_str().unwrap(), l[1].kind), ("a.flac", Kind::File));
    let m = l[1].meta.as_ref().unwrap();
    assert_eq!(m.len(), 5);
    assert_eq!(*m, metadata(&t.path().join("a.flac")).unwrap());
    let real = std::fs::metadata(t.path().join("a.flac")).unwrap();
    assert_eq!(m.modified().unwrap(), real.modified().unwrap(), "full precision kept");
    assert!(m.mtime_ms() > 0);
    assert!(exists(t.path()) && is_dir(t.path()) && !is_file(t.path()));
    assert!(!exists(&t.path().join("none")));
    assert_eq!(metadata(&t.path().join("none")).unwrap_err().kind(), io::ErrorKind::NotFound);
    assert_eq!(local_path(t.path()).as_deref(), Some(t.path()));
    assert!(watchable(t.path()));
    assert!(free_space(t.path()).unwrap() > 0);
    // dunce: no `\\?\` prefix on Windows, as the desktop has always shown paths.
    assert_eq!(canonical(t.path()).unwrap(), dunce::canonicalize(t.path()).unwrap());
}

#[cfg(unix)]
#[test]
fn std_links() {
    let t = tempfile::tempdir().unwrap();
    std::fs::write(t.path().join("target"), b"abc").unwrap();
    std::os::unix::fs::symlink(t.path().join("target"), t.path().join("link")).unwrap();
    std::os::unix::fs::symlink(t.path().join("nowhere"), t.path().join("dangling")).unwrap();
    std::os::unix::fs::symlink(t.path(), t.path().join("dirlink")).unwrap();
    let l = list(t.path()).unwrap();
    let get = |n: &str| l.iter().find(|e| e.name == n).unwrap().clone();
    let link = get("link");
    assert_eq!(link.kind, Kind::Symlink);
    assert_eq!(link.meta.as_ref().map(|m| (m.kind(), m.len())), Some((Kind::File, 3)), "followed");
    assert!(get("dangling").meta.is_none());
    assert_eq!(get("dirlink").meta.unwrap().kind(), Kind::Dir);
    assert!(symlink_metadata(&t.path().join("link")).unwrap().is_symlink());
    assert!(metadata(&t.path().join("link")).unwrap().is_file());
    // Never written through.
    assert_eq!(create_new(&t.path().join("link")).unwrap_err().kind(), io::ErrorKind::AlreadyExists);
    assert!(create_new(&t.path().join("dangling")).is_err());
    assert!(!t.path().join("nowhere").exists());
}

#[test]
fn std_writes() {
    let t = tempfile::tempdir().unwrap();
    let d = t.path().join("a/b/c");
    create_dir_all(&d).unwrap();
    create_dir_all(&d).unwrap();
    assert_eq!(create_dir(&d).unwrap_err().kind(), io::ErrorKind::AlreadyExists);
    let s = t.path().join(".szn-x");
    create_private_dir(&s).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(std::fs::metadata(&s).unwrap().permissions().mode() & 0o777, 0o700);
    }
    let f = d.join("f");
    let mut w = create_new(&f).unwrap();
    w.write_all(b"hello world").unwrap();
    drop(w);
    assert_eq!(create_new(&f).unwrap_err().kind(), io::ErrorKind::AlreadyExists);
    let mut rw = open_rw(&f).unwrap();
    rw.seek(SeekFrom::Start(6)).unwrap();
    rw.write_all(b"WORLD").unwrap();
    drop(rw);
    assert_eq!(read(&f).unwrap(), b"hello WORLD", "not truncated");
    assert_eq!(read_to_string(&f).unwrap(), "hello WORLD");
    let g = d.join("g");
    std::fs::write(&g, b"old").unwrap();
    rename(&f, &g).unwrap();
    assert_eq!(read(&g).unwrap(), b"hello WORLD", "replaced");
    assert!(!exists(&f));
    copy_permissions(&g, &g).unwrap();
    remove_file(&g).unwrap();
    remove_dir(&d).unwrap();
    remove_dir_all(&t.path().join("a")).unwrap();
    assert!(!exists(&t.path().join("a")));
}

#[cfg(unix)]
#[test]
fn router_sends_paths_below_a_mount_to_its_backend() {
    let (t, b) = remap("router");
    std::fs::create_dir(t.path().join("Album")).unwrap();
    std::fs::write(t.path().join("Album/01.flac"), b"x").unwrap();
    let v = PathBuf::from("/szn-vfs-test/router");
    assert!(is_mounted(&v.join("Album")) && !is_mounted(Path::new("/szn-vfs-test/other")));
    assert!(mounted().contains(&v));
    assert_eq!(list(&v.join("Album")).unwrap()[0].name, "01.flac");
    assert_eq!(read(&v.join("Album/01.flac")).unwrap(), b"x");
    assert!(is_file(&v.join("Album/01.flac")));
    assert!(!watchable(&v) && local_path(&v).is_none());
    assert_eq!(canonical(&v.join("Album/../Album/./01.flac")).unwrap(), v.join("Album/01.flac"));
    rename(&v.join("Album/01.flac"), &v.join("Album/02.flac")).unwrap();
    create_dir_all(&v.join("New/Deep")).unwrap();
    create_dir_all(&v.join("New/Deep")).unwrap();
    assert!(t.path().join("New/Deep").is_dir());
    assert!(t.path().join("Album/02.flac").exists());
    // Across backends: refused as rename(2) across file systems.
    let other = tempfile::tempdir().unwrap();
    assert_eq!(
        rename(&v.join("Album/02.flac"), &other.path().join("x")).unwrap_err().kind(),
        io::ErrorKind::CrossesDevices
    );
    let calls = b.calls.lock().unwrap().clone();
    for c in ["list", "open", "metadata", "canonical", "rename", "create_dir"] {
        assert!(calls.contains(&c), "{c} in {calls:?}");
    }
    // A deeper mount takes the paths below it.
    let (t2, b2) = remap("router/Album");
    std::fs::write(t2.path().join("inner"), b"y").unwrap();
    assert_eq!(read(&v.join("Album/inner")).unwrap(), b"y");
    assert!(b2.calls.lock().unwrap().contains(&"open"));
    assert!(unmount(&v.join("Album")));
    assert!(unmount(&v));
    assert!(!unmount(&v));
    assert!(!is_mounted(&v.join("Album")));
}

#[cfg(unix)]
#[test]
fn fenced_paths_are_missing_unless_mounted() {
    let fence_root = PathBuf::from("/szn-vfs-test/fence");
    fence(fence_root.clone());
    let lost = fence_root.join("Music/Album/01.flac");
    for e in [metadata(&lost).unwrap_err(), list(&fence_root).unwrap_err(), create_dir_all(&lost).unwrap_err()] {
        assert_eq!(e.kind(), io::ErrorKind::NotFound);
        assert!(e.to_string().contains("pick the folder again"), "{e}");
    }
    assert!(!is_mounted(&lost) && !exists(&lost) && is_fenced(&lost));
    // A mounted folder below the fence works; `..` cannot leave it for a fenced path.
    let (t, _b) = remap("fence/Music");
    std::fs::create_dir(t.path().join("Album")).unwrap();
    std::fs::write(t.path().join("Album/01.flac"), b"x").unwrap();
    assert_eq!(read(&lost).unwrap(), b"x");
    assert!(!is_fenced(&lost));
    assert!(read(&fence_root.join("Music/../Other/01.flac")).is_err_and(|e| e.kind() == io::ErrorKind::NotFound));
    let tmp = tempfile::tempdir().unwrap();
    let e = rename(&lost, &fence_root.join("Other/01.flac")).unwrap_err();
    assert!(e.to_string().contains("Other"), "{e}");
    // Paths outside every fence still go to std::fs.
    std::fs::write(tmp.path().join("plain"), b"p").unwrap();
    assert_eq!(read(&tmp.path().join("plain")).unwrap(), b"p");
    assert!(!is_fenced(&tmp.path().join("plain")));
    assert!(unmount(&fence_root.join("Music")));
    assert!(read(&lost).is_err_and(|e| e.kind() == io::ErrorKind::NotFound) && is_fenced(&lost));
}

#[test]
fn lexical() {
    #[cfg(unix)]
    {
        assert_eq!(absolute_lexical(Path::new("/a/./b/../c")), PathBuf::from("/a/c"));
        assert_eq!(absolute_lexical(Path::new("/..")), PathBuf::from("/"));
    }
    assert!(absolute_lexical(Path::new("x")).is_absolute());
}
