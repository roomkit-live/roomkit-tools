// Cargo's default macOS deployment target can predate Swift concurrency.
// The platform crate's rpath does not propagate to our test executable.
fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        println!("cargo::rustc-link-arg=-Wl,-rpath,/usr/lib/swift");
    }
}
