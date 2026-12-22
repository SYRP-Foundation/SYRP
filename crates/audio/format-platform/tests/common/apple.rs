// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! Test files that AudioToolbox itself encodes, in memory.

use std::ffi::c_void;
use std::ptr::{self, NonNull};

use objc2_core_foundation::{CFDictionary, CFRetained, CFString};

use super::RATE;
use objc2_audio_toolbox as at;
use objc2_core_audio_types as ca;

/// What to encode.
#[derive(Clone, Copy, Debug)]
pub enum Kind {
    AacM4a,
    Alac16M4a,
    CafF32,
}

fn description(
    kind: Kind,
    channels: u32,
) -> (at::AudioFileTypeID, ca::AudioStreamBasicDescription) {
    let mut d = ca::AudioStreamBasicDescription {
        mSampleRate: RATE,
        mFormatID: ca::kAudioFormatMPEG4AAC,
        mFormatFlags: 0,
        mBytesPerPacket: 0,
        mFramesPerPacket: 1024,
        mBytesPerFrame: 0,
        mChannelsPerFrame: channels,
        mBitsPerChannel: 0,
        mReserved: 0,
    };
    match kind {
        Kind::AacM4a => (at::kAudioFileM4AType, d),
        Kind::Alac16M4a => {
            d.mFormatID = ca::kAudioFormatAppleLossless;
            d.mFormatFlags = ca::kAppleLosslessFormatFlag_16BitSourceData;
            d.mFramesPerPacket = 4096;
            (at::kAudioFileM4AType, d)
        }
        Kind::CafF32 => (at::kAudioFileCAFType, float(channels, false)),
    }
}

fn float(channels: u32, planar: bool) -> ca::AudioStreamBasicDescription {
    let frame = if planar { 4 } else { 4 * channels };
    let planar = if planar {
        ca::kAudioFormatFlagIsNonInterleaved
    } else {
        0
    };
    ca::AudioStreamBasicDescription {
        mSampleRate: RATE,
        mFormatID: ca::kAudioFormatLinearPCM,
        mFormatFlags: ca::kAudioFormatFlagsNativeFloatPacked | planar,
        mBytesPerPacket: frame,
        mFramesPerPacket: 1,
        mBytesPerFrame: frame,
        mChannelsPerFrame: channels,
        mBitsPerChannel: 32,
        mReserved: 0,
    }
}

unsafe extern "C-unwind" fn read(
    client: NonNull<c_void>,
    pos: i64,
    count: u32,
    buffer: NonNull<c_void>,
    actual: NonNull<u32>,
) -> i32 {
    // SAFETY: `client` is the Vec given to AudioFileInitializeWithCallbacks, only used inside
    // callbacks while the file is open.
    let data = unsafe { client.cast::<Vec<u8>>().as_ref() };
    let from = (pos.max(0) as usize).min(data.len());
    let n = (count as usize).min(data.len() - from);
    // SAFETY: `n` bytes are readable from `from`, and the OS gives `count` >= `n` writable ones.
    unsafe {
        ptr::copy_nonoverlapping(data[from..].as_ptr(), buffer.as_ptr().cast(), n);
        actual.write(n as u32);
    }
    0
}

unsafe extern "C-unwind" fn write(
    client: NonNull<c_void>,
    pos: i64,
    count: u32,
    buffer: NonNull<c_void>,
    actual: NonNull<u32>,
) -> i32 {
    // SAFETY: as in `read`; the OS gives `count` readable bytes.
    let (data, bytes) = unsafe {
        (
            client.cast::<Vec<u8>>().as_mut(),
            std::slice::from_raw_parts(buffer.as_ptr().cast::<u8>(), count as usize),
        )
    };
    let (from, to) = (pos as usize, pos as usize + bytes.len());
    if data.len() < to {
        data.resize(to, 0);
    }
    data[from..to].copy_from_slice(bytes);
    // SAFETY: valid out-pointer.
    unsafe { actual.write(count) };
    0
}

unsafe extern "C-unwind" fn size(client: NonNull<c_void>) -> i64 {
    // SAFETY: as in `read`.
    unsafe { client.cast::<Vec<u8>>().as_ref() }.len() as i64
}

unsafe extern "C-unwind" fn set_size(client: NonNull<c_void>, size: i64) -> i32 {
    // SAFETY: as in `read`.
    unsafe { client.cast::<Vec<u8>>().as_mut() }.resize(size as usize, 0);
    0
}

#[track_caller]
fn ok(status: i32) {
    assert_eq!(
        status,
        0,
        "AudioToolbox failed: {:?}",
        status.to_be_bytes().map(char::from)
    );
}

/// Encodes `audio` with AudioToolbox and returns the file's bytes.
pub fn encode(kind: Kind, audio: &[Vec<f32>]) -> Vec<u8> {
    encode_with(kind, audio, |_| ())
}

