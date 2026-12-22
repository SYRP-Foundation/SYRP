// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! Opening shared libraries and looking up their symbols.

use std::ffi::{CString, OsStr, c_void};
use std::fmt;
use std::marker::PhantomData;
use std::ops::Deref;
use std::ptr::NonNull;

use crate::ProcessError;
use crate::error::Refusal;

/// An open shared library (`.so`, `.dylib`, `.dll`). Dropping it closes the library.
///
/// The OS counts how often a library is open in a process, and unloads it when the last user
/// closes it.
///
/// ```no_run
/// use syrp_process::DynamicLibrary;
/// let library = DynamicLibrary::open("/opt/example/libgain.so")?;
/// // SAFETY: the library documents this signature.
/// let gain = unsafe { library.symbol::<extern "C" fn(f32) -> f32>("example_gain") }?;
/// println!("{}", gain(0.5));
/// # Ok::<(), syrp_process::ProcessError>(())
/// ```
#[doc(alias = "juce::DynamicLibrary")]
pub struct DynamicLibrary {
    handle: NonNull<c_void>,
}

// SAFETY: a loader handle belongs to the process, not to a thread, and the loader does its own
// locking, so any thread may look symbols up or close the library.
unsafe impl Send for DynamicLibrary {}
// SAFETY: as above. The only shared access is symbol lookup, which the loader synchronises.
unsafe impl Sync for DynamicLibrary {}

impl DynamicLibrary {
    /// Opens the library at a path or, when `path_or_name` has no folder in it, the library
    /// that the OS finds under that name.
    ///
    /// | Platform | How it is opened |
    /// |---|---|
    /// | Unix | `dlopen` with `RTLD_NOW` and `RTLD_LOCAL`: a missing dependency fails here and not later, and the library's symbols do not become visible to others. Bare names use the loader's search path. |
    /// | Windows | `LoadLibraryExW`. A path is made absolute first, and the library's own folder is searched for its dependencies. A bare name is searched for in the program's folder and the system folder, never in the working directory or the `PATH`. A name without an extension gets `.dll`. |
    /// | Others | Returns `SYRP-PROCESS-0006` |
    ///
    /// Fails with `SYRP-PROCESS-0009` and the loader's message. **Opening a library runs its
    /// initialisation code** inside this process, so only open libraries that you trust, and
    /// scan unknown plugins in a [`ChildProcess`](crate::ChildProcess).
    ///
    /// ```
    /// use syrp_process::{Diagnostic, DynamicLibrary};
    /// let err = DynamicLibrary::open("/no/such/library").unwrap_err();
    /// assert_eq!(err.code().as_str(), "SYRP-PROCESS-0009");
    /// ```
    pub fn open(path_or_name: impl AsRef<OsStr>) -> Result<Self, ProcessError> {
        let library = path_or_name.as_ref();
        if cfg!(not(any(unix, windows))) {
            return Err(ProcessError::Unsupported {
                operation: "opening a dynamic library",
            });
        }
        let opened = if library.is_empty() {
            // `dlopen` would return the program itself.
            Err(Refusal::new("the name is empty"))
        } else {
            os::open(library)
        };
        match opened {
            Ok(handle) => Ok(Self { handle }),
            Err(Refusal { message, os_error }) => Err(ProcessError::LibraryNotOpened {
                library: library.to_string_lossy().into_owned(),
                message,
                os_error,
            }),
        }
    }

