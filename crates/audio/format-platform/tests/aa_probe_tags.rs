//! Temporary measurements; never merged.
#![cfg(windows)]
#![allow(clippy::all)]
mod common;
use common::windows::{add_tags, encode_aac};
use common::{tone16, wav16};
use std::ffi::c_void;
use std::fmt::Write;
use std::mem::transmute;
use std::ptr;
use ::windows::Win32::Foundation::PROPERTYKEY;
use ::windows::Win32::Media::MediaFoundation::*;
use ::windows::Win32::System::Com::StructuredStorage::PropVariantToStringAlloc;
use ::windows::Win32::System::Com::*;
use ::windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
use ::windows::Win32::UI::Shell::PropertiesSystem::*;
use ::windows::core::{GUID, HRESULT, HSTRING, Interface, PCSTR, PCWSTR, Result, s, w};
type Raw = *mut c_void;
type Hr2 = unsafe extern "system" fn(Raw, *mut Raw) -> HRESULT;
type Hr3 = unsafe extern "system" fn(Raw, Raw, *mut Raw) -> HRESULT;
unsafe fn find(d: PCWSTR, n: PCSTR) -> unsafe extern "system" fn() -> isize {
    unsafe { GetProcAddress(LoadLibraryW(d).unwrap(), n).unwrap() }
}
fn boxes(b: &[u8], depth: usize, s: &mut String) {
    let mut at = 0;
    while at + 8 <= b.len() {
        let n = u32::from_be_bytes(b[at..at + 4].try_into().unwrap()) as usize;
        let name = String::from_utf8_lossy(&b[at + 4..at + 8]).to_string();
        writeln!(s, "{:w$}{name} {n}", "", w = depth * 2).unwrap();
        if n < 8 || at + n > b.len() { return; }
        if ["moov", "udta", "trak"].contains(&&name[..]) { boxes(&b[at + 8..at + n], depth + 1, s); }
        if name == "meta" { boxes(&b[at + 12..at + n], depth + 1, s); }
        at += n;
    }
}
unsafe fn store(s: &mut String, st: &IPropertyStore) {
    unsafe {
        let n = st.GetCount();
        writeln!(s, "    store count {n:?}").unwrap();
        for i in 0..n.unwrap_or(0) {
            let mut k = PROPERTYKEY::default();
            if st.GetAt(i, &mut k).is_err() { continue; }
            let v = st.GetValue(&k).map(|v| PropVariantToStringAlloc(&v).map(|w| w.to_string().unwrap_or_default()));
            writeln!(s, "      {:?}/{} {v:?}", k.fmtid, k.pid).unwrap();
        }
    }
}
unsafe fn look(s: &mut String, r: Result<IMFSourceReader>) {
    unsafe {
        let r = match r { Ok(r) => r, Err(e) => { writeln!(s, "    reader {e:?}").unwrap(); return; } };
        let ms = MF_SOURCE_READER_MEDIASOURCE.0 as u32;
        let mut out: Raw = ptr::null_mut();
        let hr = r.GetServiceForStream(ms, &MF_PROPERTY_HANDLER_SERVICE, &IPropertyStore::IID, &mut out);
        writeln!(s, "    property service {hr:?}").unwrap();
        if hr.is_ok() && !out.is_null() { store(s, &IPropertyStore::from_raw(out)); }
        let mut out: Raw = ptr::null_mut();
        let hr = r.GetServiceForStream(ms, &MF_METADATA_PROVIDER_SERVICE, &IMFMetadataProvider::IID, &mut out);
        writeln!(s, "    metadata service {hr:?}").unwrap();
        if hr.is_err() || out.is_null() { return; }
        let p = IMFMetadataProvider::from_raw(out);
        let mut out: Raw = ptr::null_mut();
        let hr = r.GetServiceForStream(ms, &GUID::zeroed(), &IMFMediaSource::IID, &mut out);
        if hr.is_err() { writeln!(s, "    source {hr:?}").unwrap(); return; }
        let src = IMFMediaSource::from_raw(out);
        let pd = src.CreatePresentationDescriptor().unwrap();
        match p.GetMFMetadata(&pd, 0, 0) {
            Err(e) => writeln!(s, "    metadata {e:?}").unwrap(),
            Ok(m) => match m.GetAllPropertyNames() {
                Err(e) => writeln!(s, "    names {e:?}").unwrap(),
                Ok(v) => writeln!(s, "    names vt {:?} {:?}", v.vt(), PropVariantToStringAlloc(&v).map(|w| w.to_string().unwrap_or_default())).unwrap(),
            },
        }
    }
}
#[test]
fn zz_probe() {
    let mut s = String::from("\nPROBE-BEGIN\n");
    let plain = encode_aac(&tone16(2, 5000));
    boxes(&plain, 0, &mut s);
    let tagged = add_tags(plain, &[(b"\xA9nam", "Tone"), (b"\xA9ART", "Me"), (b"\xA9day", "2026")], 3);
    boxes(&tagged, 0, &mut s);
    let mut wav = wav16(&tone16(2, 5000));
    wav.extend(b"LIST\x14\0\0\0INFOINAM\x08\0\0\0WaveTon\0");
    let n = (wav.len() - 8) as u32;
    wav[4..8].copy_from_slice(&n.to_le_bytes());
    let mut frame = vec![0u8; 417];
    frame[..4].copy_from_slice(&[0xFF, 0xFB, 0x90, 0x64]);
    let mut mp3 = b"ID3\x03\0\0\0\0\0\x20TIT2\0\0\0\x05\0\0\0TuneTPE1\0\0\0\x03\0\0\0Us".to_vec();
    let used = mp3.len() - 10;
    mp3[9] = used as u8;
    for _ in 0..200 { mp3.extend(&frame); }
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let startup: unsafe extern "system" fn(u32, u32) -> HRESULT = transmute(find(w!("mfplat.dll"), s!("MFStartup")));
        startup(MF_VERSION, MFSTARTUP_LITE).ok().unwrap();
        let mem: unsafe extern "system" fn(*const u8, u32) -> Raw = transmute(find(w!("shlwapi.dll"), s!("SHCreateMemStream")));
        let bs: Hr2 = transmute(find(w!("mfplat.dll"), s!("MFCreateMFByteStreamOnStream")));
        let from_bs: Hr3 = transmute(find(w!("mfreadwrite.dll"), s!("MFCreateSourceReaderFromByteStream")));
        let from_url: unsafe extern "system" fn(PCWSTR, Raw, *mut Raw) -> HRESULT = transmute(find(w!("mfreadwrite.dll"), s!("MFCreateSourceReaderFromURL")));
        let shell: unsafe extern "system" fn(PCWSTR, Raw, i32, *const GUID, *mut Raw) -> HRESULT = transmute(find(w!("shell32.dll"), s!("SHGetPropertyStoreFromParsingName")));
        for (name, mime, b) in [("mp4", "audio/mp4", &tagged), ("wav", "audio/wav", &wav), ("mp3", "audio/mpeg", &mp3)] {
            for mode in 0..3 {
                writeln!(s, "{name} memory stream, attributes mode {mode}").unwrap();
                let st = IStream::from_raw(mem(b.as_ptr(), b.len() as u32));
                let mut out: Raw = ptr::null_mut();
                bs(st.as_raw(), &mut out).ok().unwrap();
                let stream = IMFByteStream::from_raw(out);
                let a: Result<IMFAttributes> = stream.cast();
                if let Ok(a) = &a {
                    if mode >= 1 { let _ = a.SetString(&MF_BYTESTREAM_CONTENT_TYPE, &HSTRING::from(mime)); }
                    if mode >= 2 { let _ = a.SetString(&MF_BYTESTREAM_ORIGIN_NAME, &HSTRING::from(format!("C:\\x.{name}"))); }
                } else { writeln!(s, "    no attributes").unwrap(); }
                let mut out: Raw = ptr::null_mut();
                let hr = from_bs(stream.as_raw(), ptr::null_mut(), &mut out);
                look(&mut s, hr.ok().map(|_| IMFSourceReader::from_raw(out)));
            }
            let path = std::env::temp_dir().join(format!("syrp-probe.{name}"));
            std::fs::write(&path, b).unwrap();
            let url = HSTRING::from(path.as_path());
            writeln!(s, "{name} url").unwrap();
            let mut out: Raw = ptr::null_mut();
            let hr = from_url(PCWSTR(url.as_ptr()), ptr::null_mut(), &mut out);
            look(&mut s, hr.ok().map(|_| IMFSourceReader::from_raw(out)));
            let mut out: Raw = ptr::null_mut();
            let hr = shell(PCWSTR(url.as_ptr()), ptr::null_mut(), 0, &IPropertyStore::IID, &mut out);
            writeln!(s, "{name} shell {hr:?}").unwrap();
            if hr.is_ok() { store(&mut s, &IPropertyStore::from_raw(out)); }
        }
    }
    panic!("{} PROBE-END", s.replace("\n", " ~ "));
}
