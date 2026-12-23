fn main() {
    // macOS picks an app's look by the SDK it was linked against. Dial keeps
    // the one it has always had, also when built with a newer Xcode.
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        println!("cargo:rustc-link-arg-bins=-Wl,-platform_version,macos,14.0,14.0");
    }
    println!("cargo:rerun-if-changed=build.rs");
}
