//! Which AUs are installed, and how Stev names one: macOS's component
//! registry, read without loading any plugin code (`680-audio-units.md`
//! decisions 2 and 3).

use std::ptr::{NonNull, null_mut};

use log::info;
use objc2_audio_toolbox::{
    AudioComponent, AudioComponentCopyName, AudioComponentDescription, AudioComponentFindNext,
    AudioComponentFlags, AudioComponentGetDescription, kAudioUnitType_MusicDevice,
};
use objc2_core_foundation::{CFRetained, CFString};

/// An instrument AU's identity: the subtype and manufacturer codes of its
/// component description (its type is always `aumu`). What a project names
/// it by, as [`plugin_id`](Self::plugin_id).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct ComponentId {
    /// `componentSubType`.
    pub(super) subtype: u32,
    /// `componentManufacturer`.
    pub(super) manufacturer: u32,
}

impl ComponentId {
    /// The id a catalog entry and a project carry: `aumu/<subtype>/<manufacturer>`,
    /// each code as its four characters (`aumu/Kat1/Artu`), or as
    /// `0x` and eight hex digits when one isn't printable.
    pub(super) fn plugin_id(self) -> String {
        format!(
            "aumu/{}/{}",
            code_text(self.subtype),
            code_text(self.manufacturer)
        )
    }

    /// The id [`plugin_id`](Self::plugin_id) wrote, if `id` is one.
    pub(super) fn parse(id: &str) -> Option<Self> {
        let rest = id.strip_prefix("aumu/")?;
        // A code may itself hold a `/`, so split at the code lengths rather
        // than at the separators: four characters, or `0x` and eight digits.
        let (subtype, rest) = take_code(rest)?;
        let rest = rest.strip_prefix('/')?;
        let (manufacturer, rest) = take_code(rest)?;
        rest.is_empty().then_some(Self {
            subtype,
            manufacturer,
        })
    }

    /// The description that finds exactly this component.
    fn description(self) -> AudioComponentDescription {
        AudioComponentDescription {
            componentType: kAudioUnitType_MusicDevice,
            componentSubType: self.subtype,
            componentManufacturer: self.manufacturer,
            componentFlags: 0,
            componentFlagsMask: 0,
        }
    }
}

/// A four-character code as its characters, or as hex when they aren't all
/// printable ASCII.
fn code_text(code: u32) -> String {
    let bytes = code.to_be_bytes();
    if bytes.iter().all(|b| b.is_ascii_graphic() || *b == b' ') && !bytes.starts_with(b"0x") {
        bytes.iter().map(|&b| char::from(b)).collect()
    } else {
        format!("0x{code:08x}")
    }
}

/// The code at the front of `text`, as [`code_text`] wrote it, and the rest.
fn take_code(text: &str) -> Option<(u32, &str)> {
    if let Some(hex) = text.strip_prefix("0x") {
        let digits = hex.get(..8)?;
        return Some((u32::from_str_radix(digits, 16).ok()?, &hex[8..]));
    }
    let chars = text.get(..4)?;
    let bytes: [u8; 4] = chars.as_bytes().try_into().ok()?;
    Some((u32::from_be_bytes(bytes), &text[4..]))
}

/// One installed instrument AU, as the catalog lists it.
pub(super) struct Installed {
    /// Its identity.
    pub(super) id: ComponentId,
    /// Its name, without its manufacturer's.
    pub(super) name: String,
    /// Its manufacturer's name, from the front of its registered name;
    /// empty when that has none.
    pub(super) vendor: String,
}

/// Every AUv2 instrument the registry lists. AUv3 instruments are left out
/// until they can be loaded (`680-audio-units.md` decision 15).
pub(super) fn installed() -> Vec<Installed> {
    // Zero subtype and manufacturer match any.
    let mut wanted = ComponentId {
        subtype: 0,
        manufacturer: 0,
    }
    .description();
    let mut found = Vec::new();
    let mut v3 = 0;
    let mut component: AudioComponent = null_mut();
    loop {
        // SAFETY: `wanted` is a local description; `component` is null or the
        // one the registry returned last.
        component = unsafe { AudioComponentFindNext(component, NonNull::from(&mut wanted)) };
        if component.is_null() {
            break;
        }
        // SAFETY: a component the registry just returned.
        let Some(description) = (unsafe { description_of(component) }) else {
            continue;
        };
        if AudioComponentFlags(description.componentFlags)
            .contains(AudioComponentFlags::IsV3AudioUnit)
        {
            v3 += 1;
            continue;
        }
        let id = ComponentId {
            subtype: description.componentSubType,
            manufacturer: description.componentManufacturer,
        };
        // SAFETY: as above. A unit with no name is listed by its id.
        let name = unsafe { name_of(component) }
            .filter(|name| !name.is_empty())
            .unwrap_or_else(|| id.plugin_id());
        let (vendor, name) = split_name(&name);
        found.push(Installed {
            id,
            name: name.to_owned(),
            vendor: vendor.to_owned(),
        });
    }
    if v3 > 0 {
        info!("au: leaving out {v3} AUv3 instruments: AUv3 is not hosted yet");
    }
    found
}

