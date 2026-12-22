//! Filesystem services without portable standard library equivalents.
use crate::File;
use std::io;

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn path(f: &File) -> io::Result<std::ffi::CString> {
    use std::os::unix::ffi::OsStrExt;
    Ok(std::ffi::CString::new(f.as_ref().as_os_str().as_bytes())?)
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
pub fn writable(f: &File) -> io::Result<bool> {
    let p = path(f)?;
    // SAFETY: p is a live, terminated string.
    if unsafe { libc::access(p.as_ptr(), libc::W_OK) } == 0 {
        return Ok(true);
    }
    let e = io::Error::last_os_error();
    match e.raw_os_error() {
        Some(libc::EACCES | libc::EROFS) => Ok(false),
        _ => Err(e),
    }
}
#[cfg(not(any(target_os = "linux", target_os = "macos")))]
pub fn writable(f: &File) -> io::Result<bool> {
    Ok(!std::fs::metadata(f)?.permissions().readonly())
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
pub fn space(f: &File) -> io::Result<(u64, u64)> {
    let p = path(f)?;
    let mut out = std::mem::MaybeUninit::uninit();
    // SAFETY: valid path and writable statvfs storage. Success initialises the entire result.
    let s = unsafe {
        if libc::statvfs(p.as_ptr(), out.as_mut_ptr()) != 0 {
            return Err(io::Error::last_os_error());
        }
        out.assume_init()
    };
    let bytes = |n: u128| (n * s.f_frsize as u128).min(u64::MAX as u128) as u64;
    Ok((bytes(s.f_bavail as u128), bytes(s.f_blocks as u128)))
}

#[cfg(target_os = "linux")]
pub fn trash(f: &File) -> io::Result<()> {
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::{DirBuilderExt, MetadataExt};
    use std::{env, fs, io::Write};
    let home = env::var_os("XDG_DATA_HOME")
        .map(std::path::PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| env::home_dir().map(|p| p.join(".local/share")))
        .ok_or(io::ErrorKind::NotFound)?;
    let root = home.join("Trash");
    let files = root.join("files");
    let info = root.join("info");
    let dev = fs::symlink_metadata(f)?.dev();
    for dir in [&files, &info] {
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(dir)?;
        if fs::metadata(dir)?.dev() != dev {
            return Err(io::ErrorKind::Unsupported.into());
        }
    }
    let mut encoded = String::new();
    for &b in f.as_ref().as_os_str().as_bytes() {
        if b.is_ascii_alphanumeric() || b"/-_.~".contains(&b) {
            encoded.push(b as char)
        } else {
            encoded.push_str(&format!("%{b:02X}"))
        }
    }
    let mut tm = std::mem::MaybeUninit::uninit();
    // SAFETY: time needs no output pointer. localtime_r fills tm on success.
    let date = unsafe {
        let now = libc::time(std::ptr::null_mut());
        if libc::localtime_r(&now, tm.as_mut_ptr()).is_null() {
            return Err(io::Error::last_os_error());
        }
        tm.assume_init()
    };
    let record = format!(
        "[Trash Info]\nPath={encoded}\nDeletionDate={:04}-{:02}-{:02}T{:02}:{:02}:{:02}\n",
        date.tm_year + 1900,
        date.tm_mon + 1,
        date.tm_mday,
        date.tm_hour,
        date.tm_min,
        date.tm_sec
    );
    for n in 0u64.. {
        let leaf: String = f.file_name().to_string_lossy().chars().take(45).collect();
        let name = format!("syrp-{}-{leaf}-{n}", std::process::id());
        let metadata = info.join(format!("{name}.trashinfo"));
        let mut handle = match fs::File::create_new(&metadata) {
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            result => result?,
        };
        let result = handle.write_all(record.as_bytes()).and_then(|_| {
            let src = path(f)?;
            let dst = std::ffi::CString::new(files.join(name).as_os_str().as_bytes())?;
            let cwd = libc::AT_FDCWD;
            // SAFETY: both paths remain terminated and live. Never overwrite an orphaned item.
            let rc = unsafe {
                libc::renameat2(cwd, src.as_ptr(), cwd, dst.as_ptr(), libc::RENAME_NOREPLACE)
            };
            if rc != 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        });
        if let Err(e) = result {
            fs::remove_file(metadata)?;
            if e.kind() == io::ErrorKind::AlreadyExists {
                continue;
            }
            // Some filesystems cannot rename without risking an overwrite.
            if e.raw_os_error() == Some(libc::EINVAL) {
                return Err(io::ErrorKind::Unsupported.into());
            }
            return Err(e);
        }
        return Ok(());
    }
    unreachable!()
}

#[cfg(target_os = "macos")]
pub fn trash(f: &File) -> io::Result<()> {
    use objc2_foundation::{NSFileManager, NSURL};
    let url = NSURL::from_file_path(f).ok_or(io::ErrorKind::InvalidInput)?;
    NSFileManager::defaultManager()
        .trashItemAtURL_resultingItemURL_error(&url, None)
        .map_err(|e| io::Error::other(format!("{e:?}")))
}

#[cfg(windows)]
fn wide(f: &File) -> io::Result<Vec<u16>> {
    use std::os::windows::ffi::OsStrExt;
    let mut p: Vec<_> = f.as_ref().as_os_str().encode_wide().collect();
    if p.contains(&0) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    p.extend([0, 0]);
    Ok(p)
}

#[cfg(windows)]
pub fn space(f: &File) -> io::Result<(u64, u64)> {
    use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
    let p = wide(&if f.as_ref().is_dir() {
        f.clone()
    } else {
        f.parent_directory()
    })?;
    let (mut free, mut total) = (0, 0);
    // SAFETY: p is terminated and the two output pointers are valid and distinct.
    if unsafe { GetDiskFreeSpaceExW(p.as_ptr(), &mut free, &mut total, std::ptr::null_mut()) } == 0
    {
        return Err(io::Error::last_os_error());
    }
    Ok((free, total))
}

#[cfg(windows)]
fn shell_path(f: &File) -> io::Result<Vec<u16>> {
    let p = wide(f)?;
    // Only the verbatim prefix (\\?\) may contain a question mark.
    let body = p.strip_prefix(&[92, 92, 63, 92]).unwrap_or(&p);
    if body.contains(&42) || body.contains(&63) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    Ok(p)
}

#[cfg(windows)]
pub fn trash(f: &File) -> io::Result<()> {
    use windows::{
        Win32::{System::Com::*, UI::Shell::*},
        core::PCWSTR,
    };
    let path = shell_path(f)?;
    // A fresh STA also works when the caller already uses a multithreaded apartment.
    let aborted = std::thread::Builder::new()
        .spawn(move || {
            // SAFETY: the terminated path lives through parsing. All COM objects are
            // created, used and released on this thread before balancing CoInitializeEx.
            unsafe {
                CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
                let result = (|| -> windows::core::Result<_> {
                    let item: IShellItem =
                        SHCreateItemFromParsingName(PCWSTR(path.as_ptr()), None)?;
                    let op: IFileOperation =
                        CoCreateInstance(&FileOperation, None, CLSCTX_INPROC_SERVER)?;
                    op.SetOperationFlags(FOFX_RECYCLEONDELETE | FOF_ALLOWUNDO | FOF_NO_UI)?;
                    op.DeleteItem(&item, None)?;
                    op.PerformOperations()?;
                    Ok(op.GetAnyOperationsAborted()?.as_bool())
                })();
                CoUninitialize();
                result
            }
        })?
        .join()
        .map_err(|_| io::Error::other("trash worker panicked"))?
        .map_err(|e| io::Error::other(format!("{e}")))?;
    if aborted {
        return Err(io::ErrorKind::Interrupted.into());
    }
    Ok(())
}

#[cfg(all(windows, test))]
#[test]
fn b2_shell_paths() {
    for name in [r"\\?\C:\sample", r"\\?\UNC\host\share\sample"] {
        let f = File::new(name).unwrap();
        assert_eq!(shell_path(&f).unwrap(), wide(&f).unwrap());
        assert!(shell_path(&f.child_file("a?")).is_err());
        assert!(shell_path(&f.child_file("*")).is_err());
    }
}

#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
pub fn space(_: &File) -> io::Result<(u64, u64)> {
    Err(io::ErrorKind::Unsupported.into())
}
#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
pub fn trash(_: &File) -> io::Result<()> {
    Err(io::ErrorKind::Unsupported.into())
}
