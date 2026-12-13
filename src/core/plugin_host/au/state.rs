//! An AU's state as bytes for the project file: its `ClassInfo` property
//! list, written as a binary plist (`680-audio-units.md` decision 8).

use objc2_core_foundation::{
    CFData, CFPropertyList, CFPropertyListCreateData, CFPropertyListCreateWithData,
    CFPropertyListFormat, CFRetained,
};

/// `plist` as a binary property list.
pub(super) fn to_bytes(plist: &CFPropertyList) -> Option<Vec<u8>> {
    // SAFETY: a live property list; no error out-parameter is asked for.
    let data = unsafe {
        CFPropertyListCreateData(
            None,
            Some(plist),
            CFPropertyListFormat::BinaryFormat_v1_0,
            0,
            std::ptr::null_mut(),
        )
    }?;
    Some(data.to_vec())
}

/// The property list `bytes` hold, in any of the plist formats.
pub(super) fn from_bytes(bytes: &[u8]) -> Option<CFRetained<CFPropertyList>> {
    let data = CFData::from_bytes(bytes);
    // SAFETY: `data` is live; neither out-parameter is asked for.
    unsafe {
        CFPropertyListCreateWithData(
            None,
            Some(&data),
            0,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    }
}

#[cfg(test)]
mod tests {
    use objc2_core_foundation::{CFDictionary, CFNumber, CFString};

    use super::*;

    #[test]
    fn a_property_list_round_trips_through_its_bytes() {
        let key = CFString::from_str("version");
        let value = CFNumber::new_i32(3);
        let dict = CFDictionary::from_slices(&[&*key], &[&*value]);
        let bytes = to_bytes(&dict).expect("written");
        assert!(bytes.starts_with(b"bplist00"));
        let back = from_bytes(&bytes).expect("read back");
        assert_eq!(to_bytes(&back), Some(bytes));
    }

    #[test]
    fn bytes_that_are_no_property_list_read_as_none() {
        assert!(from_bytes(b"not a plist").is_none());
        assert!(from_bytes(&[]).is_none());
    }
}
