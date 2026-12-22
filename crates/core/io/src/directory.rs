//! Directory iteration.

use crate::file::time;
use crate::file_filter::Wildcards;
use crate::{File, IoError};
use std::path::PathBuf;
use std::{fs, io, vec};
use syrp_sys::Time;

/// Which entries a directory search reports.
///
/// ```
/// use syrp_io::FileKinds;
/// let visible = FileKinds { hidden: false, ..FileKinds::FILES };
/// assert!(visible.files && !visible.directories);
/// ```
#[doc(alias = "TypesOfFileToFind")]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct FileKinds {
    /// Report everything that is not a directory.
    pub files: bool,
    /// Report directories.
    pub directories: bool,
    /// Include hidden entries, and search inside hidden directories.
    pub hidden: bool,
}

impl FileKinds {
    /// Files, hidden ones included.
    ///
    /// ```
    /// assert!(!syrp_io::FileKinds::FILES.directories);
    /// ```
    pub const FILES: Self = Self {
        files: true,
        directories: false,
        hidden: true,
    };
    /// Directories, hidden ones included.
    ///
    /// ```
    /// assert!(!syrp_io::FileKinds::DIRECTORIES.files);
    /// ```
    pub const DIRECTORIES: Self = Self {
        files: false,
        directories: true,
        hidden: true,
    };
    /// Files and directories, hidden ones included.
    ///
    /// ```
    /// assert!(syrp_io::FileKinds::ALL.files && syrp_io::FileKinds::ALL.directories);
    /// ```
    pub const ALL: Self = Self {
        files: true,
        directories: true,
        hidden: true,
    };
}

/// One entry found by a [`RangedDirectoryIterator`], with the metadata read when it was found.
///
/// A symbolic link is described by what it points to, or by the link itself when it is broken.
///
/// ```
/// use syrp_io::{File, FileKinds, RangedDirectoryIterator};
/// let dir = File::current_working_directory()?;
/// for entry in RangedDirectoryIterator::new(&dir, false, "*.toml", FileKinds::FILES)? {
///     let entry = entry?;
///     assert!(!entry.is_directory());
///     println!("{:?}: {} bytes", entry.file().file_name(), entry.size());
/// }
/// # Ok::<(), syrp_io::IoError>(())
/// ```
#[derive(Debug, Clone)]
pub struct DirectoryEntry {
    file: File,
    directory: bool,
    hidden: bool,
    read_only: bool,
    size: u64,
    modified: Option<Time>,
    created: Option<Time>,
}

impl DirectoryEntry {
    /// The entry's path. See [`DirectoryEntry`] for an example of each accessor's use.
    #[doc(alias = "getFile")]
    pub fn file(&self) -> &File {
        &self.file
    }
    /// Whether this is a directory, or a link to one.
    pub fn is_directory(&self) -> bool {
        self.directory
    }
    /// Whether the name starts with a dot (Linux and macOS) or the entry carries the hidden flag
    /// (macOS and Windows).
    pub fn is_hidden(&self) -> bool {
        self.hidden
    }
    /// Whether the read-only attribute is set (Windows) or no write permission bit is
    /// (elsewhere). [`File::has_write_access`] asks about the current user instead.
    pub fn is_read_only(&self) -> bool {
        self.read_only
    }
    /// Length in bytes, 0 for a directory.
    #[doc(alias = "getFileSize")]
    pub fn size(&self) -> u64 {
        self.size
    }
    /// Last modification time, if the filesystem records one.
    #[doc(alias = "getModificationTime")]
    pub fn modification_time(&self) -> Option<Time> {
        self.modified
    }
    /// Creation time, if the filesystem records one.
    #[doc(alias = "getCreationTime")]
    pub fn creation_time(&self) -> Option<Time> {
        self.created
    }

    /// Describes `file`. The flag says whether the entry itself is a symbolic link.
    fn read(file: File) -> io::Result<(Self, bool)> {
        let own = fs::symlink_metadata(&file)?;
        let link = own.is_symlink();
        let target = if link { fs::metadata(&file).ok() } else { None };
        let hidden = is_hidden(&file, &own);
        let meta = target.unwrap_or(own);
        let entry = Self {
            directory: meta.is_dir(),
            hidden,
            read_only: meta.permissions().readonly(),
            size: if meta.is_dir() { 0 } else { meta.len() },
            modified: meta.modified().ok().map(time),
            created: meta.created().ok().map(time),
            file,
        };
        Ok((entry, link))
    }
}

