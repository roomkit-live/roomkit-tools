//! The Python package also runs on macOS versions predating `ScreenCaptureKit`.
fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        // The capture entry point checks macOS 14 before touching this framework.
        println!("cargo:rustc-cdylib-link-arg=-Wl,-weak_framework,ScreenCaptureKit");
    }
}
