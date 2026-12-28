//! Stops a build for any target but macOS, with one line saying why
//! (`docs/archive/640-macos-only.md` decision 3), rather than a wall of `objc2`
//! errors. On macOS, compiles the C++ shims that catch an exception a VST3,
//! CLAP or AU plugin throws while it loads (`src/core/plugin_host/vst3/guard.rs`,
//! `src/core/plugin_host/clap/guard.rs`, `src/core/plugin_host/au/guard.rs`).

fn main() {
    // Without this Cargo reruns the script on any change in the package.
    println!("cargo::rerun-if-changed=build.rs");
    // The target's OS, not the build machine's.
    let target_os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    if target_os != "macos" {
        println!("cargo::error=Stev builds on macOS only, see `docs/archive/640-macos-only.md`");
        return;
    }
    // The shims, and their test throwers in objects of their own in the same
    // static library: those are only linked into the test build, the one
    // thing that names their symbols.
    let files = [
        "src/core/plugin_host/vst3/guard.cpp",
        "src/core/plugin_host/vst3/guard_test.cpp",
        "src/core/plugin_host/clap/guard.cpp",
        "src/core/plugin_host/clap/guard_test.cpp",
        "src/core/plugin_host/au/guard.cpp",
    ];
    for header in [
        "src/core/plugin_host/guard.hpp",
        "src/core/plugin_host/clap/clap_abi.hpp",
    ] {
        println!("cargo::rerun-if-changed={header}");
    }
    for file in files {
        println!("cargo::rerun-if-changed={file}");
    }
    cc::Build::new()
        .cpp(true)
        .std("c++17")
        .files(files)
        .compile("stev_plugin_guard");
    // The AU shim calls `AudioToolbox` itself.
    println!("cargo::rustc-link-lib=framework=AudioToolbox");
}
