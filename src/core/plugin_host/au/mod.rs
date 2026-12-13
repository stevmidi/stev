//! The Audio Unit format module: hosting an instrument AU behind the plugin
//! host's shared traits, through the `AudioUnit` C API
//! (`680-audio-units.md`).
//!
//! - [`component`] lists the installed instruments from macOS's registry
//!   and names one by its component description.
//! - [`unit`](mod@unit) makes an instance, sets it up for an activation and reads and
//!   writes it; [`guard`] makes those main-thread calls through a C++ shim
//!   that catches a throw.
//! - [`voice`] is the `Send` audio-thread half, [`editor`] the `!Send`
//!   main-thread half; [`host_clock`] answers the unit's tempo and
//!   transport callbacks.
//! - [`params`] reads the parameters for the knobs, [`state`] turns the
//!   unit's state into bytes for the project and back, and [`ffi`] declares
//!   what the bindings leave out.
//!
//! Phase 1 hosts AUv2 in process; AUv3 waits (decision 15).

mod component;
mod editor;
mod ffi;
mod guard;
mod host_clock;
mod params;
mod state;
mod unit;
mod voice;

use std::sync::{Arc, OnceLock};

use log::warn;

use crate::core::audio::MAX_FRAMES;
use crate::core::plugin_host::catalog::{PluginCatalog, PluginCatalogEntry, PluginFormat};
use crate::core::plugin_host::voice::Activation;
use crate::core::plugin_host::{LoadedInstrument, PluginAudioHandle};

use component::ComponentId;
use editor::AuEditor;
use host_clock::HostClock;
use unit::AuUnit;
use voice::AuVoice;

/// AU's half of [`load_instrument`](crate::core::plugin_host::load_instrument):
/// makes and activates `entry`'s instance on the main thread, restores
/// `state`, then splits it into the `Send` voice the mixer takes and the
/// `!Send` editor the UI keeps.
pub(super) fn load(
    handle: &PluginAudioHandle,
    track: usize,
    entry: &PluginCatalogEntry,
    state: Option<&[u8]>,
    activation: Activation,
) -> Result<LoadedInstrument, String> {
    let id = ComponentId::parse(&entry.plugin_id)
        .ok_or_else(|| format!("'{}' is not an Audio Unit id", entry.plugin_id))?;
    let (voice, editor) = load_component(
        id,
        &entry.name,
        track,
        state,
        activation,
        Arc::clone(&handle.repaint),
    )?;
    Ok((Box::new(voice), Box::new(editor)))
}

/// [`load`] past the host handle: the instance of component `id`, called
/// `name`, for `track`, as its two halves.
fn load_component(
    id: ComponentId,
    name: &str,
    track: usize,
    state: Option<&[u8]>,
    activation: Activation,
    repaint: Arc<OnceLock<egui::Context>>,
) -> Result<(AuVoice, AuEditor), String> {
    let component = component::find(id).ok_or_else(|| format!("'{name}' is not installed"))?;
    let unit = AuUnit::new(component)?;
    let clock = Arc::new(HostClock::default());
    // The clock outlives the unit: the editor keeps it until it disposes.
    unit.set_host_callbacks(&clock.callbacks());
    let channels = match unit.activate(activation, MAX_FRAMES as u32) {
        Ok(channels) => channels,
        Err(error) => {
            let _ = unit.dispose();
            return Err(error);
        }
    };
    if let Some(state) = state.filter(|state| !state.is_empty())
        && let Err(error) = unit.restore_state(state)
    {
        // As in the other formats, a state that won't load leaves the
        // plugin at its default rather than failing the track.
        warn!("au: '{name}' state not restored: {error}");
    }
    let tail = unit.tail_samples(activation.sample_rate);
    let params = params::read(unit);
    let voice = AuVoice::new(
        unit,
        Arc::clone(&clock),
        channels,
        params::ranges(&params),
        tail,
        activation,
    )
    .staggered_for(track);
    let editor = AuEditor::new(unit, clock, name, track, params, repaint);
    Ok((voice, editor))
}

/// AU's half of the shared catalog scan: macOS's list of instrument AUs,
/// read without loading any of them.
pub(super) fn scan_catalog() -> PluginCatalog {
    PluginCatalog {
        entries: component::installed()
            .into_iter()
            .map(|installed| PluginCatalogEntry {
                format: PluginFormat::Au,
                bundle_path: Default::default(),
                plugin_id: installed.id.plugin_id(),
                name: installed.name,
                vendor: installed.vendor,
            })
            .collect(),
        failures: Vec::new(),
    }
}

#[cfg(test)]
mod tests;
