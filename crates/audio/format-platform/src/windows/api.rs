// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! Loading and starting Media Foundation.
//!
//! The DLLs are loaded at run time, not linked: an application linked to them does not start
//! at all on Windows editions without Media Foundation.

use std::ffi::c_void;
use std::mem::transmute;
use std::ptr;
use std::sync::{Mutex, OnceLock, PoisonError};

use windows::Win32::Foundation::E_NOINTERFACE;
use windows::Win32::Media::MediaFoundation::{
    IMFByteStream, IMFMediaType, IMFSourceReader, MF_VERSION, MFSTARTUP_LITE,
};
use windows::Win32::System::Com::{
    CO_MTA_USAGE_COOKIE, CoDecrementMTAUsage, CoIncrementMTAUsage, IStream,
};
use windows::Win32::System::LibraryLoader::{
    GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW,
};
use windows::core::{Error, HRESULT, Interface, PCSTR, PCWSTR, Result, s, w};

use crate::PlatformError;

type Raw = *mut c_void;

type Startup = unsafe extern "system" fn(u32, u32) -> HRESULT;
type Shutdown = unsafe extern "system" fn() -> HRESULT;
type Create = unsafe extern "system" fn(*mut Raw) -> HRESULT;
type CreateFrom = unsafe extern "system" fn(Raw, *mut Raw) -> HRESULT;
type CreateFromWith = unsafe extern "system" fn(Raw, Raw, *mut Raw) -> HRESULT;

/// The Media Foundation functions this crate calls, with their documented signatures.
#[derive(Clone, Copy)]
struct Functions {
    startup: Startup,
    shutdown: Shutdown,
    create_media_type: Create,
    create_byte_stream: CreateFrom,
    create_reader: CreateFromWith,
}

pub(super) type Proc = unsafe extern "system" fn() -> isize;

/// Finds one exported function, loading its system DLL. The DLL stays loaded for good.
pub(super) fn find(dll: PCWSTR, name: PCSTR) -> Result<Proc> {
    // SAFETY: both names are NUL-terminated literals; only system32 is searched, so no DLL
    // planted beside the application is loaded.
    unsafe {
        let module = LoadLibraryExW(dll, None, LOAD_LIBRARY_SEARCH_SYSTEM32)?;
        GetProcAddress(module, name).ok_or_else(Error::from_thread)
    }
}

impl Functions {
    fn load() -> Result<Self> {
        let plat = w!("mfplat.dll");
        // SAFETY: each function has the documented signature its field declares, and all
        // function pointers have the same size.
        unsafe {
            Ok(Self {
                startup: transmute::<Proc, Startup>(find(plat, s!("MFStartup"))?),
                shutdown: transmute::<Proc, Shutdown>(find(plat, s!("MFShutdown"))?),
                create_media_type: transmute::<Proc, Create>(find(plat, s!("MFCreateMediaType"))?),
                create_byte_stream: transmute::<Proc, CreateFrom>(find(
                    plat,
                    s!("MFCreateMFByteStreamOnStream"),
                )?),
                create_reader: transmute::<Proc, CreateFromWith>(find(
                    w!("mfreadwrite.dll"),
                    s!("MFCreateSourceReaderFromByteStream"),
                )?),
            })
        }
    }

    fn get() -> Result<Self> {
        static LOADED: OnceLock<Result<Functions>> = OnceLock::new();
        LOADED.get_or_init(Self::load).clone()
    }
}

/// The process-wide users of Media Foundation.
struct Users {
    count: usize,
    /// Keeps a multithreaded COM apartment alive, so that the caller's thread needs no COM
    /// setup of its own. Stored as an address because the cookie is a bare pointer.
    mta: usize,
}

static USERS: Mutex<Users> = Mutex::new(Users { count: 0, mta: 0 });

/// A share in the running Media Foundation: the first one starts it, the last one stops it.
pub(super) struct Session {
    functions: Functions,
}

impl Session {
    pub(super) fn start() -> std::result::Result<Self, PlatformError> {
        let unavailable = |e: Error| PlatformError::Unavailable { status: e.code().0 };
        let functions = Functions::get().map_err(unavailable)?;
        let mut users = USERS.lock().unwrap_or_else(PoisonError::into_inner);
        if users.count == 0 {
            // SAFETY: plain call; the cookie is given back exactly once, below or in `drop`.
            let cookie = unsafe { CoIncrementMTAUsage() }.map_err(unavailable)?;
            // SAFETY: the documented arguments. Paired with the MFShutdown in `drop`.
            let started = unsafe { (functions.startup)(MF_VERSION, MFSTARTUP_LITE) }.ok();
            if let Err(e) = started {
                // SAFETY: the cookie from above.
                let _ = unsafe { CoDecrementMTAUsage(cookie) };
                return Err(unavailable(e));
            }
            users.mta = cookie.0 as usize;
        }
        users.count += 1;
        Ok(Self { functions })
    }

    /// How many sessions are running.
    #[cfg(test)]
    pub(super) fn users() -> usize {
        USERS.lock().unwrap_or_else(PoisonError::into_inner).count
    }

    pub(super) fn media_type(&self) -> Result<IMFMediaType> {
        // SAFETY: the documented signature: one out-pointer, which receives an IMFMediaType.
        unsafe { created(|out| (self.functions.create_media_type)(out)) }
    }

    pub(super) fn byte_stream(&self, stream: &IStream) -> Result<IMFByteStream> {
        // SAFETY: `stream` is a live IStream, which the byte stream references itself.
        unsafe { created(|out| (self.functions.create_byte_stream)(stream.as_raw(), out)) }
    }

    pub(super) fn source_reader(&self, stream: &IMFByteStream) -> Result<IMFSourceReader> {
        // SAFETY: `stream` is a live IMFByteStream, and the attributes may be null.
        unsafe {
            created(|out| (self.functions.create_reader)(stream.as_raw(), ptr::null_mut(), out))
        }
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        let mut users = USERS.lock().unwrap_or_else(PoisonError::into_inner);
        users.count -= 1;
        if users.count == 0 {
            let cookie = CO_MTA_USAGE_COOKIE(users.mta as *mut c_void);
            // SAFETY: the last user is gone, so this pairs with the one MFStartup and the one
            // CoIncrementMTAUsage. Failures leave nothing to undo.
            unsafe {
                let _ = (self.functions.shutdown)();
                let _ = CoDecrementMTAUsage(cookie);
            }
        }
    }
}

/// Runs a creation function and takes ownership of the interface it returns.
///
/// # Safety
/// On success, `create` must store an owned (already referenced) `T` in its out-pointer.
unsafe fn created<T: Interface>(create: impl FnOnce(*mut Raw) -> HRESULT) -> Result<T> {
    let mut out: Raw = ptr::null_mut();
    create(&mut out).ok()?;
    if out.is_null() {
        return Err(E_NOINTERFACE.into());
    }
    // SAFETY: the caller promises an owned `T`.
    Ok(unsafe { T::from_raw(out) })
}