    /// Finds the function or variable that the library exports as `name`.
    ///
    /// `T` is the type of a pointer to it: a function pointer such as
    /// `unsafe extern "C" fn(i32) -> i32`, or a raw pointer such as `*const u32` for a variable.
    /// A `T` that is not the size of a pointer does not compile. Fails with `SYRP-PROCESS-0010`
    /// and the loader's message when there is no such symbol, or when its address is null.
    ///
    /// # Safety
    /// - `T` must be a type of pointer that is valid for what `name` really is: for a function,
    ///   the exact calling convention, parameters and return type; for a variable, a pointer to
    ///   its type, and a reference only if Rust's aliasing rules hold for it.
    /// - A copy of the pointer taken out of the [`Symbol`] must not be used after the library
    ///   has been closed. The `Symbol` itself cannot outlive the library.
    ///
    /// ```no_run
    /// # use syrp_process::DynamicLibrary;
    /// let library = DynamicLibrary::open("libm.so.6")?;
    /// // SAFETY: C's `double cos(double)`.
    /// let cos = unsafe { library.symbol::<extern "C" fn(f64) -> f64>("cos") }?;
    /// assert_eq!(cos(0.0), 1.0);
    /// # Ok::<(), syrp_process::ProcessError>(())
    /// ```
    #[doc(alias = "getFunction")]
    pub unsafe fn symbol<T: Copy>(&self, name: &str) -> Result<Symbol<'_, T>, ProcessError> {
        const {
            assert!(
                size_of::<T>() == size_of::<*mut c_void>(),
                "T must be a pointer type"
            );
        }
        let found = CString::new(name)
            .map_err(|_| Refusal::new("the name contains a NUL character"))
            .and_then(|name| os::symbol(self.handle, &name));
        match found {
            Ok(address) => Ok(Symbol {
                // SAFETY: `T` has the size of a pointer (checked above), and the caller vouches
                // that it is a pointer type valid for this non-null address.
                pointer: unsafe { std::mem::transmute_copy::<NonNull<c_void>, T>(&address) },
                library: PhantomData,
            }),
            Err(Refusal { message, os_error }) => Err(ProcessError::SymbolNotFound {
                symbol: name.to_owned(),
                message,
                os_error,
            }),
        }
    }

    /// The OS's handle: what `dlopen` returned, or the `HMODULE`. It stays open only as long as
    /// this library, and must not be closed by the caller.
    ///
    /// ```no_run
    /// # use syrp_process::DynamicLibrary;
    /// assert!(!DynamicLibrary::open("libm.so.6")?.native_handle().is_null());
    /// # Ok::<(), syrp_process::ProcessError>(())
    /// ```
    #[doc(alias = "getNativeHandle")]
    #[must_use]
    pub fn native_handle(&self) -> *mut c_void {
        self.handle.as_ptr()
    }
}

impl fmt::Debug for DynamicLibrary {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("DynamicLibrary").field(&self.handle).finish()
    }
}

impl Drop for DynamicLibrary {
    fn drop(&mut self) {
        os::close(self.handle);
    }
}

/// A pointer to something in an open [`DynamicLibrary`]. It dereferences to the pointer, so a
/// function can be called directly.
///
/// ```no_run
/// use syrp_process::{DynamicLibrary, Symbol};
/// let library = DynamicLibrary::open("libm.so.6")?;
/// // SAFETY: C's `double sin(double)`.
/// let sin: Symbol<'_, extern "C" fn(f64) -> f64> = unsafe { library.symbol("sin") }?;
/// assert_eq!(sin(0.0), 0.0);
/// # Ok::<(), syrp_process::ProcessError>(())
/// ```
#[derive(Debug, Clone, Copy)]
pub struct Symbol<'lib, T> {
    pointer: T,
    library: PhantomData<&'lib DynamicLibrary>,
}

impl<T> Deref for Symbol<'_, T> {
    type Target = T;

    fn deref(&self) -> &T {
        &self.pointer
    }
}

#[cfg(unix)]
mod os {
    use super::{NonNull, OsStr, Refusal, c_void};
    use std::ffi::{CStr, CString};
    use std::os::unix::ffi::OsStrExt;

    pub(super) fn open(library: &OsStr) -> Result<NonNull<c_void>, Refusal> {
        let name = CString::new(library.as_bytes())
            .map_err(|_| Refusal::new("the name contains a NUL character"))?;
        // SAFETY: `name` is a NUL-terminated string that outlives the call. What the library's
        // own initialisers do is the documented risk of `DynamicLibrary::open`.
        let handle = unsafe { libc::dlopen(name.as_ptr(), libc::RTLD_NOW | libc::RTLD_LOCAL) };
        NonNull::new(handle).ok_or_else(last_error)
    }

