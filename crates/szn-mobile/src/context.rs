//! Android: the app's context for `ndk-context`, through which hickory reads the system's DNS servers
//! (`ConnectivityManager`), as `szn_net::android` expects. The app calls `NativeContext.init(applicationContext)`
//! (Kotlin, package `io.github.defvs.sazanami.core`) once, before it starts the node; without it the node uses
//! public resolvers. This is a plain JNI entry because UniFFI's calls (through JNA) carry no JNI environment.

#![allow(unsafe_code)]

use std::sync::Once;

use jni::EnvUnowned;
use jni::objects::{JClass, JObject};

/// `NativeContext.init(context)`: hands the app's context and the JVM to `ndk-context`, once per process.
#[unsafe(no_mangle)]
pub extern "system" fn Java_io_github_defvs_sazanami_core_NativeContext_init<'c>(
    mut unowned: EnvUnowned<'c>,
    _class: JClass<'c>,
    context: JObject<'c>,
) {
    static ONCE: Once = Once::new();
    crate::log::init();
    let outcome = unowned.with_env(|env| -> Result<(), jni::errors::Error> {
        let mut done = Ok(());
        ONCE.call_once(|| {
            done = (|| {
                let vm = env.get_java_vm()?;
                let ctx = env.new_global_ref(&context)?.into_raw();
                // SAFETY: a valid JavaVM pointer for this process, and a global reference to the application
                // context that is never released (the context lives as long as the process).
                unsafe { ndk_context::initialize_android_context(vm.get_raw().cast(), ctx.cast()) };
                szn_net::android::android_context_ready();
                tracing::info!("the app's context is set: the node reads the system's DNS servers");
                Ok(())
            })();
        });
        done
    });
    outcome.resolve::<jni::errors::ThrowRuntimeExAndDefault>()
}
