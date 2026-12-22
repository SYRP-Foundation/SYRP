// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! Every call into AudioToolbox, behind safe functions.

use std::ffi::c_void;
use std::mem::{MaybeUninit, offset_of, size_of};
use std::ptr::{self, NonNull};

use objc2_audio_toolbox as at;
use objc2_core_audio_types::{AudioBuffer, AudioBufferList, AudioStreamBasicDescription};

use syrp_format_api::{Metadata, MetadataItem};

use super::meta;
use crate::PlatformError;
use crate::bridge::StreamBridge;
use crate::layout::RawLayout;

const NO_ERR: i32 = 0;
/// `AudioChannelLayout` data larger than this is treated as absent: 1,024 descriptions fit.
const MAX_LAYOUT_BYTES: u32 = 32 * 1024;
/// Tag values from Apple's `AudioChannelLayoutTag` documentation.
const TAG_USE_DESCRIPTIONS: u32 = 0;
const TAG_USE_BITMAP: u32 = 1 << 16;

/// AudioToolbox asks for file bytes.
///
/// # Safety
/// `client` must point to a live `StreamBridge` nothing else is accessing, `buffer` must be
/// valid for writes of `count` bytes, and `actual` must be valid for a write.
unsafe extern "C-unwind" fn read_proc(
    client: NonNull<c_void>,
    position: i64,
    count: u32,
    buffer: NonNull<c_void>,
    actual: NonNull<u32>,
) -> i32 {
    // SAFETY: `client` is the bridge pointer given to AudioFileOpenWithCallbacks. The owner
    // only touches the bridge between OS calls, and callbacks run inside those calls.
    let bridge = unsafe { client.cast::<StreamBridge>().as_mut() };
    // SAFETY: the caller provides `count` writable bytes. They may be uninitialised, so they
    // are zeroed first, and only then viewed as a slice.
    let out = unsafe {
        ptr::write_bytes(buffer.as_ptr().cast::<u8>(), 0, count as usize);
        std::slice::from_raw_parts_mut(buffer.as_ptr().cast::<u8>(), count as usize)
    };
    let (read, status) = match u64::try_from(position) {
        Err(_) => (0, at::kAudioFilePositionError),
        Ok(offset) => match bridge.read_at(offset, out) {
            Ok(n) => (n as u32, NO_ERR),
            Err(_) => (0, at::kAudioFileUnspecifiedError),
        },
    };
    // SAFETY: the caller provides a valid out-pointer.
    unsafe { actual.write(read) };
    status
}

/// AudioToolbox asks for the file size.
///
/// # Safety
/// As for `client` in [`read_proc`].
unsafe extern "C-unwind" fn size_proc(client: NonNull<c_void>) -> i64 {
    // SAFETY: as in `read_proc`.
    let bridge = unsafe { client.cast::<StreamBridge>().as_ref() };
    i64::try_from(bridge.len()).unwrap_or(i64::MAX)
}

/// An open `AudioFile` with the bridge its callbacks read from.
struct File {
    id: at::AudioFileID,
    /// From `Box::into_raw`; freed on drop, after the file is closed.
    bridge: NonNull<StreamBridge>,
}

impl File {
    /// Opens the stream, or returns the OS status.
    fn open(bridge: StreamBridge, hint: u32) -> Result<Self, PlatformError> {
        let bridge = NonNull::from(Box::leak(Box::new(bridge)));
        let mut file = Self {
            id: ptr::null_mut(),
            bridge,
        };
        // SAFETY: the callbacks match their documented signatures, the client pointer stays
        // valid until `file` drops, and the out-pointer is valid for this call. No write
        // callbacks: the file is read-only.
        let status = unsafe {
            at::AudioFileOpenWithCallbacks(
                file.bridge.cast(),
                Some(read_proc),
                None,
                Some(size_proc),
                None,
                hint,
                NonNull::from(&mut file.id),
            )
        };
        if let Some(e) = file.take_error() {
            return Err(PlatformError::Io(e));
        }
        if status != NO_ERR || file.id.is_null() {
            return Err(PlatformError::NotRecognised { status });
        }
        Ok(file)
    }

