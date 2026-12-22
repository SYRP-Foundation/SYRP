//! Extracting zip entries to disk, without ever leaving the target directory.

use std::fs;
use std::path::{Component, Path, PathBuf};

use crate::{File, FileOutputStream, InputStream, IoError, OutputStream, ZipEntry, ZipFile};

/// Whether extraction replaces files that already exist.
///
/// ```
/// assert_eq!(syrp_io::OverwriteFiles::default(), syrp_io::OverwriteFiles::Yes);
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[non_exhaustive]
#[doc(alias = "juce::ZipFile::OverwriteFiles")]
pub enum OverwriteFiles {
    /// Leave an existing file alone and skip its entry; this is not an error (Syrp's choice).
    No,
    /// Replace an existing file.
    #[default]
    Yes,
}

/// Whether symbolic-link entries become real links.
///
/// ```
/// assert_eq!(syrp_io::FollowSymlinks::default(), syrp_io::FollowSymlinks::No);
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[non_exhaustive]
#[doc(alias = "juce::ZipFile::FollowSymlinks")]
pub enum FollowSymlinks {
    /// Extract a symlink entry as a regular file holding the link's target text.
    #[default]
    No,
    /// Create a real symbolic link, on Unix only; other platforms extract a regular file.
    Yes,
}

/// The entry name as a relative path with no way out of the target directory.
fn safe_relative_path(name: &str) -> Result<PathBuf, IoError> {
    let bad = || IoError::malformed("a zip entry name would escape the target directory");
    if name.starts_with('/') || name.contains('\0') || name.as_bytes().get(1) == Some(&b':') {
        return Err(bad());
    }
    let mut path = PathBuf::new();
    for part in name.split('/') {
        match part {
            "" | "." => {}
            ".." => return Err(bad()),
            p => path.push(p),
        }
    }
    if path.as_os_str().is_empty()
        || path
            .components()
            .any(|c| !matches!(c, Component::Normal(_)))
    {
        return Err(bad());
    }
    Ok(path)
}

/// Fails if any existing folder between `dir` and the target's parent is a symbolic link, which
/// an earlier entry could have planted to redirect later writes.
fn check_no_links(dir: &Path, relative: &Path) -> Result<(), IoError> {
    let mut at = dir.to_path_buf();
    let parents = relative.parent().into_iter().flat_map(Path::components);
    for part in parents {
        at.push(part);
        match fs::symlink_metadata(&at) {
            Ok(m) if m.file_type().is_symlink() => {
                return Err(IoError::malformed(
                    "a zip entry would be written through a symbolic link",
                ));
            }
            Ok(_) => {}
            Err(_) => break,
        }
    }
    Ok(())
}

impl ZipFile {
    /// Extracts every entry into `dir`, creating folders as needed.
    ///
    /// Names that are absolute or climb out with `..` are rejected with `SYRP-IO-0004` before
    /// anything for that entry is written, as is writing through a symbolic link inside `dir`.
    /// Extraction stops at the first error; entries before it stay on disk. Modification times
    /// are restored when the platform allows.
    ///
    /// ```no_run
    /// use syrp_io::{File, FollowSymlinks, OverwriteFiles, ZipFile};
    /// let zip = ZipFile::from_file(&File::from_cwd_relative("a.zip")?)?;
    /// zip.uncompress_to(&File::from_cwd_relative("out")?, OverwriteFiles::Yes, FollowSymlinks::No)?;
    /// # Ok::<(), syrp_io::IoError>(())
    /// ```
    #[doc(alias = "uncompressTo")]
    pub fn uncompress_to(
        &self,
        dir: &File,
        overwrite: OverwriteFiles,
        follow_symlinks: FollowSymlinks,
    ) -> Result<(), IoError> {
        for index in 0..self.num_entries() {
            self.uncompress_entry(index, dir, overwrite, follow_symlinks)?;
        }
        Ok(())
    }

    /// Extracts entry `index` into `dir`; see [`uncompress_to`](Self::uncompress_to).
    ///
    /// A symlink entry becomes a real link only on Unix and only with [`FollowSymlinks::Yes`];
    /// otherwise it is a regular file holding the link text. Directory entries create the folder.
    ///
    /// ```no_run
    /// # use syrp_io::{File, FollowSymlinks, OverwriteFiles, ZipFile};
    /// # let zip = ZipFile::from_file(&File::from_cwd_relative("a.zip")?)?;
    /// zip.uncompress_entry(0, &File::from_cwd_relative("out")?, OverwriteFiles::No, FollowSymlinks::No)?;
    /// # Ok::<(), syrp_io::IoError>(())
    /// ```
    #[doc(alias = "uncompressEntry")]
    pub fn uncompress_entry(
        &self,
        index: usize,
        dir: &File,
        overwrite: OverwriteFiles,
        follow_symlinks: FollowSymlinks,
    ) -> Result<(), IoError> {
        let entry = self
            .entry(index)
            .ok_or_else(|| IoError::malformed("there is no zip entry with that index"))?;
        let relative = safe_relative_path(entry.file_name())?;
        check_no_links(dir.full_path_name(), &relative)?;
        let target = dir.child_file(&relative);
        if !target.is_a_child_of(dir) {
            return Err(IoError::malformed(
                "a zip entry name would escape the target directory",
            ));
        }
        if entry.is_directory() {
            return target.create_directory();
        }
        let exists = fs::symlink_metadata(&target).is_ok();
        if exists && overwrite == OverwriteFiles::No {
            return Ok(());
        }
        target.parent_directory().create_directory()?;
        let mut data = self.create_stream_for_entry(index)?;
        if exists {
            target.delete_file()?;
        }
        if entry.is_symlink()
            && follow_symlinks == FollowSymlinks::Yes
            && make_link(&mut *data, &target)?
        {
            return Ok(());
        }
        let mut out = FileOutputStream::new(&target)?;
        out.write_from_input_stream(&mut *data, None)?;
        std::io::Write::flush(&mut out)?;
        drop(out);
        restore_time(entry, &target);
        Ok(())
    }
}

fn restore_time(entry: &ZipEntry, target: &File) {
    // Best effort: a file without its original time is still correctly extracted.
    let _ = target.set_last_modification_time(entry.modification_time());
}

#[cfg(unix)]
fn make_link(data: &mut dyn InputStream, target: &File) -> Result<bool, IoError> {
    let text = data.read_entire_stream_as_string()?;
    std::os::unix::fs::symlink(text, target).map_err(|e| target.at(e))?;
    Ok(true)
}

#[cfg(not(unix))]
fn make_link(_data: &mut dyn InputStream, _target: &File) -> Result<bool, IoError> {
    Ok(false)
}
