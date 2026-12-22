// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! The bridge as a read-only COM `IStream`, which Media Foundation wraps as a byte stream.

use std::ffi::c_void;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use windows::Win32::Foundation::{
    E_NOTIMPL, S_OK, STG_E_ACCESSDENIED, STG_E_INVALIDFUNCTION, STG_E_INVALIDPOINTER,
    STG_E_READFAULT,
};
use windows::Win32::System::Com::{
    ISequentialStream_Impl, IStream, IStream_Impl, LOCKTYPE, STATFLAG, STATSTG, STGC, STGTY_STREAM,
    STREAM_SEEK, STREAM_SEEK_CUR, STREAM_SEEK_END, STREAM_SEEK_SET,
};
use windows::core::{HRESULT, Ref, Result, implement};

use crate::bridge::StreamBridge;

/// The bridge, shared by the COM streams (called on Media Foundation's worker threads) and the
/// reader, which collects the stream's error from it.
#[derive(Clone)]
pub(super) struct SharedBridge(Arc<Mutex<StreamBridge>>);

impl SharedBridge {
    pub(super) fn new(bridge: StreamBridge) -> Self {
        Self(Arc::new(Mutex::new(bridge)))
    }

    fn lock(&self) -> MutexGuard<'_, StreamBridge> {
        lock(&self.0)
    }

    pub(super) fn take_error(&self) -> Option<std::io::Error> {
        self.lock().take_error()
    }

    /// A COM stream over this bridge, at position 0. Every stream has its own position.
    pub(super) fn stream(&self) -> IStream {
        ComStream::at(self, 0)
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

#[implement(IStream)]
struct ComStream {
    bridge: SharedBridge,
    /// The next byte to read; it may be past the end.
    pos: Mutex<u64>,
}

impl ComStream {
    fn at(bridge: &SharedBridge, pos: u64) -> IStream {
        let (bridge, pos) = (bridge.clone(), Mutex::new(pos));
        Self { bridge, pos }.into()
    }
}

impl ISequentialStream_Impl for ComStream_Impl {
    fn Read(&self, pv: *mut c_void, cb: u32, pcbread: *mut u32) -> HRESULT {
        if pv.is_null() {
            return STG_E_INVALIDPOINTER;
        }
        // SAFETY: the caller gives `cb` writable bytes at `pv`. They may be uninitialised, so
        // they are zeroed before they are viewed as a slice.
        let buf = unsafe {
            pv.cast::<u8>().write_bytes(0, cb as usize);
            std::slice::from_raw_parts_mut(pv.cast::<u8>(), cb as usize)
        };
        let mut pos = lock(&self.pos);
        let (n, result) = match self.bridge.lock().read_at(*pos, buf) {
            Ok(n) => (n, S_OK),
            Err(_) => (0, STG_E_READFAULT),
        };
        *pos += n as u64;
        if !pcbread.is_null() {
            // SAFETY: a non-null out-pointer from the caller.
            unsafe { pcbread.write(n as u32) };
        }
        result
    }

    fn Write(&self, _pv: *const c_void, _cb: u32, _pcbwritten: *mut u32) -> HRESULT {
        STG_E_ACCESSDENIED
    }
}

impl IStream_Impl for ComStream_Impl {
    fn Seek(&self, offset: i64, origin: STREAM_SEEK, new_position: *mut u64) -> Result<()> {
        let mut pos = lock(&self.pos);
        let base = match origin {
            STREAM_SEEK_SET => 0,
            STREAM_SEEK_CUR => *pos,
            STREAM_SEEK_END => self.bridge.lock().len(),
            _ => return Err(STG_E_INVALIDFUNCTION.into()),
        };
        *pos = base
            .checked_add_signed(offset)
            .ok_or(STG_E_INVALIDFUNCTION)?;
        if !new_position.is_null() {
            // SAFETY: a non-null out-pointer from the caller.
            unsafe { new_position.write(*pos) };
        }
        Ok(())
    }

    fn SetSize(&self, _size: u64) -> Result<()> {
        Err(STG_E_ACCESSDENIED.into())
    }

    fn CopyTo(&self, _to: Ref<'_, IStream>, _cb: u64, _r: *mut u64, _w: *mut u64) -> Result<()> {
        Err(E_NOTIMPL.into())
    }

    fn Commit(&self, _flags: &STGC) -> Result<()> {
        Ok(())
    }

    fn Revert(&self) -> Result<()> {
        Err(E_NOTIMPL.into())
    }

    fn LockRegion(&self, _offset: u64, _cb: u64, _kind: &LOCKTYPE) -> Result<()> {
        Err(STG_E_INVALIDFUNCTION.into())
    }

    fn UnlockRegion(&self, _offset: u64, _cb: u64, _kind: u32) -> Result<()> {
        Err(STG_E_INVALIDFUNCTION.into())
    }

    fn Stat(&self, stat: *mut STATSTG, _flags: &STATFLAG) -> Result<()> {
        if stat.is_null() {
            return Err(STG_E_INVALIDPOINTER.into());
        }
        // Mode 0 is "read"; there is no name to report.
        let value = STATSTG {
            r#type: STGTY_STREAM.0 as u32,
            cbSize: self.bridge.lock().len(),
            ..Default::default()
        };
        // SAFETY: a non-null out-pointer from the caller, which may be uninitialised.
        unsafe { stat.write(value) };
        Ok(())
    }

    fn Clone(&self) -> Result<IStream> {
        Ok(ComStream::at(&self.bridge, *lock(&self.pos)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn b4_the_com_stream_reads_seeks_and_refuses_writes() {
        let bytes: Vec<u8> = (0..100).collect();
        let bridge = StreamBridge::new(Box::new(std::io::Cursor::new(bytes))).unwrap();
        let stream = SharedBridge::new(bridge).stream();
        let mut buf = [0u8; 8];
        let (mut n, mut pos) = (0, 0);
        let data = buf.as_mut_ptr().cast();
        // SAFETY: every pointer is to a live local of the size given.
        unsafe {
            stream.Seek(-4, STREAM_SEEK_END, Some(&mut pos)).unwrap();
            stream.Read(data, 8, Some(&mut n)).unwrap();
            assert_eq!((pos, n), (96, 4));
            stream.Read(data, 8, Some(&mut n)).unwrap();
            assert_eq!(n, 0);
            stream.Seek(500, STREAM_SEEK_SET, None).unwrap();
            stream.Read(data, 8, Some(&mut n)).unwrap();
            assert_eq!(n, 0);
            assert!(stream.Seek(-501, STREAM_SEEK_CUR, None).is_err());
            assert!(stream.Write(data, 8, None).is_err());
            assert!(stream.SetSize(0).is_err());
            let mut stat = STATSTG::default();
            stream.Stat(&mut stat, STATFLAG(1)).unwrap();
            assert_eq!(stat.cbSize, 100);
            // A clone starts where the original is, then moves by itself.
            stream.Seek(10, STREAM_SEEK_SET, None).unwrap();
            let copy = stream.Clone().unwrap();
            copy.Read(data, 8, None).unwrap();
            assert_eq!(buf, [10, 11, 12, 13, 14, 15, 16, 17]);
            stream.Read(data, 1, None).unwrap();
            assert_eq!(buf[0], 10);
        }
    }
}
