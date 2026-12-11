//! Stops a build for any target but macOS, with one line saying why
//! (`docs/640-macos-only.md` decision 3), rather than a wall of `objc2`
//! errors.

fn main() {
    // Without this Cargo reruns the script on any change in the package.
    println!("cargo::rerun-if-changed=build.rs");
    // The target's OS, not the build machine's.
    let target_os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    if target_os != "macos" {
        println!("cargo::error=Stev builds on macOS only, see `docs/640-macos-only.md`");
    }
}
