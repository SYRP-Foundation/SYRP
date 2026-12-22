// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! Reading an `AudioFile`'s info dictionary, markers, regions and MIDI chunk.

use std::ffi::c_void;
use std::mem::{offset_of, size_of};
use std::ptr::{self, NonNull};

use objc2_audio_toolbox as at;
use objc2_core_foundation::{CFDictionary, CFNumber, CFRetained, CFString, CFType};

use crate::info::{Marker, Region};

const NO_ERR: i32 = 0;
/// Metadata larger than this is ignored rather than allocated for.
const MAX_BYTES: u32 = 64 * 1024 * 1024;
/// The CAF chunk that holds a Standard MIDI File.
const MIDI_CHUNK: u32 = u32::from_be_bytes(*b"midi");

/// Bytes the OS wrote, aligned for the audio file structures.
struct Bytes {
    words: Vec<u64>,
    len: usize,
}

impl Bytes {
    /// Lets `get` fill a buffer of `size` bytes, zeroed first.
    fn fetch(
        mut size: u32,
        get: impl FnOnce(NonNull<u32>, NonNull<c_void>) -> i32,
    ) -> Option<Self> {
        if size == 0 || size > MAX_BYTES {
            return None;
        }
        let count = (size as usize).div_ceil(8);
        let mut words = Vec::new();
        words.try_reserve_exact(count).ok()?;
        words.resize(count, 0u64);
        let data = NonNull::from(words.as_mut_slice()).cast();
        let capacity = size as usize;
        (get(NonNull::from(&mut size), data) == NO_ERR).then_some(Self {
            words,
            len: capacity.min(size as usize),
        })
    }

    /// Copies out a plain value at `offset`, or `None` past the end.
    ///
    /// # Safety
    /// `T` must be valid for any bit pattern.
    unsafe fn at<T: Copy>(&self, offset: usize) -> Option<T> {
        if offset.checked_add(size_of::<T>())? > self.len {
            return None;
        }
        // SAFETY: in bounds by the check, unaligned reads allowed, any bits valid.
        Some(unsafe {
            self.words
                .as_ptr()
                .cast::<u8>()
                .add(offset)
                .cast::<T>()
                .read_unaligned()
        })
    }

    fn word(&self, offset: usize) -> Option<u32> {
        // SAFETY: integers are valid for any bit pattern.
        unsafe { self.at(offset) }
    }
}

fn property(id: at::AudioFileID, property: u32) -> Option<Bytes> {
    let mut size = 0;
    // SAFETY: the caller holds the file open; the size pointer is valid, the flag may be null.
    let status = unsafe { at::AudioFileGetPropertyInfo(id, property, &mut size, ptr::null_mut()) };
    if status != NO_ERR {
        return None;
    }
    Bytes::fetch(size, |size, data| {
        // SAFETY: as above, and `data` is writable for `size` bytes.
        unsafe { at::AudioFileGetProperty(id, property, size, data) }
    })
}

/// Takes ownership of the string whose pointer is stored at `offset`: Apple's documentation
/// makes the caller release the strings of both lists.
///
/// # Safety
/// The pointer there must be null or an owned `CFString`, and be taken only once.
unsafe fn take_string(bytes: &Bytes, offset: usize) -> Option<String> {
    // SAFETY: a raw pointer is valid for any bit pattern.
    let raw: *mut CFString = unsafe { bytes.at(offset) }?;
    // SAFETY: owned and taken once, by this function's contract.
    NonNull::new(raw).map(|s| unsafe { CFRetained::from_raw(s) }.to_string())
}

/// Reads the marker at `offset`.
///
/// # Safety
/// `bytes` must hold an `AudioFileMarker` the OS wrote there, read only once.
unsafe fn marker(bytes: &Bytes, offset: usize) -> Option<Marker> {
    use at::AudioFileMarker as M;
    // SAFETY: numbers are valid for any bit pattern.
    let (frame, id) = unsafe {
        (
            bytes.at(offset + offset_of!(M, mFramePosition))?,
            bytes.at(offset + offset_of!(M, mMarkerID))?,
        )
    };
    // SAFETY: the field is the marker's name, owned by the caller of the OS.
    let name = unsafe { take_string(bytes, offset + offset_of!(M, mName)) };
    Some(Marker { id, frame, name })
}

