//! What the plugin formats' C++ shims share on the Rust side: [`Thrown`],
//! where a shim writes what a plugin threw, and how it is put into words.
//! The shims are `vst3/guard.cpp` and `clap/guard.cpp`, with their common
//! `try` and description in `guard.hpp`. See `docs/180-vst3-host.md` and
//! `docs/130-plugin-host.md` § A plugin that throws.

use std::ffi::CStr;

/// The size of [`Thrown`]'s text, which `guard.hpp`'s `Thrown` repeats.
const THROWN_LEN: usize = 512;

/// Where a shim writes what a plugin threw: its type and `what()`,
/// NUL-terminated. `guard.hpp`'s `Thrown`.
#[repr(C)]
pub(super) struct Thrown {
    /// The description, cut to fit.
    text: [u8; THROWN_LEN],
}

impl Thrown {
    /// Empty, for a shim to write into.
    pub(super) fn new() -> Self {
        Self {
            text: [0; THROWN_LEN],
        }
    }

    /// `"<call> threw <type>: <what>"`, or `"<call> threw an exception"`
    /// when the shim could say nothing about it.
    pub(super) fn message(&self, call: &str) -> String {
        let description = CStr::from_bytes_until_nul(&self.text)
            .map(|text| text.to_string_lossy().into_owned())
            .unwrap_or_default();
        if description.is_empty() {
            format!("{call} threw an exception")
        } else {
            format!("{call} threw {description}")
        }
    }
}