    pub(super) fn symbol(
        library: NonNull<c_void>,
        name: &CStr,
    ) -> Result<NonNull<c_void>, Refusal> {
        // Forget any earlier error, so that a symbol whose address is null is not blamed on it.
        // SAFETY: `dlerror` has no preconditions, and its result is not used.
        unsafe { libc::dlerror() };
        // SAFETY: `library` is a handle from `dlopen` that its owner has not closed yet, and
        // `name` is a NUL-terminated string that outlives the call.
        let address = unsafe { libc::dlsym(library.as_ptr(), name.as_ptr()) };
        NonNull::new(address).ok_or_else(last_error)
    }

    pub(super) fn close(library: NonNull<c_void>) {
        // SAFETY: `library` came from `dlopen`, and its owner closes it once, when dropped.
        unsafe { libc::dlclose(library.as_ptr()) };
    }

    fn last_error() -> Refusal {
        // SAFETY: `dlerror` has no preconditions. Its result is per thread on the platforms Syrp
        // supports.
        let message = unsafe { libc::dlerror() };
        if message.is_null() {
            // A symbol may exist and have the address null.
            return Refusal::new("the address is null");
        }
        // SAFETY: a non-null result is a NUL-terminated string that stays valid until this
        // thread's next call into the loader. It is copied before that.
        Refusal::new(unsafe { CStr::from_ptr(message) }.to_string_lossy())
    }
}

#[cfg(windows)]
mod os {
    use super::{NonNull, OsStr, Refusal, c_void};
    use std::ffi::CStr;
    use std::os::windows::ffi::OsStrExt;
    use std::path::Path;
    use std::{io, ptr};
    use windows_sys::Win32::Foundation::FreeLibrary;
    use windows_sys::Win32::System::LibraryLoader::{
        GetProcAddress, LOAD_LIBRARY_SEARCH_DEFAULT_DIRS, LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR,
        LoadLibraryExW,
    };

    pub(super) fn open(library: &OsStr) -> Result<NonNull<c_void>, Refusal> {
        let path = Path::new(library);
        let mut flags = LOAD_LIBRARY_SEARCH_DEFAULT_DIRS;
        let mut wide: Vec<u16> = if path.file_name() == Some(library) {
            library.encode_wide().collect()
        } else {
            flags |= LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR;
            let full = std::path::absolute(path)?;
            full.as_os_str().encode_wide().collect()
        };
        if wide.contains(&0) {
            return Err(Refusal::new("the name contains a NUL character"));
        }
        wide.push(0);
        // SAFETY: `wide` is a NUL-terminated string that outlives the call, and the reserved
        // argument is null as required. What the library's own initialisers do is the
        // documented risk of `DynamicLibrary::open`.
        let handle = unsafe { LoadLibraryExW(wide.as_ptr(), ptr::null_mut(), flags) };
        NonNull::new(handle).ok_or_else(|| io::Error::last_os_error().into())
    }

    pub(super) fn symbol(
        library: NonNull<c_void>,
        name: &CStr,
    ) -> Result<NonNull<c_void>, Refusal> {
        // SAFETY: `library` is a module handle that its owner has not freed yet, and `name` is a
        // NUL-terminated string that outlives the call.
        let address = unsafe { GetProcAddress(library.as_ptr(), name.as_ptr().cast()) };
        address
            .and_then(|f| NonNull::new(f as *mut c_void))
            .ok_or_else(|| io::Error::last_os_error().into())
    }

    pub(super) fn close(library: NonNull<c_void>) {
        // SAFETY: `library` came from `LoadLibraryExW`, and its owner frees it once, when dropped.
        unsafe { FreeLibrary(library.as_ptr()) };
    }
}

#[cfg(not(any(unix, windows)))]
mod os {
    use super::{NonNull, OsStr, Refusal, c_void};

    pub(super) fn open(_: &OsStr) -> Result<NonNull<c_void>, Refusal> {
        Err(Refusal::new("unsupported"))
    }

    pub(super) fn symbol(
        _: NonNull<c_void>,
        _: &std::ffi::CStr,
    ) -> Result<NonNull<c_void>, Refusal> {
        Err(Refusal::new("unsupported"))
    }

    pub(super) fn close(_: NonNull<c_void>) {}
}
