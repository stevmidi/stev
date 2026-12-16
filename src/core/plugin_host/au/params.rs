//! An AU's parameters, read at load: their names and plain ranges for the
//! knob panel, and the ranges the voice maps a knob's normalized value
//! through (`680-audio-units.md` decision 10). The editor reads the names
//! again when the list changes and at a turn's start; the ranges stay as
//! loaded. Only the global scope's: an instrument keeps its controls there.

use std::collections::HashMap;
use std::ffi::CStr;
use std::ptr::NonNull;
use std::sync::Arc;

use objc2_audio_toolbox::{
    AudioUnitParameterInfo, AudioUnitParameterOptions, AudioUnitParameterUnit,
    kAudioUnitProperty_ParameterInfo, kAudioUnitProperty_ParameterList, kAudioUnitScope_Global,
};
use objc2_core_foundation::{CFRetained, CFString};

use crate::core::plugin_host::editor::ParameterInfo;
use crate::core::plugin_host::param_range::ParamRange;
use crate::models::knobs::ParamId;

use super::guard;
use super::unit::AuUnit;

/// One parameter, as read at load.
pub(super) struct AuParam {
    /// What the knob panel shows of it.
    pub(super) info: ParameterInfo,
    /// Its plain range.
    pub(super) range: ParamRange,
}

/// Every parameter's range, sorted by ID, for the voice to look one up on
/// the audio thread without a hash.
pub(super) type Ranges = Arc<[(ParamId, ParamRange)]>;

/// Every writable global parameter of `unit`, by ID.
pub(super) fn read(unit: AuUnit) -> HashMap<ParamId, AuParam> {
    let raw = unit.raw();
    // SAFETY: a live unit on the main thread; the list is of IDs.
    let ids: Vec<u32> = unsafe {
        guard::get_property_array(
            raw,
            kAudioUnitProperty_ParameterList,
            kAudioUnitScope_Global,
            0,
        )
    }
    .unwrap_or_default();
    ids.into_iter()
        .filter_map(|id| Some((id, read_one(unit, id)?)))
        .collect()
}

/// Parameter `id` of `unit`, if it is a writable global one.
pub(super) fn read_one(unit: AuUnit, id: ParamId) -> Option<AuParam> {
    // SAFETY: an all-zero `AudioUnitParameterInfo` is valid (null strings,
    // empty name).
    let mut info: AudioUnitParameterInfo = unsafe { std::mem::zeroed() };
    // SAFETY: a live unit on the main thread; the value is the info struct,
    // element = the ID.
    unsafe {
        guard::get_property(
            unit.raw(),
            kAudioUnitProperty_ParameterInfo,
            kAudioUnitScope_Global,
            id,
            &mut info,
        )
    }
    .ok()?;
    // SAFETY: the info the unit just filled in.
    let name = unsafe { take_name(&info) };
    info.flags
        .contains(AudioUnitParameterOptions::Flag_IsWritable)
        .then(|| param(name, &info))
}

/// The voice's lookup table for `params`.
pub(super) fn ranges(params: &HashMap<ParamId, AuParam>) -> Ranges {
    let mut ranges: Vec<_> = params.iter().map(|(id, p)| (*id, p.range)).collect();
    ranges.sort_by_key(|(id, _)| *id);
    ranges.into()
}

/// Parameter `id`'s range in `ranges`.
pub(super) fn range_of(ranges: &[(ParamId, ParamRange)], id: ParamId) -> Option<ParamRange> {
    ranges
        .binary_search_by_key(&id, |(id, _)| *id)
        .ok()
        .map(|i| ranges[i].1)
}

/// A parameter called `name`, from the unit's `info` for it.
fn param(name: String, info: &AudioUnitParameterInfo) -> AuParam {
    let stepped = info.unit == AudioUnitParameterUnit::Indexed
        || info.unit == AudioUnitParameterUnit::Boolean;
    let range = ParamRange {
        min: f64::from(info.minValue),
        max: f64::from(info.maxValue),
        stepped,
    };
    AuParam {
        info: ParameterInfo {
            name,
            default_value: range.normalized(f64::from(info.defaultValue)),
            steps: range.steps(),
        },
        range,
    }
}

/// The parameter's name: its `CFString` when it has one, released if the
/// unit made it for us, else the fixed C string.
///
/// # Safety
///
/// `info` is one the unit just filled in.
unsafe fn take_name(info: &AudioUnitParameterInfo) -> String {
    let flags = info.flags;
    if flags.contains(AudioUnitParameterOptions::Flag_HasCFNameString)
        && let Some(name) = NonNull::new(info.cfNameString.cast_mut())
    {
        // SAFETY: the unit's string, alive until released.
        let text = unsafe { name.as_ref() }.to_string();
        if flags.contains(AudioUnitParameterOptions::Flag_CFNameRelease) {
            // SAFETY: the unit handed it over retained; this releases it.
            drop(unsafe { CFRetained::<CFString>::from_raw(name) });
        }
        return text;
    }
    // SAFETY: a `char[52]` the unit filled, NUL-terminated within it or not.
    let bytes: &[u8; 52] = unsafe { &*info.name.as_ptr().cast() };
    CStr::from_bytes_until_nul(bytes)
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|_| String::from_utf8_lossy(bytes).into_owned())
}

#[cfg(test)]
mod tests {
    use std::ffi::c_char;

    use super::*;

    fn info(
        unit: AudioUnitParameterUnit,
        min: f32,
        max: f32,
        default: f32,
    ) -> AudioUnitParameterInfo {
        // SAFETY: all-zero is a valid info.
        let mut info: AudioUnitParameterInfo = unsafe { std::mem::zeroed() };
        info.unit = unit;
        info.minValue = min;
        info.maxValue = max;
        info.defaultValue = default;
        info
    }

    #[test]
    fn an_indexed_parameter_is_stepped_and_its_default_normalized() {
        let p = param(
            "Wave".into(),
            &info(AudioUnitParameterUnit::Indexed, 0.0, 3.0, 1.0),
        );
        assert_eq!(p.info.steps, 3);
        assert!((p.info.default_value - 1.0 / 3.0).abs() < 1e-9);
        let smooth = param(
            "Cutoff".into(),
            &info(AudioUnitParameterUnit::Generic, -12.0, 12.0, 0.0),
        );
        assert_eq!((smooth.info.steps, smooth.info.default_value), (0, 0.5));
    }

    #[test]
    fn the_voice_finds_a_range_by_id() {
        let mut params = HashMap::new();
        for id in [9, 2, 40] {
            params.insert(
                id,
                param(
                    id.to_string(),
                    &info(
                        AudioUnitParameterUnit::Generic,
                        0.0,
                        f32::from(id as u8),
                        0.0,
                    ),
                ),
            );
        }
        let ranges = ranges(&params);
        assert_eq!(range_of(&ranges, 40).map(|r| r.max), Some(40.0));
        assert_eq!(range_of(&ranges, 3), None);
    }

    #[test]
    fn a_fixed_name_reads_up_to_its_nul() {
        let mut i = info(AudioUnitParameterUnit::Generic, 0.0, 1.0, 0.0);
        for (slot, byte) in i.name.iter_mut().zip(b"Volume\0junk") {
            *slot = *byte as c_char;
        }
        // SAFETY: a filled-in info with no CF name.
        assert_eq!(unsafe { take_name(&i) }, "Volume");
    }
}
