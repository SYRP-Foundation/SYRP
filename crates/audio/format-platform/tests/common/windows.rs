// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! AAC files that Media Foundation itself encodes. Its functions are looked up at run time, so
//! that the tests can start, and skip, on a Windows without it.

use std::ffi::c_void;
use std::mem::transmute;
use std::ptr;

use windows::Win32::Media::MediaFoundation::{
    IMFMediaBuffer, IMFMediaType, IMFSample, IMFSinkWriter,
    MF_MT_AAC_AUDIO_PROFILE_LEVEL_INDICATION, MF_MT_AUDIO_AVG_BYTES_PER_SECOND,
    MF_MT_AUDIO_BITS_PER_SAMPLE, MF_MT_AUDIO_BLOCK_ALIGNMENT, MF_MT_AUDIO_NUM_CHANNELS,
    MF_MT_AUDIO_SAMPLES_PER_SECOND, MF_MT_MAJOR_TYPE, MF_MT_SUBTYPE, MF_VERSION, MFAudioFormat_AAC,
    MFAudioFormat_PCM, MFMediaType_Audio, MFSTARTUP_LITE,
};
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx};
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
use windows::core::{GUID, HRESULT, HSTRING, Interface, PCSTR, PCWSTR, s, w};

use super::RATE;

type Raw = *mut c_void;
type Proc = unsafe extern "system" fn() -> isize;

fn find(dll: PCWSTR, name: PCSTR) -> Option<Proc> {
    // SAFETY: NUL-terminated literals naming system DLLs and their exports.
    unsafe { GetProcAddress(LoadLibraryW(dll).ok()?, name) }
}

/// Whether Media Foundation is installed; prints why a test is skipped otherwise.
pub fn available() -> bool {
    let found = find(w!("mfplat.dll"), s!("MFStartup")).is_some()
        && find(w!("mfreadwrite.dll"), s!("MFCreateSinkWriterFromURL")).is_some();
    if !found {
        println!("skipped: Media Foundation is not installed");
    }
    found
}

/// Calls one of the "create an object" functions that take only an out-pointer.
fn create<T: Interface>(name: PCSTR) -> T {
    let mut out: Raw = ptr::null_mut();
    // SAFETY: every caller names a function of this signature that returns a `T`.
    unsafe {
        let f: unsafe extern "system" fn(*mut Raw) -> HRESULT =
            transmute(find(w!("mfplat.dll"), name).unwrap());
        f(&mut out).ok().unwrap();
        T::from_raw(out)
    }
}

fn audio_type(subtype: &GUID, numbers: &[(&GUID, u32)]) -> IMFMediaType {
    let t: IMFMediaType = create(s!("MFCreateMediaType"));
    // SAFETY: live interface and keys.
    unsafe {
        t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio).unwrap();
        t.SetGUID(&MF_MT_SUBTYPE, subtype).unwrap();
        for (key, value) in numbers {
            t.SetUINT32(*key, *value).unwrap();
        }
    }
    t
}