    fn take_error(&mut self) -> Option<std::io::Error> {
        // SAFETY: the pointer is live until drop, and no OS call is running, so nothing else
        // accesses the bridge.
        unsafe { self.bridge.as_mut() }.take_error()
    }
}

impl Drop for File {
    fn drop(&mut self) {
        if !self.id.is_null() {
            // SAFETY: `id` came from AudioFileOpenWithCallbacks and is closed once, here.
            unsafe { at::AudioFileClose(self.id) };
        }
        // SAFETY: the pointer came from a leaked box, and the file that used it is closed.
        drop(unsafe { Box::from_raw(self.bridge.as_ptr()) });
    }
}

/// Whether AudioToolbox identifies `header` as the start of an audio file.
pub(super) fn recognises(header: &[u8], hint: u32) -> bool {
    let input = Box::new(std::io::Cursor::new(header.to_vec()));
    let Ok(bridge) = StreamBridge::new(input) else {
        return false;
    };
    match File::open(bridge, hint) {
        Ok(_) => true,
        // Its documentation calls this one "malformed, or otherwise not a valid instance of an
        // audio file of its type": the type was identified, the rest is not in the header.
        Err(e) => e.status() == Some(at::kAudioFileInvalidFileError),
    }
}

/// An `ExtAudioFile` decoding from a [`File`].
pub(super) struct Decoder {
    ext: at::ExtAudioFileRef,
    /// Closed after `ext` is disposed of: see `Drop`.
    file: File,
}

// SAFETY: the decoder exclusively owns its OS objects and its bridge (whose stream is `Send`).
// Every use goes through `&mut self`, and AudioToolbox file objects are not tied to the thread
// that made them, so moving the decoder to another thread between calls is sound.
unsafe impl Send for Decoder {}

impl Decoder {
    pub(super) fn open(bridge: StreamBridge, hint: u32) -> Result<Self, PlatformError> {
        let file = File::open(bridge, hint)?;
        let mut this = Self {
            ext: ptr::null_mut(),
            file,
        };
        // SAFETY: `file.id` is an open file that outlives `ext`, and the out-pointer is valid.
        let status = unsafe {
            at::ExtAudioFileWrapAudioFileID(this.file.id, false, NonNull::from(&mut this.ext))
        };
        this.check("ExtAudioFileWrapAudioFileID", status)?;
        if this.ext.is_null() {
            return Err(PlatformError::Os {
                call: "ExtAudioFileWrapAudioFileID",
                status,
            });
        }
        Ok(this)
    }

    /// The stream's own error first: whatever the OS made of it, that is the cause.
    fn check(&mut self, call: &'static str, status: i32) -> Result<(), PlatformError> {
        if let Some(e) = self.file.take_error() {
            return Err(PlatformError::Io(e));
        }
        if status == NO_ERR {
            Ok(())
        } else {
            Err(PlatformError::Os { call, status })
        }
    }

    /// Reads a fixed-size property.
    ///
    /// # Safety
    /// `T` must be the property's documented type, and plain data valid for any bit pattern.
    unsafe fn property<T: Copy>(&mut self, id: u32) -> Result<T, PlatformError> {
        const CALL: &str = "ExtAudioFileGetProperty";
        let mut value = MaybeUninit::<T>::zeroed();
        let mut size = size_of::<T>() as u32;
        // SAFETY: `ext` is open, and `value` is writable for the `size` bytes announced.
        let status = unsafe {
            at::ExtAudioFileGetProperty(
                self.ext,
                id,
                NonNull::from(&mut size),
                NonNull::from(&mut value).cast(),
            )
        };
        self.check(CALL, status)?;
        // SAFETY: zeroed, then possibly overwritten by the OS; the caller promises that any
        // bit pattern is a valid `T`.
        Ok(unsafe { value.assume_init() })
    }

    /// The format of the audio in the file.
    pub(super) fn file_format(&mut self) -> Result<AudioStreamBasicDescription, PlatformError> {
        // SAFETY: the property is documented as an AudioStreamBasicDescription, which holds
        // only numbers.
        unsafe { self.property(at::kExtAudioFileProperty_FileDataFormat) }
    }

