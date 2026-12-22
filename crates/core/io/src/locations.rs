//! Standard per-user and per-machine locations, and the working directory.

use crate::{File, IoError};
#[cfg(any(target_os = "linux", target_os = "macos", windows))]
use std::{io, path::PathBuf};

/// A standard location, resolved by [`File::special_location`].
///
/// The result names where the platform puts the folder. It may not exist yet, so call
/// [`File::create_directory`] before writing into it.
///
/// | Location | Linux | macOS | Windows |
/// |---|---|---|---|
/// | `UserHome` | `$HOME`, else the account's home | as Linux | `Profile` |
/// | `UserDocuments` | `XDG_DOCUMENTS_DIR`, else `~/Documents` | `~/Documents` | `Documents` |
/// | `UserDesktop` | `XDG_DESKTOP_DIR`, else `~/Desktop` | `~/Desktop` | `Desktop` |
/// | `UserMusic` | `XDG_MUSIC_DIR`, else `~/Music` | `~/Music` | `Music` |
/// | `UserMovies` | `XDG_VIDEOS_DIR`, else `~/Videos` | `~/Movies` | `Videos` |
/// | `UserPictures` | `XDG_PICTURES_DIR`, else `~/Pictures` | `~/Pictures` | `Pictures` |
/// | `UserApplicationData` | `$XDG_CONFIG_HOME`, else `~/.config` | `~/Library` | `RoamingAppData` |
/// | `CommonApplicationData` | first of `$XDG_CONFIG_DIRS`, else `/etc/xdg` | `/Library` | `ProgramData` |
/// | `CommonDocuments` | `XDG_PUBLICSHARE_DIR`, else `~/Public` | `/Users/Shared` | `PublicDocuments` |
/// | `TempDirectory` | `$TMPDIR`, else `/tmp` | `$TMPDIR`, else the per-user folder | `GetTempPath2` |
/// | `GlobalApplications` | `/usr` | `/Applications` | `ProgramFiles` |
///
/// On Linux the `XDG_*_DIR` names are entries of `user-dirs.dirs` in `$XDG_CONFIG_HOME` (or
/// `~/.config`), not environment variables. Relative values are ignored, as the XDG
/// specifications require. Linux has no documents folder shared by all users, so
/// `CommonDocuments` is the user's public share there (Syrp's choice, as is the Linux
/// `CommonApplicationData`). Windows names are Known Folders.
///
/// ```
/// use syrp_io::{File, SpecialLocation};
/// let settings = File::special_location(SpecialLocation::UserApplicationData)?
///     .child_file("My Company/My App.settings");
/// assert_eq!(settings.file_extension(), ".settings");
/// # Ok::<(), syrp_io::IoError>(())
/// ```
#[doc(alias = "SpecialLocationType")]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum SpecialLocation {
    /// The user's home folder.
    UserHome,
    /// The user's documents.
    UserDocuments,
    /// The user's desktop.
    UserDesktop,
    /// The user's music.
    UserMusic,
    /// The user's videos.
    UserMovies,
    /// The user's pictures.
    UserPictures,
    /// Per-user settings. Make a subfolder for your application.
    UserApplicationData,
    /// Settings shared by all users. Writing here often needs elevated rights.
    CommonApplicationData,
    /// Documents shared between users.
    CommonDocuments,
    /// The folder for temporary files.
    TempDirectory,
    /// The binary that contains this code: the plugin's library inside a plugin, otherwise the
    /// program itself.
    CurrentExecutable,
    /// On macOS, the bundle around [`CurrentExecutable`](Self::CurrentExecutable) if there is
    /// one. Everywhere else the same as `CurrentExecutable`.
    CurrentApplication,
    /// The path the process was started by, which may be a symbolic link to the program. A bare
    /// command name is looked up in `PATH`. Relative paths are resolved against the *current*
    /// working directory; if nothing is found there this is the running program.
    InvokedExecutable,
    /// The running program: inside a plugin, the host.
    HostApplication,
    /// Where applications are installed.
    GlobalApplications,
}

