//! Temporary files that can replace a target.

use crate::{File, IoError, SpecialLocation};
use std::io;
use syrp_sys::Uuid;

/// How a [`TemporaryFile`] is named.
///
/// ```
/// let options = syrp_io::TemporaryFileOptions { hidden: true, ..Default::default() };
/// assert!(!options.numbers_in_brackets);
/// ```
#[doc(alias = "OptionFlags")]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct TemporaryFileOptions {
    /// Start the name with a dot, which hides the file on Linux and macOS.
    #[doc(alias = "useHiddenFile")]
    pub hidden: bool,
    /// If the name is taken, add a number as ` (2)` rather than `2`.
    #[doc(alias = "putNumbersInBrackets")]
    pub numbers_in_brackets: bool,
}

/// A temporary file that is deleted on drop, and that can first replace a target file.
///
/// Write the new contents to [`file`](Self::file), close it, then call
/// [`overwrite_target_file_with_temporary`](Self::overwrite_target_file_with_temporary). A crash
/// part-way leaves the target as it was.
///
/// Creating the value picks an unused, unpredictable name. It does not create the file.
///
/// ```
/// use syrp_io::{TemporaryFile, TemporaryFileOptions};
/// let target = TemporaryFile::new(".txt", TemporaryFileOptions::default())?;
/// target.file().replace_with_text("old")?;
///
/// let next = TemporaryFile::for_target(target.file(), TemporaryFileOptions::default())?;
/// next.file().replace_with_text("new")?;
/// next.overwrite_target_file_with_temporary()?;
/// assert_eq!(target.file().load_file_as_string()?, "new");
/// # Ok::<(), syrp_io::IoError>(())
/// ```
#[derive(Debug)]
pub struct TemporaryFile {
    file: File,
    target: Option<File>,
}

impl TemporaryFile {
    /// Names a file in the temporary directory. `suffix` is usually an extension with its dot.
    /// See [`TemporaryFile`].
    pub fn new(suffix: &str, options: TemporaryFileOptions) -> Result<Self, IoError> {
        let dir = File::special_location(SpecialLocation::TempDirectory)?;
        Ok(Self {
            file: unused(&dir, "temp", suffix, options)?,
            target: None,
        })
    }

    /// Names a file beside `target` with the same extension, ready to replace it. See
    /// [`TemporaryFile`].
    pub fn for_target(target: &File, options: TemporaryFileOptions) -> Result<Self, IoError> {
        let stem = target.file_name_without_extension().to_string_lossy();
        // Leave room for the random part within the usual 255-byte limit on names.
        let stem: String = stem.chars().take(40).collect();
        let extension = target.file_extension();
        let extension = extension.to_string_lossy();
        Ok(Self {
            file: unused(
                &target.parent_directory(),
                &format!("{stem}_temp"),
                &extension,
                options,
            )?,
            target: Some(target.clone()),
        })
    }

    /// Uses `temporary`, which this value now owns and will delete, as the stand-in for `target`.
    ///
    /// ```
    /// use syrp_io::{File, TemporaryFile};
    /// let target = File::from_cwd_relative("song.xml")?;
    /// let temporary = target.sibling_file("song.partial");
    /// let pair = TemporaryFile::with_files(target.clone(), temporary);
    /// assert_eq!(pair.target_file(), Some(&target));
    /// # Ok::<(), syrp_io::IoError>(())
    /// ```
    pub fn with_files(target: File, temporary: File) -> Self {
        Self {
            file: temporary,
            target: Some(target),
        }
    }

    /// The temporary file. See [`TemporaryFile`].
    #[doc(alias = "getFile")]
    pub fn file(&self) -> &File {
        &self.file
    }

    /// The file to be replaced, if there is one. See [`TemporaryFile::with_files`].
    #[doc(alias = "getTargetFile")]
    pub fn target_file(&self) -> Option<&File> {
        self.target.as_ref()
    }

    /// Moves the temporary file over the target. See [`TemporaryFile`].
    ///
    /// The replacement is one atomic rename. If the two are on different volumes, the data is
    /// first copied beside the target. On Windows, a target that another program has open is
    /// retried for about half a second. A target that is a symbolic link is itself replaced.
    ///
    /// Fails, leaving the target alone, if there is no target or no temporary file was written.
    #[doc(alias = "overwriteTargetFileWithTemporary")]
    pub fn overwrite_target_file_with_temporary(&self) -> Result<(), IoError> {
        let Some(target) = &self.target else {
            let e = io::Error::new(io::ErrorKind::InvalidInput, "no target file to replace");
            return Err(self.file.at(e));
        };
        match retry(|| std::fs::rename(&self.file, target)) {
            Err(e) if e.kind() == io::ErrorKind::CrossesDevices => {
                let beside = Self::for_target(target, TemporaryFileOptions::default())?;
                self.file.copy_file_to(&beside.file)?;
                beside.overwrite_target_file_with_temporary()?;
                self.delete_temporary_file()
            }
            // A missing temporary file is the likelier cause of "not found".
            Err(e) if e.kind() == io::ErrorKind::NotFound => Err(self.file.at(e)),
            result => result.map_err(|e| target.at(e)),
        }
    }

    /// Deletes the temporary file now, reporting any failure. Dropping the value ignores them.
    ///
    /// ```
    /// use syrp_io::{TemporaryFile, TemporaryFileOptions};
    /// let temporary = TemporaryFile::new(".tmp", TemporaryFileOptions::default())?;
    /// temporary.file().create()?;
    /// temporary.delete_temporary_file()?;
    /// assert!(!temporary.file().exists()?);
    /// # Ok::<(), syrp_io::IoError>(())
    /// ```
    #[doc(alias = "deleteTemporaryFile")]
    pub fn delete_temporary_file(&self) -> Result<(), IoError> {
        retry(|| match std::fs::remove_file(&self.file) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
            result => result,
        })
        .map_err(|e| self.file.at(e))
    }
}

impl Drop for TemporaryFile {
    fn drop(&mut self) {
        let _ = self.delete_temporary_file();
    }
}

fn unused(
    dir: &File,
    prefix: &str,
    suffix: &str,
    options: TemporaryFileOptions,
) -> Result<File, IoError> {
    let id = Uuid::random().map_err(io::Error::other)?;
    let dot = if options.hidden { "." } else { "" };
    let random = &id.to_undelimited_string()[..12];
    let prefix = format!("{dot}{prefix}_{random}");
    dir.nonexistent_child_file(&prefix, suffix, options.numbers_in_brackets)
}

/// Repeats `action` while Windows reports that another process has the file open.
fn retry(mut action: impl FnMut() -> io::Result<()>) -> io::Result<()> {
    #[cfg(windows)]
    for _ in 0..10 {
        match action() {
            Err(e) if is_in_use(&e) => std::thread::sleep(std::time::Duration::from_millis(50)),
            result => return result,
        }
    }
    action()
}

/// Replacing an open file reports "access denied" as well as the sharing and lock violations.
#[cfg(windows)]
fn is_in_use(e: &io::Error) -> bool {
    use windows_sys::Win32::Foundation::*;
    matches!(
        e.raw_os_error().map(|c| c as u32),
        Some(ERROR_SHARING_VIOLATION | ERROR_LOCK_VIOLATION | ERROR_ACCESS_DENIED)
    )
}
