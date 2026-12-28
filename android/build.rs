//! Gives `libturu_android.so` a GNU build ID, which the NDK's linker leaves out unless asked. Android's
//! tombstones name the library by it, and Sentry finds the symbols of a crash read from one by it
//! (docs/ANDROID.md, "Sent to Sentry"); without it those crashes had no names and shared one issue.

fn main() {
    println!("cargo::rerun-if-changed=build.rs");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("android") {
        println!("cargo::rustc-link-arg-cdylib=-Wl,--build-id=sha1");
    }
}