impl File {
    /// Resolves a standard location. See [`SpecialLocation`] for the per-platform table.
    ///
    /// Platforms other than Linux, macOS and Windows return `SYRP-IO-0006`.
    ///
    /// ```
    /// use syrp_io::{File, SpecialLocation};
    /// assert!(File::special_location(SpecialLocation::TempDirectory)?.is_directory()?);
    /// # Ok::<(), syrp_io::IoError>(())
    /// ```
    #[doc(alias = "getSpecialLocation")]
    pub fn special_location(location: SpecialLocation) -> Result<Self, IoError> {
        #[cfg(any(target_os = "linux", target_os = "macos", windows))]
        return match location {
            SpecialLocation::TempDirectory => Self::new(std::env::temp_dir()),
            SpecialLocation::CurrentExecutable => current_executable(),
            SpecialLocation::CurrentApplication => Ok(enclosing_bundle(current_executable()?)),
            SpecialLocation::InvokedExecutable => invoked_executable(),
            SpecialLocation::HostApplication => Self::new(std::env::current_exe()?),
            folder => Self::new(platform::folder(folder)?),
        };
        #[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
        {
            let _ = location;
            Err(IoError::new(crate::IoErrorKind::Unsupported))
        }
    }

    /// The working directory of the process.
    ///
    /// ```
    /// use syrp_io::File;
    /// assert_eq!(File::current_working_directory()?, File::from_cwd_relative(".")?);
    /// # Ok::<(), syrp_io::IoError>(())
    /// ```
    #[doc(alias = "getCurrentWorkingDirectory")]
    pub fn current_working_directory() -> Result<Self, IoError> {
        Self::new(std::env::current_dir()?)
    }

    /// Makes this the working directory of the whole process, all threads included. A plugin
    /// should never do this to its host.
    ///
    /// ```
    /// use syrp_io::File;
    /// File::current_working_directory()?.set_as_current_working_directory()?;
    /// # Ok::<(), syrp_io::IoError>(())
    /// ```
    #[doc(alias = "setAsCurrentWorkingDirectory")]
    pub fn set_as_current_working_directory(&self) -> Result<(), IoError> {
        std::env::set_current_dir(self).map_err(|e| self.at(e))
    }
}

/// The module holding this function, or the program when that module is the program.
#[cfg(any(target_os = "linux", target_os = "macos", windows))]
fn current_executable() -> Result<File, IoError> {
    match platform::containing_library()? {
        Some(library) => File::from_cwd_relative(library),
        None => File::new(std::env::current_exe()?),
    }
}

/// `X` for `X/Contents/MacOS/name` on macOS, otherwise `file` itself.
#[cfg(any(target_os = "linux", target_os = "macos", windows))]
fn enclosing_bundle(file: File) -> File {
    let macos = file.parent_directory();
    let contents = macos.parent_directory();
    if cfg!(target_os = "macos")
        && macos.file_name() == "MacOS"
        && contents.file_name() == "Contents"
    {
        contents.parent_directory()
    } else {
        file
    }
}

#[cfg(any(target_os = "linux", target_os = "macos", windows))]
fn invoked_executable() -> Result<File, IoError> {
    let name = PathBuf::from(std::env::args_os().next().unwrap_or_default());
    let is_program = |f: &File| matches!(f.exists_as_file(), Ok(true));
    let found = if name.components().count() > 1 || name.is_absolute() {
        Some(File::from_cwd_relative(&name)?).filter(is_program)
    } else if name.as_os_str().is_empty() {
        None
    } else {
        let path = std::env::var_os("PATH").unwrap_or_default();
        std::env::split_paths(&path)
            .filter_map(|dir| File::new(dir.join(&name)).ok())
            .find(is_program)
    };
    match found {
        Some(file) => Ok(file),
        None => File::new(std::env::current_exe()?),
    }
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn home() -> io::Result<PathBuf> {
    std::env::home_dir()
        .filter(|p| p.is_absolute())
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "no absolute home directory"))
}

/// Finds the image that contains `anchor` and its load address.
#[cfg(any(target_os = "linux", target_os = "macos"))]
fn image_of(anchor: *const std::ffi::c_void) -> Option<(PathBuf, usize)> {
    use std::os::unix::ffi::OsStrExt;
    let mut info = std::mem::MaybeUninit::<libc::Dl_info>::uninit();
    // SAFETY: dladdr accepts any address and fills `info` when it returns non-zero. The name it
    // reports stays valid while the image is loaded; it is copied before returning.
    unsafe {
        if libc::dladdr(anchor, info.as_mut_ptr()) == 0 {
            return None;
        }
        let info = info.assume_init();
        if info.dli_fname.is_null() {
            return None;
        }
        let name = std::ffi::CStr::from_ptr(info.dli_fname);
        let path = PathBuf::from(std::ffi::OsStr::from_bytes(name.to_bytes()));
        Some((path, info.dli_fbase as usize))
    }
}

#[cfg(target_os = "linux")]
mod platform {
    use super::*;
    use std::ffi::{OsStr, OsString};
    use std::os::unix::ffi::OsStringExt;
    use std::path::Path;