fn is_hidden(file: &File, meta: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_HIDDEN;
        let _ = file;
        meta.file_attributes() & FILE_ATTRIBUTE_HIDDEN != 0
    }
    #[cfg(not(windows))]
    {
        #[cfg(target_os = "macos")]
        let flagged = {
            use std::os::macos::fs::MetadataExt;
            meta.st_flags() & libc::UF_HIDDEN != 0
        };
        #[cfg(not(target_os = "macos"))]
        let flagged = {
            let _ = meta;
            false
        };
        flagged || file.file_name().as_encoded_bytes().starts_with(b".")
    }
}

/// One directory being searched. Its names are read up front, so that no handle stays open and
/// the number of entries is known.
#[derive(Debug)]
struct Level {
    names: vec::IntoIter<PathBuf>,
    total: usize,
    directory: File,
    /// The resolved path, filled in only when links are followed.
    real: Option<PathBuf>,
}

/// Searches a directory, optionally with everything below it.
///
/// The wildcard list (`*.wav;*.aif?`) applies to the names of reported entries only: recursion
/// enters every directory, except hidden ones when [`FileKinds::hidden`] is off. The order is
/// unspecified. Entries that disappear during the search are left out.
///
/// Items are `Result`s because a directory below the first can be unreadable. The search goes on
/// after such an error, so skipping errors skips only what cannot be read.
///
/// ```
/// use syrp_io::{File, FileKinds, RangedDirectoryIterator};
/// let dir = File::current_working_directory()?;
/// let mut search = RangedDirectoryIterator::new(&dir, true, "*.rs", FileKinds::FILES)?;
/// while let Some(entry) = search.next() {
///     println!("{:3.0}% {:?}", search.estimated_progress() * 100.0, entry?.file());
/// }
/// assert_eq!(search.estimated_progress(), 1.0);
/// # Ok::<(), syrp_io::IoError>(())
/// ```
#[derive(Debug)]
pub struct RangedDirectoryIterator {
    levels: Vec<Level>,
    /// A directory already reported but not yet entered.
    pending: Option<File>,
    wildcards: Wildcards,
    kinds: FileKinds,
    recursive: bool,
    follow_links: bool,
}

impl RangedDirectoryIterator {
    /// Starts a search. Fails if `directory` cannot be read. See [`RangedDirectoryIterator`].
    pub fn new(
        directory: &File,
        recursive: bool,
        wildcard: &str,
        kinds: FileKinds,
    ) -> Result<Self, IoError> {
        let mut search = Self {
            levels: Vec::new(),
            pending: None,
            wildcards: Wildcards::parse(wildcard),
            kinds,
            recursive,
            follow_links: false,
        };
        search.enter(directory).map_err(|e| directory.at(e))?;
        Ok(search)
    }

    /// Sets whether recursion enters links to directories. The default is not to.
    ///
    /// A link to a directory the search is already inside is reported but never entered, so
    /// cycles end. A directory reachable by several routes is reported once per route.
    ///
    /// ```
    /// use syrp_io::{File, FileKinds, RangedDirectoryIterator};
    /// let dir = File::current_working_directory()?;
    /// let search = RangedDirectoryIterator::new(&dir, true, "*", FileKinds::ALL)?
    ///     .with_followed_links(true);
    /// # Ok::<(), syrp_io::IoError>(())
    /// ```
    #[doc(alias = "FollowSymlinks")]
    #[must_use]
    pub fn with_followed_links(mut self, follow: bool) -> Self {
        self.follow_links = follow;
        self
    }

    /// How much of the search is done, from 0 to 1. It assumes that every entry of a directory
    /// takes equally long, and never decreases. See [`RangedDirectoryIterator`].
    #[doc(alias = "getEstimatedProgress")]
    pub fn estimated_progress(&self) -> f32 {
        let mut inner = if self.pending.is_some() { 0.0 } else { 1.0 };
        for level in self.levels.iter().rev() {
            // `inner` is the progress within the entry taken last.
            let taken = level.total - level.names.len();
            inner = match taken.checked_sub(1) {
                Some(done) => (done as f64 + inner) / level.total as f64,
                None if level.total == 0 => 1.0,
                None => 0.0,
            };
        }
        inner as f32
    }