    /// The length in frames of the file's format, priming and remainder excluded.
    pub(super) fn length(&mut self) -> Result<i64, PlatformError> {
        // SAFETY: the property is documented as an SInt64.
        unsafe { self.property(at::kExtAudioFileProperty_FileLengthFrames) }
    }

    /// The file's channel labels in file order, or `None` when it has no usable layout.
    pub(super) fn labels(&mut self) -> Option<Vec<u32>> {
        let id = at::kExtAudioFileProperty_FileChannelLayout;
        let ext = self.ext;
        let mut size = 0;
        // SAFETY: `ext` is open, the size pointer is valid, and the writable flag may be null.
        let status =
            unsafe { at::ExtAudioFileGetPropertyInfo(ext, id, &mut size, ptr::null_mut()) };
        if status != NO_ERR {
            return None;
        }
        let raw = fetch_layout(size, |size, data| {
            // SAFETY: `ext` is open and `data` is writable for `size` bytes.
            unsafe { at::ExtAudioFileGetProperty(ext, id, size, data) }
        })?;
        match raw.tag {
            TAG_USE_DESCRIPTIONS => Some(raw.labels),
            TAG_USE_BITMAP => expand(at::kAudioFormatProperty_ChannelLayoutForBitmap, raw.bitmap),
            tag => expand(at::kAudioFormatProperty_ChannelLayoutForTag, tag),
        }
    }

    /// Tags, cue points, loops and the MIDI chunk. Metadata the OS cannot read is left out,
    /// but a stream error while reading it is reported.
    pub(super) fn metadata(&mut self) -> Result<Metadata, PlatformError> {
        let id = self.file.id;
        let mut metadata =
            crate::info::metadata(meta::info(id), &meta::markers(id), &meta::regions(id));
        if let Some(midi) = meta::midi(id) {
            metadata.push(MetadataItem::Other("midi".to_owned(), midi));
        }
        self.check("AudioFileGetProperty", NO_ERR)?;
        Ok(metadata)
    }

    /// Asks for decoded audio in `format`.
    pub(super) fn set_client_format(
        &mut self,
        mut format: AudioStreamBasicDescription,
    ) -> Result<(), PlatformError> {
        // SAFETY: `ext` is open and `format` is readable for the size given.
        let status = unsafe {
            at::ExtAudioFileSetProperty(
                self.ext,
                at::kExtAudioFileProperty_ClientDataFormat,
                size_of::<AudioStreamBasicDescription>() as u32,
                NonNull::from(&mut format).cast(),
            )
        };
        self.check("ExtAudioFileSetProperty", status)
    }

    /// Makes `frame` the next frame [`read`](Self::read) decodes.
    pub(super) fn seek(&mut self, frame: i64) -> Result<(), PlatformError> {
        // SAFETY: `ext` is open.
        let status = unsafe { at::ExtAudioFileSeek(self.ext, frame) };
        self.check("ExtAudioFileSeek", status)
    }

    /// Decodes up to `frames` frames into the start of each plane; 0 means the end.
    pub(super) fn read(
        &mut self,
        planes: &mut Planes,
        frames: usize,
    ) -> Result<usize, PlatformError> {
        let frames = frames.min(planes.frames);
        let mut count = frames as u32;
        let list = planes.buffer_list(frames);
        // SAFETY: `ext` is open with a non-interleaved f32 client format of `planes.channels`
        // channels, and `list` describes that many buffers of `frames` samples each, all
        // borrowed from `planes` for the length of this call.
        let status = unsafe { at::ExtAudioFileRead(self.ext, NonNull::from(&mut count), list) };
        self.check("ExtAudioFileRead", status)?;
        Ok((count as usize).min(frames))
    }
}

impl Drop for Decoder {
    fn drop(&mut self) {
        if !self.ext.is_null() {
            // SAFETY: `ext` came from ExtAudioFileWrapAudioFileID and is disposed of once,
            // here, before the `file` field closes the AudioFile under it.
            unsafe { at::ExtAudioFileDispose(self.ext) };
        }
    }
}