    /// The first absolute path in a colon-separated environment variable.
    fn env_dir(name: &str) -> Option<PathBuf> {
        std::env::split_paths(&std::env::var_os(name)?).find(|p| p.is_absolute())
    }

    pub(super) fn folder(location: SpecialLocation) -> io::Result<PathBuf> {
        let config = || match std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from) {
            Some(dir) if dir.is_absolute() => Ok(dir),
            _ => home().map(|h| h.join(".config")),
        };
        let (key, fallback) = match location {
            SpecialLocation::UserHome => return home(),
            SpecialLocation::UserApplicationData => return config(),
            SpecialLocation::CommonApplicationData => {
                return Ok(env_dir("XDG_CONFIG_DIRS").unwrap_or_else(|| "/etc/xdg".into()));
            }
            SpecialLocation::GlobalApplications => return Ok("/usr".into()),
            SpecialLocation::UserDocuments => ("XDG_DOCUMENTS_DIR", "Documents"),
            SpecialLocation::UserDesktop => ("XDG_DESKTOP_DIR", "Desktop"),
            SpecialLocation::UserMusic => ("XDG_MUSIC_DIR", "Music"),
            SpecialLocation::UserMovies => ("XDG_VIDEOS_DIR", "Videos"),
            SpecialLocation::UserPictures => ("XDG_PICTURES_DIR", "Pictures"),
            SpecialLocation::CommonDocuments => ("XDG_PUBLICSHARE_DIR", "Public"),
            _ => return Err(io::ErrorKind::Unsupported.into()),
        };
        let home = home()?;
        // A missing or unreadable file means the defaults apply.
        let text = std::fs::read(config()?.join("user-dirs.dirs")).unwrap_or_default();
        Ok(user_dir(&text, key, &home).unwrap_or_else(|| home.join(fallback)))
    }

    /// Reads `KEY="$HOME/name"` or `KEY="/name"`. The last valid assignment wins, as in a shell.
    pub(super) fn user_dir(text: &[u8], key: &str, home: &Path) -> Option<PathBuf> {
        let parse = |line: &[u8]| {
            let rest = line.trim_ascii().strip_prefix(key.as_bytes())?;
            let rest = rest.trim_ascii_start().strip_prefix(b"=")?;
            let mut chars = rest.trim_ascii_start().strip_prefix(b"\"")?.iter();
            let mut value = Vec::new();
            loop {
                match chars.next()? {
                    b'"' => break,
                    b'\\' => value.push(*chars.next()?),
                    &c => value.push(c),
                }
            }
            let path = PathBuf::from(OsString::from_vec(value));
            match path.strip_prefix(OsStr::new("$HOME")) {
                Ok(rest) => Some(home.join(rest)),
                Err(_) => path.is_absolute().then_some(path),
            }
        };
        text.split(|&b| b == b'\n').filter_map(parse).next_back()
    }

    pub(super) fn containing_library() -> io::Result<Option<PathBuf>> {
        // SAFETY: getauxval has no preconditions. It returns 0 for an absent entry.
        let entry = unsafe { libc::getauxval(libc::AT_ENTRY) };
        // For the program itself dladdr reports argv[0], which is not trustworthy, so compare
        // load addresses with the image that holds the program's entry point.
        let program = image_of(entry as *const _).map(|(_, base)| base);
        Ok(image_of(containing_library as *const _)
            .filter(|(_, base)| program.is_some_and(|p| p != *base))
            .map(|(path, _)| path))
    }
}

#[cfg(target_os = "macos")]
mod platform {
    use super::*;

    pub(super) fn folder(location: SpecialLocation) -> io::Result<PathBuf> {
        let name = match location {
            SpecialLocation::UserHome => return home(),
            SpecialLocation::CommonApplicationData => return Ok("/Library".into()),
            SpecialLocation::CommonDocuments => return Ok("/Users/Shared".into()),
            SpecialLocation::GlobalApplications => return Ok("/Applications".into()),
            SpecialLocation::UserDocuments => "Documents",
            SpecialLocation::UserDesktop => "Desktop",
            SpecialLocation::UserMusic => "Music",
            SpecialLocation::UserMovies => "Movies",
            SpecialLocation::UserPictures => "Pictures",
            SpecialLocation::UserApplicationData => "Library",
            _ => return Err(io::ErrorKind::Unsupported.into()),
        };
        Ok(home()?.join(name))
    }

    pub(super) fn containing_library() -> io::Result<Option<PathBuf>> {
        let program = std::env::current_exe()?;
        Ok(image_of(containing_library as *const _)
            .map(|(path, _)| path)
            .filter(|path| !same_file::is_same_file(path, &program).unwrap_or(true)))
    }
}