/// As [`encode`], letting `extra` add metadata to the open file before the audio.
pub fn encode_with(kind: Kind, audio: &[Vec<f32>], extra: impl FnOnce(at::AudioFileID)) -> Vec<u8> {
    let channels = audio.len() as u32;
    let (file_type, mut format) = description(kind, channels);
    let mut client = float(channels, true);
    let mut bytes = Box::new(Vec::<u8>::new());
    let mut file: at::AudioFileID = ptr::null_mut();
    let mut ext: at::ExtAudioFileRef = ptr::null_mut();
    // SAFETY: the pointers are valid for each call; `bytes` outlives the file; the objects are
    // used in order and closed once.
    unsafe {
        ok(at::AudioFileInitializeWithCallbacks(
            NonNull::from(&mut *bytes).cast(),
            Some(read),
            Some(write),
            Some(size),
            Some(set_size),
            file_type,
            NonNull::from(&mut format),
            at::AudioFileFlags(0),
            NonNull::from(&mut file),
        ));
        extra(file);
        ok(at::ExtAudioFileWrapAudioFileID(
            file,
            true,
            NonNull::from(&mut ext),
        ));
        ok(at::ExtAudioFileSetProperty(
            ext,
            at::kExtAudioFileProperty_ClientDataFormat,
            size_of_val(&client) as u32,
            NonNull::from(&mut client).cast(),
        ));
        let frames = audio[0].len();
        for start in (0..frames).step_by(4096) {
            let n = (frames - start).min(4096);
            // Room for the list header and eight buffers, 8-byte aligned.
            let mut list = [0u64; 1 + 2 * 8];
            assert!(audio.len() <= 8);
            let head = NonNull::from(&mut list).cast::<ca::AudioBufferList>();
            head.cast::<u32>().write(channels);
            let buffers = head.cast::<u64>().add(1).cast::<ca::AudioBuffer>();
            for (i, ch) in audio.iter().enumerate() {
                buffers.add(i).write(ca::AudioBuffer {
                    mNumberChannels: 1,
                    mDataByteSize: 4 * n as u32,
                    mData: ch[start..start + n].as_ptr().cast_mut().cast(),
                });
            }
            ok(at::ExtAudioFileWrite(ext, n as u32, head));
        }
        ok(at::ExtAudioFileDispose(ext));
        ok(at::AudioFileClose(file));
    }
    *bytes
}

/// Sets an info dictionary, two markers, a looped and a plain region, and a MIDI chunk.
pub fn add_metadata(file: at::AudioFileID, info: &[(&str, &str)], midi: &[u8]) {
    let strings = |s: &str| CFString::from_str(s);
    let keys: Vec<_> = info.iter().map(|(k, _)| strings(k)).collect();
    let values: Vec<_> = info.iter().map(|(_, v)| strings(v)).collect();
    let dictionary = CFDictionary::from_slices(
        &keys.iter().map(|k| &**k).collect::<Vec<&CFString>>(),
        &values.iter().map(|v| &**v).collect::<Vec<&CFString>>(),
    );
    let names = [strings("verse"), strings("chorus"), strings("region")];
    let marker = |id: i32, frame: f64, name: usize| at::AudioFileMarker {
        mFramePosition: frame,
        mName: CFRetained::as_ptr(&names[name]).as_ptr(),
        mMarkerID: id,
        mSMPTETime: at::AudioFile_SMPTE_Time {
            mHours: 0,
            mMinutes: 0,
            mSeconds: 0,
            mFrames: 0,
            mSubFrameSampleOffset: 0,
        },
        mType: at::kAudioFileMarkerType_Generic,
        mReserved: 0,
        mChannel: 0,
    };
    /// A region with two markers instead of the declared one.
    #[repr(C)]
    struct Region(at::AudioFileRegion, at::AudioFileMarker);
    #[repr(C)]
    struct List<T, const N: usize>(u32, u32, [T; N]);
    let region = |id: u32, flags: u32, from: f64, to: f64| {
        Region(
            at::AudioFileRegion {
                mRegionID: id,
                mName: CFRetained::as_ptr(&names[2]),
                mFlags: at::AudioFileRegionFlags(flags),
                mNumberMarkers: 2,
                mMarkers: [marker(10, from, 2)],
            },
            marker(11, to, 2),
        )
    };
    let markers = List(0, 2, [marker(1, 1000.0, 0), marker(2, 2000.0, 1)]);
    let regions = List(
        0,
        2,
        [region(1, 3, 100.0, 200.0), region(2, 2, 300.0, 400.0)],
    );
    set(
        file,
        at::kAudioFilePropertyInfoDictionary,
        &CFRetained::as_ptr(&dictionary),
    );
    set(file, at::kAudioFilePropertyMarkerList, &markers);
    set(file, at::kAudioFilePropertyRegionList, &regions);
    // SAFETY: an open file and readable bytes.
    ok(unsafe {
        at::AudioFileSetUserData(
            file,
            u32::from_be_bytes(*b"midi"),
            0,
            midi.len() as u32,
            NonNull::from(midi).cast(),
        )
    });
}

#[track_caller]
fn set<T>(file: at::AudioFileID, property: u32, value: &T) {
    // SAFETY: an open file, and `value` is the property's structure, readable for its size.
    ok(unsafe {
        at::AudioFileSetProperty(
            file,
            property,
            size_of::<T>() as u32,
            NonNull::from(value).cast(),
        )
    });
}
