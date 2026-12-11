//! Stops a build for any target but macOS, with one line saying why
//! (`docs/640-macos-only.md` decision 3), rather than a wall of `objc2`
//! errors. On macOS, compiles the C++ shim that catches an exception a VST3
//! plugin throws while it loads (`src/core/plugin_host/vst3/guard.rs`).

fn main() {
    // Without this Cargo reruns the script on any change in the package.
    println!("cargo::rerun-if-changed=build.rs");
    // The target's OS, not the build machine's.
    let target_os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    if target_os != "macos" {
        println!("cargo::error=Stev builds on macOS only, see `docs/640-macos-only.md`");
        return;
    }
    // Two objects in one static library: the test throwers are only linked
    // into the test build, the one thing that names their symbols.
    let guard = "src/core/plugin_host/vst3/guard.cpp";
    let throwers = "src/core/plugin_host/vst3/guard_test.cpp";
    println!("cargo::rerun-if-changed={guard}");
    println!("cargo::rerun-if-changed={throwers}");
    cc::Build::new()
        .cpp(true)
        .std("c++17")
        .warnings_into_errors(true)
        .file(guard)
        .file(throwers)
        .compile("stev_vst3_guard");
}