    /// Reads the names in `directory`, unless that would close a cycle.
    fn enter(&mut self, directory: &File) -> io::Result<()> {
        let mut real = None;
        if self.follow_links {
            let path = fs::canonicalize(directory)?;
            for level in &mut self.levels {
                // The first level is entered before `with_followed_links` can be called.
                if level.real.is_none() {
                    level.real = Some(fs::canonicalize(&level.directory)?);
                }
                if level.real.as_ref() == Some(&path) {
                    return Ok(());
                }
            }
            real = Some(path);
        }
        let names = fs::read_dir(directory)?
            .map(|e| e.map(|e| e.path()))
            .collect::<io::Result<Vec<_>>>()?;
        self.levels.push(Level {
            total: names.len(),
            names: names.into_iter(),
            directory: directory.clone(),
            real,
        });
        Ok(())
    }
}

impl Iterator for RangedDirectoryIterator {
    type Item = Result<DirectoryEntry, IoError>;

    fn next(&mut self) -> Option<Self::Item> {
        loop {
            if let Some(directory) = self.pending.take() {
                match self.enter(&directory) {
                    Err(e) if e.kind() != io::ErrorKind::NotFound => {
                        return Some(Err(directory.at(e)));
                    }
                    _ => (),
                }
            }
            let Some(path) = self.levels.last_mut()?.names.next() else {
                self.levels.pop();
                continue;
            };
            let file = match File::new(path) {
                Ok(file) => file,
                Err(e) => return Some(Err(e)),
            };
            let (entry, link) = match DirectoryEntry::read(file.clone()) {
                Ok(found) => found,
                Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
                Err(e) => return Some(Err(file.at(e))),
            };
            if entry.hidden && !self.kinds.hidden {
                continue;
            }
            if self.recursive && entry.directory && (!link || self.follow_links) {
                self.pending = Some(file);
            }
            let wanted = if entry.directory {
                self.kinds.directories
            } else {
                self.kinds.files
            };
            if wanted && self.wildcards.matches(entry.file.file_name()) {
                return Some(Ok(entry));
            }
        }
    }
}

impl std::iter::FusedIterator for RangedDirectoryIterator {}

impl File {
    /// Collects the entries of this directory whose names match a wildcard list, in no
    /// particular order. Links to directories are reported but not entered.
    ///
    /// Any unreadable directory fails the whole search. Use [`RangedDirectoryIterator`] to skip
    /// those instead.
    ///
    /// ```
    /// use syrp_io::{File, FileKinds};
    /// let dir = File::current_working_directory()?;
    /// let mut found = dir.find_child_files(FileKinds::FILES, false, "*.toml;*.md")?;
    /// found.sort();
    /// # Ok::<(), syrp_io::IoError>(())
    /// ```
    #[doc(alias = "findChildFiles")]
    pub fn find_child_files(
        &self,
        kinds: FileKinds,
        recursive: bool,
        wildcard: &str,
    ) -> Result<Vec<Self>, IoError> {
        RangedDirectoryIterator::new(self, recursive, wildcard, kinds)?
            .map(|entry| Ok(entry?.file))
            .collect()
    }

    /// Counts the matching entries directly inside this directory.
    ///
    /// ```
    /// use syrp_io::{File, FileKinds};
    /// let dir = File::current_working_directory()?;
    /// assert_eq!(dir.number_of_child_files(FileKinds::ALL, "")?, 0);
    /// # Ok::<(), syrp_io::IoError>(())
    /// ```
    #[doc(alias = "getNumberOfChildFiles")]
    pub fn number_of_child_files(
        &self,
        kinds: FileKinds,
        wildcard: &str,
    ) -> Result<usize, IoError> {
        let mut search = RangedDirectoryIterator::new(self, false, wildcard, kinds)?;
        search.try_fold(0, |n, entry| entry.map(|_| n + 1))
    }
}
