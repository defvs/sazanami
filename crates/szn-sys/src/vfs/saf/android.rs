//! The provider on Android: the app's `SafBridge` (Kotlin, `io.github.defvs.sazanami.storage`), which makes the
//! `DocumentsContract` and `ContentResolver` calls and hands back plain values and file descriptors. Called from any
//! of the node's threads: each is attached to the Java VM once, and the class is the one [`init`] kept, since a
//! thread the app did not start cannot look up the app's classes.

#![allow(unsafe_code)]

use std::fs::File;
use std::io;
use std::os::fd::{FromRawFd, OwnedFd};
use std::sync::OnceLock;

use jni::errors::Error as JniError;
use jni::objects::{JClass, JObject, JObjectArray, JString, JValue};
use jni::refs::Global;
use jni::{Env, JavaVM, jni_sig, jni_str};

use super::{Doc, Mode, Provider};

static BRIDGE: OnceLock<Global<JClass<'static>>> = OnceLock::new();

/// Keeps the bridge class, from `SafBridge.nativeInit` (a thread of the app's), and fences shared storage: from
/// here, paths there are reached only through the folders the user granted ([`crate::vfs::fence`]).
pub fn init(env: &mut Env, class: &JClass) -> Result<(), JniError> {
    if BRIDGE.get().is_none() {
        let g = env.new_global_ref(class)?;
        let _ = BRIDGE.set(g);
    }
    for root in ["/storage", "/sdcard", "/mnt/media_rw"] {
        crate::vfs::fence(root.into());
    }
    Ok(())
}

/// The documents of one folder grant (`tree`: its tree URI), or, with no tree, documents picked alone (their IDs
/// are then their URIs).
pub struct Android {
    tree: String,
}

impl Android {
    /// The documents below a granted folder.
    pub fn tree(uri: &str) -> Self {
        Android { tree: uri.to_owned() }
    }

    /// Documents picked alone.
    pub fn single() -> Self {
        Android { tree: String::new() }
    }
}

/// A Java exception as an I/O error, by its class (`SafBridge`'s doc lists them).
fn to_io(e: JniError) -> io::Error {
    match e {
        JniError::CaughtJavaException { name, msg, .. } => {
            let kind = match name.as_str() {
                "java.io.FileNotFoundException" => io::ErrorKind::NotFound,
                "java.lang.IllegalStateException" if msg.contains("Already exists") => io::ErrorKind::AlreadyExists,
                "java.lang.SecurityException" => io::ErrorKind::PermissionDenied,
                "java.lang.UnsupportedOperationException" => io::ErrorKind::Unsupported,
                _ => io::ErrorKind::Other,
            };
            let short = name.rsplit('.').next().unwrap_or(&name).to_owned();
            io::Error::new(kind, if msg.is_empty() { short } else { msg })
        }
        e => io::Error::other(format!("storage call: {e}")),
    }
}

/// Runs `f` with this thread attached and the bridge class.
fn call<T>(f: impl FnOnce(&mut Env, &JClass) -> Result<T, JniError>) -> io::Result<T> {
    let class = BRIDGE.get().ok_or_else(|| io::Error::other("storage is not set up"))?;
    let vm = JavaVM::singleton().map_err(to_io)?;
    vm.attach_current_thread(|env| f(env, class)).map_err(to_io)
}

fn string(env: &mut Env, o: JObject) -> Result<Option<String>, JniError> {
    if o.is_null() {
        return Ok(None);
    }
    let s = env.cast_local::<JString>(o)?;
    s.try_to_string(env).map(Some)
}

/// Five values per document: ID, name, `d` or `f`, size, modification time (decimal, or null).
fn docs(env: &mut Env, o: JObject) -> Result<Vec<Doc>, JniError> {
    let a = env.cast_local::<JObjectArray<JString>>(o)?;
    let n = a.len(env)?;
    let mut vals = Vec::with_capacity(n);
    for i in 0..n {
        let e = a.get_element(env, i)?;
        vals.push(string(env, e.into())?);
    }
    Ok(vals
        .as_chunks::<5>()
        .0
        .iter()
        .filter_map(|c| {
            let num = |v: &Option<String>| v.as_deref().and_then(|s| s.parse::<i64>().ok());
            Some(Doc {
                id: c[0].clone()?,
                name: c[1].clone()?,
                dir: c[2].as_deref() == Some("d"),
                len: num(&c[3]).unwrap_or(0).max(0) as u64,
                // Providers give 0 for "unknown".
                mtime_ms: num(&c[4]).filter(|&t| t > 0).map(|t| t as u64),
            })
        })
        .collect())
}

