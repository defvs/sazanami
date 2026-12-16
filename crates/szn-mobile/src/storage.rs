//! Android: the JNI entries of `SafBridge` (Kotlin, package `io.github.defvs.sazanami.storage`), which install the
//! folders the user granted into the node's file access (`szn_sys::vfs`, SPEC §10, User folders). Plain JNI entries,
//! like `context.rs`: the bridge's calls back into Kotlin need its class, kept from a thread of the app's.
//! docs/android/storage.md has the order of the calls at start.

#![allow(unsafe_code)]

use std::path::{Path, PathBuf};

use jni::errors::{Error, ThrowRuntimeExAndDefault};
use jni::objects::{JClass, JString};
use jni::strings::JNIString;
use jni::{Env, EnvUnowned, jni_str};
use szn_sys::vfs::{self, saf};

/// How a folder installed with a swap it could not finish is marked (`FolderGrants.RECOVERY`).
const RECOVERY: &str = "recovery: ";

fn string(env: &mut Env, s: &JString) -> Result<String, Error> {
    s.try_to_string(env)
}

/// `SafBridge.nativeInit()`: keeps the class for the node's threads and fences shared storage.
#[unsafe(no_mangle)]
pub extern "system" fn Java_io_github_defvs_sazanami_storage_SafBridge_nativeInit<'c>(
    mut unowned: EnvUnowned<'c>,
    class: JClass<'c>,
) {
    crate::log::init();
    unowned.with_env(|env| saf::android::init(env, &class)).resolve::<ThrowRuntimeExAndDefault>()
}

/// `SafBridge.nativeMount(path, tree, top, journals)`: installs a granted folder. Null when it is installed; else
/// why it is not, or [`RECOVERY`] and what could not be finished when it is installed all the same.
#[unsafe(no_mangle)]
pub extern "system" fn Java_io_github_defvs_sazanami_storage_SafBridge_nativeMount<'c>(
    mut unowned: EnvUnowned<'c>,
    _class: JClass<'c>,
    path: JString<'c>,
    tree: JString<'c>,
    top: JString<'c>,
    journals: JString<'c>,
) -> JString<'c> {
    unowned
        .with_env(|env| -> Result<JString<'c>, Error> {
            let (path, tree) = (string(env, &path)?, string(env, &tree)?);
            let (top, journals) = (string(env, &top)?, string(env, &journals)?);
            let provider = saf::android::Android::tree(&tree);
            let why = match saf::mount_tree(provider, PathBuf::from(&path), &top, PathBuf::from(journals)) {
                Ok(problems) if problems.is_empty() => {
                    tracing::info!("folder installed: {path}");
                    return Ok(JString::default());
                }
                Ok(problems) => format!("{RECOVERY}{}", problems.join("; ")),
                Err(e) => e.to_string(),
            };
            tracing::warn!("folder {path}: {why}");
            env.new_string(why)
        })
        .resolve::<ThrowRuntimeExAndDefault>()
}

/// `SafBridge.nativeUnmount(path)`: removes an installed folder.
#[unsafe(no_mangle)]
pub extern "system" fn Java_io_github_defvs_sazanami_storage_SafBridge_nativeUnmount<'c>(
    mut unowned: EnvUnowned<'c>,
    _class: JClass<'c>,
    path: JString<'c>,
) {
    unowned
        .with_env(|env| -> Result<(), Error> {
            let path = string(env, &path)?;
            vfs::unmount(Path::new(&path));
            Ok(())
        })
        .resolve::<ThrowRuntimeExAndDefault>()
}

/// `SafBridge.nativeMountPicked(uri, name)`: installs a document picked alone, read only; the path the node reads it
/// at. Throws `java.io.IOException` when it cannot be read.
#[unsafe(no_mangle)]
pub extern "system" fn Java_io_github_defvs_sazanami_storage_SafBridge_nativeMountPicked<'c>(
    mut unowned: EnvUnowned<'c>,
    _class: JClass<'c>,
    uri: JString<'c>,
    name: JString<'c>,
) -> JString<'c> {
    unowned
        .with_env(|env| -> Result<JString<'c>, Error> {
            let (uri, name) = (string(env, &uri)?, string(env, &name)?);
            match saf::mount_picked(saf::android::Android::single(), &uri, &name) {
                Ok(p) => env.new_string(p.to_string_lossy()),
                Err(e) => {
                    env.throw_new(jni_str!("java/io/IOException"), JNIString::from(e.to_string()))?;
                    Ok(JString::default())
                }
            }
        })
        .resolve::<ThrowRuntimeExAndDefault>()
}
