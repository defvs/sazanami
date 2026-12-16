//! UniFFI's bindings generator, for the Android app's build: `uniffi-bindgen generate --library
//! <libszn_mobile.so> --language kotlin --out-dir <dir>` writes the Kotlin of szn-mobile's exports. Its own crate,
//! so the app's native library is built without the generator.

fn main() {
    uniffi::uniffi_bindgen_main()
}