impl Android {
    fn strings<T>(
        &self,
        name: &'static jni::strings::JNIStr,
        sig: jni::signature::MethodSignature<'static, 'static>,
        args: &[&str],
        bools: &[bool],
        out: impl FnOnce(&mut Env, jni::objects::JValueOwned) -> Result<T, JniError>,
    ) -> io::Result<T> {
        call(|env, class| {
            let mut js = Vec::with_capacity(args.len() + 1);
            js.push(env.new_string(&self.tree)?);
            for a in args {
                js.push(env.new_string(a)?);
            }
            let mut vals: Vec<JValue> = js.iter().map(JValue::from).collect();
            // The only boolean argument is `create`'s `dir`, after its parent.
            for &b in bools {
                vals.insert(2, JValue::Bool(b));
            }
            let r = env.call_static_method(class, name, &sig, &vals)?;
            out(env, r)
        })
    }
}

impl Provider for Android {
    fn children(&self, dir: &str) -> io::Result<Vec<Doc>> {
        let sig = jni_sig!("(Ljava/lang/String;Ljava/lang/String;)[Ljava/lang/String;");
        self.strings(jni_str!("children"), sig, &[dir], &[], |env, r| docs(env, r.l()?))
    }

    fn stat(&self, id: &str) -> io::Result<Doc> {
        let sig = jni_sig!("(Ljava/lang/String;Ljava/lang/String;)[Ljava/lang/String;");
        let mut d = self.strings(jni_str!("stat"), sig, &[id], &[], |env, r| docs(env, r.l()?))?;
        d.pop().ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, format!("no document {id}")))
    }

    fn open(&self, id: &str, mode: Mode) -> io::Result<File> {
        let sig = jni_sig!("(Ljava/lang/String;Ljava/lang/String;Ljava/lang/String;)I");
        let fd = self.strings(jni_str!("open"), sig, &[id, mode.as_str()], &[], |_, r| r.i())?;
        if fd < 0 {
            return Err(io::Error::other(format!("cannot open {id}")));
        }
        // SAFETY: the bridge detached this descriptor from its ParcelFileDescriptor (`detachFd`) and keeps no
        // reference to it: from here the File is its only owner and closes it.
        Ok(File::from(unsafe { OwnedFd::from_raw_fd(fd) }))
    }

    fn create(&self, parent: &str, dir: bool, name: &str) -> io::Result<String> {
        let sig = jni_sig!("(Ljava/lang/String;Ljava/lang/String;ZLjava/lang/String;)Ljava/lang/String;");
        self.strings(jni_str!("create"), sig, &[parent, name], &[dir], |env, r| string(env, r.l()?))?
            .ok_or_else(|| io::Error::other(format!("cannot create {name}")))
    }

    fn rename(&self, id: &str, name: &str) -> io::Result<String> {
        let sig = jni_sig!("(Ljava/lang/String;Ljava/lang/String;Ljava/lang/String;)Ljava/lang/String;");
        self.strings(jni_str!("rename"), sig, &[id, name], &[], |env, r| string(env, r.l()?))?
            .ok_or_else(|| io::Error::other(format!("cannot rename {id}")))
    }

    fn move_to(&self, id: &str, from: &str, to: &str) -> io::Result<String> {
        let sig = jni_sig!(
            "(Ljava/lang/String;Ljava/lang/String;Ljava/lang/String;Ljava/lang/String;)Ljava/lang/String;"
        );
        self.strings(jni_str!("move"), sig, &[id, from, to], &[], |env, r| string(env, r.l()?))?
            .ok_or_else(|| io::Error::other(format!("cannot move {id}")))
    }

    fn delete(&self, id: &str) -> io::Result<()> {
        let sig = jni_sig!("(Ljava/lang/String;Ljava/lang/String;)V");
        self.strings(jni_str!("delete"), sig, &[id], &[], |_, r| r.v())
    }
}