#[cfg(windows)]
mod platform {
    use super::*;
    use std::ffi::OsString;
    use std::os::windows::ffi::OsStringExt;
    use windows::Win32::{System::Com::CoTaskMemFree, UI::Shell::*};
    use windows_sys::Win32::System::LibraryLoader::*;

    pub(super) fn folder(location: SpecialLocation) -> io::Result<PathBuf> {
        let id = match location {
            SpecialLocation::UserHome => FOLDERID_Profile,
            SpecialLocation::UserDocuments => FOLDERID_Documents,
            SpecialLocation::UserDesktop => FOLDERID_Desktop,
            SpecialLocation::UserMusic => FOLDERID_Music,
            SpecialLocation::UserMovies => FOLDERID_Videos,
            SpecialLocation::UserPictures => FOLDERID_Pictures,
            SpecialLocation::UserApplicationData => FOLDERID_RoamingAppData,
            SpecialLocation::CommonApplicationData => FOLDERID_ProgramData,
            SpecialLocation::CommonDocuments => FOLDERID_PublicDocuments,
            SpecialLocation::GlobalApplications => FOLDERID_ProgramFiles,
            _ => return Err(io::ErrorKind::Unsupported.into()),
        };
        // SAFETY: `id` outlives the call. On success the result is a terminated wide string
        // that this code owns; it is copied and then freed exactly once.
        unsafe {
            // Do not require the folder to exist.
            let text = SHGetKnownFolderPath(&id, KF_FLAG_DONT_VERIFY, None)
                .map_err(|e| io::Error::other(format!("known folder {location:?}: {e}")))?;
            let path = OsString::from_wide(text.as_wide());
            CoTaskMemFree(Some(text.as_ptr() as *const _));
            Ok(path.into())
        }
    }

    pub(super) fn containing_library() -> io::Result<Option<PathBuf>> {
        let mut module = std::ptr::null_mut();
        let flags =
            GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT;
        // SAFETY: with FROM_ADDRESS the name argument is any address inside a loaded module, and
        // this function's own address is one. `module` is a valid output pointer.
        let program = unsafe {
            if GetModuleHandleExW(flags, containing_library as *const u16, &mut module) == 0 {
                return Err(io::Error::last_os_error());
            }
            GetModuleHandleW(std::ptr::null())
        };
        if module == program {
            return Ok(None);
        }
        let mut name = vec![0u16; 260];
        loop {
            // SAFETY: `name` is writable for the length passed, and `module` holds this code,
            // so it stays loaded.
            let n = unsafe { GetModuleFileNameW(module, name.as_mut_ptr(), name.len() as u32) };
            match n as usize {
                0 => return Err(io::Error::last_os_error()),
                n if n < name.len() => return Ok(Some(OsString::from_wide(&name[..n]).into())),
                _ => name.resize(name.len() * 2, 0),
            }
        }
    }
}

#[cfg(all(test, target_os = "linux"))]
#[test]
fn b4_user_dirs_file_syntax() {
    let home = std::path::Path::new("/home/me");
    for (text, expected) in [
        ("XDG_MUSIC_DIR=\"$HOME/Tunes\"", Some("/home/me/Tunes")),
        (
            "  XDG_MUSIC_DIR = \"/srv/a \\\"b\\\"\"  ",
            Some("/srv/a \"b\""),
        ),
        ("XDG_MUSIC_DIR=\"$HOME\"", Some("/home/me")),
        ("XDG_MUSIC_DIR=\"/a\"\nXDG_MUSIC_DIR=\"/b\"\n", Some("/b")),
        ("XDG_MUSIC_DIR=\"/a\"\nXDG_MUSIC_DIR=\"b\"", Some("/a")),
        ("#XDG_MUSIC_DIR=\"/a\"", None),
        ("XDG_MUSIC_DIRS=\"/a\"", None),
        ("XDG_MUSIC_DIR=\"$HOMER/x\"", None),
        ("XDG_MUSIC_DIR=\"/unterminated", None),
        ("XDG_MUSIC_DIR=/unquoted", None),
    ] {
        let found = platform::user_dir(text.as_bytes(), "XDG_MUSIC_DIR", home);
        assert_eq!(
            found.as_deref(),
            expected.map(std::path::Path::new),
            "{text}"
        );
    }
}

#[cfg(all(test, target_os = "macos"))]
#[test]
fn b4_bundle_around_an_executable() {
    let app = File::new("/Applications/A.app").unwrap();
    assert_eq!(enclosing_bundle(app.child_file("Contents/MacOS/A")), app);
    let tool = File::new("/usr/bin/tool").unwrap();
    assert_eq!(enclosing_bundle(tool.clone()), tool);
}