pub(super) fn markers(id: at::AudioFileID) -> Vec<Marker> {
    let Some(bytes) = property(id, at::kAudioFilePropertyMarkerList) else {
        return Vec::new();
    };
    let count = bytes.word(offset_of!(at::AudioFileMarkerList, mNumberMarkers));
    let first = offset_of!(at::AudioFileMarkerList, mMarkers);
    (0..count.unwrap_or(0) as usize)
        .map_while(|i| {
            // SAFETY: the OS wrote `count` markers after the header; each is read once, and
            // reads past the buffer give `None`.
            unsafe { marker(&bytes, first + i * size_of::<at::AudioFileMarker>()) }
        })
        .collect()
}

pub(super) fn regions(id: at::AudioFileID) -> Vec<Region> {
    use at::AudioFileRegion as R;
    let Some(bytes) = property(id, at::kAudioFilePropertyRegionList) else {
        return Vec::new();
    };
    let count = bytes.word(offset_of!(at::AudioFileRegionList, mNumberRegions));
    let mut at = offset_of!(at::AudioFileRegionList, mRegions);
    // Regions vary in length: each is a header and its own marker count.
    (0..count.unwrap_or(0))
        .map_while(|_| {
            let flags = bytes.word(at + offset_of!(R, mFlags))?;
            let markers = bytes.word(at + offset_of!(R, mNumberMarkers))? as usize;
            // SAFETY: the field is the region's name, owned by the caller of the OS. Regions
            // have no label in the contract, so taking it only releases it.
            let _ = unsafe { take_string(&bytes, at + offset_of!(R, mName)) };
            let first = at + offset_of!(R, mMarkers);
            at = first + markers * size_of::<at::AudioFileMarker>();
            let markers = (0..markers)
                .map_while(|i| {
                    // SAFETY: as in `markers`.
                    unsafe { marker(&bytes, first + i * size_of::<at::AudioFileMarker>()) }
                })
                .collect();
            Some(Region { flags, markers })
        })
        .collect()
}

/// The info dictionary's entries with a string or number value.
pub(super) fn info(id: at::AudioFileID) -> Vec<(String, String)> {
    let Some(bytes) = property(id, at::kAudioFilePropertyInfoDictionary) else {
        return Vec::new();
    };
    // SAFETY: a raw pointer is valid for any bit pattern.
    let raw: Option<*mut CFDictionary<CFType, CFType>> = unsafe { bytes.at(0) };
    let Some(raw) = raw.and_then(NonNull::new) else {
        return Vec::new();
    };
    // SAFETY: the property is documented as a CFDictionary the caller releases. Its keys and
    // values are Core Foundation objects, which `CFType` stands for.
    let dictionary = unsafe { CFRetained::from_raw(raw) };
    let (keys, values) = dictionary.to_vecs();
    let text = |v: &CFType| {
        let string = v.downcast_ref::<CFString>().map(ToString::to_string);
        string.or_else(|| {
            let n = v.downcast_ref::<CFNumber>()?;
            n.as_i64()
                .map(|i| i.to_string())
                .or_else(|| n.as_f64().map(|f| f.to_string()))
        })
    };
    keys.iter()
        .zip(&values)
        .filter_map(|(k, v)| Some((k.downcast_ref::<CFString>()?.to_string(), text(v)?)))
        .collect()
}

/// The body of a CAF file's first MIDI chunk.
pub(super) fn midi(id: at::AudioFileID) -> Option<Vec<u8>> {
    let mut size = 0;
    // SAFETY: the caller holds the file open; the size pointer is valid.
    let status =
        unsafe { at::AudioFileGetUserDataSize(id, MIDI_CHUNK, 0, NonNull::from(&mut size)) };
    if status != NO_ERR {
        return None;
    }
    let bytes = Bytes::fetch(size, |size, data| {
        // SAFETY: as above, and `data` is writable for `size` bytes.
        unsafe { at::AudioFileGetUserData(id, MIDI_CHUNK, 0, size, data) }
    })?;
    let mut out = Vec::new();
    out.try_reserve_exact(bytes.len).ok()?;
    out.extend(
        bytes
            .words
            .iter()
            .flat_map(|w| w.to_ne_bytes())
            .take(bytes.len),
    );
    Some(out)
}