/// Runs an OS "copy this property" call into a buffer of `size` bytes and parses the layout.
fn fetch_layout(
    mut size: u32,
    get: impl FnOnce(NonNull<u32>, NonNull<c_void>) -> i32,
) -> Option<RawLayout> {
    if size == 0 || size > MAX_LAYOUT_BYTES {
        return None;
    }
    // 32-bit words, so the buffer has the structure's alignment.
    let mut words = vec![0u32; (size as usize).div_ceil(4)];
    let data = NonNull::from(words.as_mut_slice()).cast::<c_void>();
    if get(NonNull::from(&mut size), data) != NO_ERR {
        return None;
    }
    let bytes: Vec<u8> = words.iter().flat_map(|w| w.to_ne_bytes()).collect();
    RawLayout::parse(bytes.get(..size as usize)?)
}

/// Has AudioToolbox spell out a layout tag or bitmap as channel labels.
fn expand(property: u32, mut specifier: u32) -> Option<Vec<u32>> {
    let specifier = ptr::from_mut(&mut specifier).cast::<c_void>().cast_const();
    let mut size = 0;
    // SAFETY: the specifier for both properties is a UInt32, live for this call, and the size
    // pointer is valid.
    let status =
        unsafe { at::AudioFormatGetPropertyInfo(property, 4, specifier, NonNull::from(&mut size)) };
    if status != NO_ERR {
        return None;
    }
    let raw = fetch_layout(size, |size, data| {
        // SAFETY: as above, and `data` is writable for `size` bytes.
        unsafe { at::AudioFormatGetProperty(property, 4, specifier, size.as_ptr(), data.as_ptr()) }
    })?;
    (raw.tag == TAG_USE_DESCRIPTIONS).then_some(raw.labels)
}

/// One buffer of f32 samples per channel, with room for the `AudioBufferList` describing them.
pub(super) struct Planes {
    samples: Vec<f32>,
    /// Storage for the variable-length list, in words that give it 8-byte alignment.
    list: Vec<u64>,
    channels: usize,
    frames: usize,
}

impl Planes {
    pub(super) fn new(channels: usize, frames: usize) -> Result<Self, PlatformError> {
        let total = channels
            .checked_mul(frames)
            .ok_or(PlatformError::OutOfMemory)?;
        let bytes = offset_of!(AudioBufferList, mBuffers) + channels * size_of::<AudioBuffer>();
        // At least one whole AudioBufferList, so a pointer to one stays in bounds.
        let words = bytes
            .max(size_of::<AudioBufferList>())
            .div_ceil(size_of::<u64>());
        let mut samples = Vec::new();
        let mut list = Vec::new();
        samples
            .try_reserve_exact(total)
            .map_err(|_| PlatformError::OutOfMemory)?;
        list.try_reserve_exact(words)
            .map_err(|_| PlatformError::OutOfMemory)?;
        samples.resize(total, 0.0);
        list.resize(words, 0);
        Ok(Self {
            samples,
            list,
            channels,
            frames,
        })
    }

    /// The most frames one read can hold.
    pub(super) fn capacity(&self) -> usize {
        self.frames
    }

    /// The samples of file channel `ch`.
    pub(super) fn plane(&self, ch: usize) -> &[f32] {
        &self.samples[ch * self.frames..(ch + 1) * self.frames]
    }

    /// Describes the first `frames` samples of every plane.
    fn buffer_list(&mut self, frames: usize) -> NonNull<AudioBufferList> {
        let base = NonNull::from(self.list.as_mut_slice()).cast::<u8>();
        let list = base.cast::<AudioBufferList>();
        // SAFETY: `new` sized `list` for the header and `channels` buffers, u64 storage is
        // aligned for both structures, and both hold only numbers and raw pointers.
        unsafe {
            ptr::addr_of_mut!((*list.as_ptr()).mNumberBuffers).write(self.channels as u32);
            let buffers = base
                .add(offset_of!(AudioBufferList, mBuffers))
                .cast::<AudioBuffer>();
            for (i, plane) in self.samples.chunks_exact_mut(self.frames).enumerate() {
                buffers.add(i).write(AudioBuffer {
                    mNumberChannels: 1,
                    mDataByteSize: (frames * size_of::<f32>()) as u32,
                    mData: plane.as_mut_ptr().cast(),
                });
            }
        }
        list
    }
}