/// Encodes `audio` (1 or 2 channels) as 192 kbit/s AAC in an MPEG-4 file.
pub fn encode_aac(audio: &[Vec<f32>]) -> Vec<u8> {
    use std::sync::atomic::{AtomicU32, Ordering};
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    let path = std::env::temp_dir().join(format!("syrp-mf-{}-{id}.mp4", std::process::id()));
    let (channels, rate) = (audio.len() as u32, RATE as u32);
    // SAFETY: documented signatures and live arguments; startup and shutdown are paired.
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let startup: unsafe extern "system" fn(u32, u32) -> HRESULT =
            transmute(find(w!("mfplat.dll"), s!("MFStartup")).unwrap());
        let shutdown: unsafe extern "system" fn() -> HRESULT =
            transmute(find(w!("mfplat.dll"), s!("MFShutdown")).unwrap());
        let writer_from_url: unsafe extern "system" fn(PCWSTR, Raw, Raw, *mut Raw) -> HRESULT =
            transmute(find(w!("mfreadwrite.dll"), s!("MFCreateSinkWriterFromURL")).unwrap());
        startup(MF_VERSION, MFSTARTUP_LITE).ok().unwrap();
        {
            let url = HSTRING::from(path.as_path());
            let mut out: Raw = ptr::null_mut();
            writer_from_url(
                PCWSTR(url.as_ptr()),
                ptr::null_mut(),
                ptr::null_mut(),
                &mut out,
            )
            .ok()
            .unwrap();
            let writer = IMFSinkWriter::from_raw(out);
            let common = [
                (&MF_MT_AUDIO_NUM_CHANNELS, channels),
                (&MF_MT_AUDIO_SAMPLES_PER_SECOND, rate),
                (&MF_MT_AUDIO_BITS_PER_SAMPLE, 16),
            ];
            let aac = [
                (&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, 24_000),
                (&MF_MT_AAC_AUDIO_PROFILE_LEVEL_INDICATION, 0x29),
            ];
            let pcm = [
                (&MF_MT_AUDIO_BLOCK_ALIGNMENT, 2 * channels),
                (&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, 2 * channels * rate),
            ];
            let output = audio_type(&MFAudioFormat_AAC, &[&common[..], &aac].concat());
            let input = audio_type(&MFAudioFormat_PCM, &[&common[..], &pcm].concat());
            let stream = writer.AddStream(&output).unwrap();
            writer.SetInputMediaType(stream, &input, None).unwrap();
            writer.BeginWriting().unwrap();
            let frames = audio[0].len();
            let time = |frame: usize| (frame as f64 * 1e7 / RATE) as i64;
            for start in (0..frames).step_by(4800) {
                let end = (start + 4800).min(frames);
                let bytes: Vec<u8> = (start..end)
                    .flat_map(|i| audio.iter().map(move |ch| (ch[i] * 32768.0) as i16))
                    .flat_map(i16::to_le_bytes)
                    .collect();
                let buffer = memory_buffer(&bytes);
                let sample: IMFSample = create(s!("MFCreateSample"));
                sample.AddBuffer(&buffer).unwrap();
                sample.SetSampleTime(time(start)).unwrap();
                sample.SetSampleDuration(time(end) - time(start)).unwrap();
                writer.WriteSample(stream, &sample).unwrap();
            }
            writer.Finalize().unwrap();
        }
        shutdown().ok().unwrap();
    }
    let bytes = std::fs::read(&path).unwrap();
    let _ = std::fs::remove_file(&path);
    bytes
}

fn memory_buffer(bytes: &[u8]) -> IMFMediaBuffer {
    let mut out: Raw = ptr::null_mut();
    // SAFETY: the documented signature; the locked buffer holds at least `bytes.len()` bytes.
    unsafe {
        let f: unsafe extern "system" fn(u32, *mut Raw) -> HRESULT =
            transmute(find(w!("mfplat.dll"), s!("MFCreateMemoryBuffer")).unwrap());
        f(bytes.len() as u32, &mut out).ok().unwrap();
        let buffer = IMFMediaBuffer::from_raw(out);
        let mut data = ptr::null_mut();
        buffer.Lock(&mut data, None, None).unwrap();
        ptr::copy_nonoverlapping(bytes.as_ptr(), data, bytes.len());
        buffer.Unlock().unwrap();
        buffer.SetCurrentLength(bytes.len() as u32).unwrap();
        buffer
    }
}

/// One MPEG-4 box.
fn mp4_box(name: &[u8; 4], body: &[u8]) -> Vec<u8> {
    let size = (body.len() as u32 + 8).to_be_bytes();
    [&size[..], name, body].concat()
}

/// Adds iTunes-style tags to an MPEG-4 file whose `moov` box comes last, so that nothing the
/// file points at moves. `track` is the track number.
pub fn add_tags(mut file: Vec<u8>, texts: &[(&[u8; 4], &str)], track: u8) -> Vec<u8> {
    let data = |kind: u32, value: &[u8]| {
        mp4_box(b"data", &[&kind.to_be_bytes()[..], &[0; 4], value].concat())
    };
    let mut items: Vec<u8> = texts
        .iter()
        .flat_map(|(name, text)| mp4_box(name, &data(1, text.as_bytes())))
        .collect();
    items.extend(mp4_box(b"trkn", &data(0, &[0, 0, 0, track, 0, 0, 0, 0])));
    let handler = mp4_box(b"hdlr", &[&[0; 8][..], b"mdirappl", &[0; 9]].concat());
    let meta = [&[0; 4][..], &handler, &mp4_box(b"ilst", &items)].concat();
    let user_data = mp4_box(b"udta", &mp4_box(b"meta", &meta));
    let mut at = 0;
    loop {
        let size = u32::from_be_bytes(file[at..at + 4].try_into().unwrap()) as usize;
        if &file[at + 4..at + 8] == b"moov" {
            assert_eq!(at + size, file.len(), "moov is not the last box");
            let grown = (size + user_data.len()) as u32;
            file[at..at + 4].copy_from_slice(&grown.to_be_bytes());
            file.extend(user_data);
            return file;
        }
        at += size;
    }
}