/// The registered component `id` names, if it is installed.
pub(super) fn find(id: ComponentId) -> Option<AudioComponent> {
    let mut wanted = id.description();
    // SAFETY: `wanted` is a local description; null starts the search.
    let component = unsafe { AudioComponentFindNext(null_mut(), NonNull::from(&mut wanted)) };
    (!component.is_null()).then_some(component)
}

/// `component`'s description.
///
/// # Safety
///
/// `component` is one the registry returned.
unsafe fn description_of(component: AudioComponent) -> Option<AudioComponentDescription> {
    let mut description = AudioComponentDescription {
        componentType: 0,
        componentSubType: 0,
        componentManufacturer: 0,
        componentFlags: 0,
        componentFlagsMask: 0,
    };
    // SAFETY: the caller's component; `description` is a local of the type.
    let status =
        unsafe { AudioComponentGetDescription(component, NonNull::from(&mut description)) };
    (status == 0).then_some(description)
}

/// `component`'s registered name, `Manufacturer: Name`.
///
/// # Safety
///
/// `component` is one the registry returned.
unsafe fn name_of(component: AudioComponent) -> Option<String> {
    let mut name: *const CFString = std::ptr::null();
    // SAFETY: the caller's component; `name` is a local the call fills.
    if unsafe { AudioComponentCopyName(component, NonNull::from(&mut name)) } != 0 {
        return None;
    }
    // SAFETY: a copied name is ours to release, which `CFRetained` does.
    let name = unsafe { CFRetained::from_raw(NonNull::new(name.cast_mut())?) };
    Some(name.to_string())
}

/// A registered name, `Manufacturer: Name`, split into the manufacturer
/// (empty when there is no `: `) and the name the browser lists (the other
/// formats' names carry no vendor either), each trimmed
/// (`690-plugin-vendor-folders.md` § Where the vendor comes from).
fn split_name(registered: &str) -> (&str, &str) {
    let (vendor, name) = registered.split_once(": ").unwrap_or(("", registered));
    (vendor.trim(), name.trim())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn code(text: &[u8; 4]) -> u32 {
        u32::from_be_bytes(*text)
    }

    #[test]
    fn an_id_round_trips_through_its_text() {
        let id = ComponentId {
            subtype: code(b"Kat1"),
            manufacturer: code(b"Artu"),
        };
        assert_eq!(id.plugin_id(), "aumu/Kat1/Artu");
        assert_eq!(ComponentId::parse("aumu/Kat1/Artu"), Some(id));
    }

    #[test]
    fn codes_with_spaces_slashes_and_unprintable_bytes_round_trip() {
        // Apple's DLS synth is `dls `; a code may hold a `/`, or bytes that
        // aren't text at all.
        for (subtype, manufacturer) in [
            (code(b"dls "), code(b"appl")),
            (code(b"a/b/"), code(b"-NI-")),
            (0x0001_02ff, code(b"0x12")),
        ] {
            let id = ComponentId {
                subtype,
                manufacturer,
            };
            assert_eq!(
                ComponentId::parse(&id.plugin_id()),
                Some(id),
                "{}",
                id.plugin_id()
            );
        }
        assert_eq!(code_text(0x0001_02ff), "0x000102ff");
    }

    #[test]
    fn a_clap_or_vst3_id_is_not_an_au() {
        for id in [
            "com.u-he.Repro-1",
            "ABCDEF0123456789ABCDEF0123456789",
            "aumu/Kat1",
            "aumu/Kat1/Artu/x",
        ] {
            assert_eq!(ComponentId::parse(id), None, "{id}");
        }
    }

    #[test]
    fn the_registered_name_splits_into_vendor_and_name() {
        assert_eq!(split_name("Arturia: Pigments"), ("Arturia", "Pigments"));
        assert_eq!(split_name("Apple: AUMIDISynth"), ("Apple", "AUMIDISynth"));
        assert_eq!(split_name(" u-he : Diva "), ("u-he", "Diva"));
        assert_eq!(split_name("NoVendor"), ("", "NoVendor"));
    }

    #[test]
    fn apples_dls_synth_is_listed_and_found() {
        // On every Mac, the CI runner included.
        let dls = ComponentId {
            subtype: code(b"dls "),
            manufacturer: code(b"appl"),
        };
        let listed = installed();
        assert!(
            listed
                .iter()
                .any(|i| i.id == dls && i.name == "DLSMusicDevice"),
            "DLSMusicDevice missing from {} AUs",
            listed.len()
        );
        assert!(find(dls).is_some());
    }
}
