//! Sets the `plugin_host` cfg: "this build has the instrument plugin host"
//! (`docs/630-windows-vst3-host.md` decision 3). Code that exists because the
//! host does is gated on `cfg(plugin_host)`; `target_os` is kept for what is
//! really per-OS, the glue behind the host's per-OS files.
//!
//! Set on macOS and Windows. Linux builds without the host.

/// The OSes that build the plugin host. Must match the OS list of the plugin
/// host's dependency table in `Cargo.toml`, which can't read this cfg.
const HOST_OSES: [&str; 2] = ["macos", "windows"];

fn main() {
    // Without this Cargo reruns the script on any change in the package.
    println!("cargo::rerun-if-changed=build.rs");
    println!("cargo::rustc-check-cfg=cfg(plugin_host)");
    // The target's OS, not the build machine's: a `--target` cross-check
    // from macOS must see the target's answer.
    let target_os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    if HOST_OSES.contains(&target_os.as_str()) {
        println!("cargo::rustc-cfg=plugin_host");
    }
}
