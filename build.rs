//! Sets the `plugin_host` cfg: "this build has the instrument plugin host"
//! (`docs/630-windows-vst3-host.md` decision 3). Code that exists because the
//! host does is gated on `cfg(plugin_host)`; `target_os` is kept for what is
//! really per-OS, the glue behind the host's per-OS files.
//!
//! macOS only for now. Windows joins once its glue (module loading, the scan
//! child, the quit path) is in place, `docs/630` phase 1.

fn main() {
    // Without this Cargo reruns the script on any change in the package.
    println!("cargo::rerun-if-changed=build.rs");
    println!("cargo::rustc-check-cfg=cfg(plugin_host)");
    // The target's OS, not the build machine's: a `--target` cross-check
    // from macOS must see the target's answer.
    // This OS list must match the plugin host's dependency table in
    // `Cargo.toml`.
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        println!("cargo::rustc-cfg=plugin_host");
    }
}
