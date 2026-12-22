//! Lists of directories to search.

use crate::{File, FileKinds, IoError};
use std::fmt;
use std::str::FromStr;

/// An ordered list of directories, such as the folders to scan for plugins.
///
/// The text form separates directories with `;`. A directory containing `;`, `"` or outer spaces
/// is written in double quotes, with any `"` inside doubled. Parsing accepts the same form, skips
/// empty items, and rejects relative paths. Names that are not valid Unicode do not survive the
/// text form.
///
/// ```
/// use syrp_io::{File, FileSearchPath};
/// let dir = File::current_working_directory()?;
/// let path: FileSearchPath = [dir.child_file("a"), dir.child_file("b;c")].into_iter().collect();
/// assert_eq!(path.to_string().parse::<FileSearchPath>()?, path);
/// # Ok::<(), syrp_io::IoError>(())
/// ```
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FileSearchPath {
    directories: Vec<File>,
}

impl FileSearchPath {
    /// An empty list.
    ///
    /// ```
    /// assert!(syrp_io::FileSearchPath::new().directories().is_empty());
    /// ```
    pub const fn new() -> Self {
        Self {
            directories: Vec::new(),
        }
    }

    /// The directories, in search order. See [`FileSearchPath::add`].
    pub fn directories(&self) -> &[File] {
        &self.directories
    }

    /// Appends a directory.
    ///
    /// ```
    /// use syrp_io::{File, FileSearchPath};
    /// let mut path = FileSearchPath::new();
    /// path.add(File::current_working_directory()?);
    /// assert_eq!(path.directories().len(), 1);
    /// # Ok::<(), syrp_io::IoError>(())
    /// ```
    pub fn add(&mut self, directory: File) {
        self.directories.push(directory);
    }

    /// Inserts a directory at `index`, or at the end if `index` is past it.
    ///
    /// ```
    /// use syrp_io::{File, FileSearchPath};
    /// let mut path = FileSearchPath::new();
    /// path.insert(9, File::current_working_directory()?);
    /// assert_eq!(path.directories().len(), 1);
    /// # Ok::<(), syrp_io::IoError>(())
    /// ```
    pub fn insert(&mut self, index: usize, directory: File) {
        let index = index.min(self.directories.len());
        self.directories.insert(index, directory);
    }

    /// Appends a directory unless it is listed already. Returns whether it was added.
    ///
    /// ```
    /// use syrp_io::{File, FileSearchPath};
    /// let mut path = FileSearchPath::new();
    /// assert!(path.add_if_not_already_there(File::current_working_directory()?));
    /// assert!(!path.add_if_not_already_there(File::current_working_directory()?));
    /// # Ok::<(), syrp_io::IoError>(())
    /// ```
    #[doc(alias = "addIfNotAlreadyThere")]
    pub fn add_if_not_already_there(&mut self, directory: File) -> bool {
        let is_new = !self.directories.contains(&directory);
        if is_new {
            self.directories.push(directory);
        }
        is_new
    }

    /// Removes and returns the directory at `index`, if there is one.
    ///
    /// ```
    /// assert_eq!(syrp_io::FileSearchPath::new().remove(0), None);
    /// ```
    pub fn remove(&mut self, index: usize) -> Option<File> {
        (index < self.directories.len()).then(|| self.directories.remove(index))
    }

    /// Removes repeated directories and those inside another listed directory, which a recursive
    /// search would visit twice.
    ///
    /// ```
    /// use syrp_io::{File, FileSearchPath};
    /// let dir = File::current_working_directory()?;
    /// let mut path: FileSearchPath = [dir.child_file("sub"), dir.clone()].into_iter().collect();
    /// path.remove_redundant_paths();
    /// assert_eq!(path.directories(), [dir]);
    /// # Ok::<(), syrp_io::IoError>(())
    /// ```
    #[doc(alias = "removeRedundantPaths")]
    pub fn remove_redundant_paths(&mut self) {
        let mut kept: Vec<File> = Vec::new();
        for (i, dir) in self.directories.iter().enumerate() {
            let inside_another = self.directories.iter().any(|d| dir.is_a_child_of(d));
            if !inside_another && !self.directories[..i].contains(dir) {
                kept.push(dir.clone());
            }
        }
        self.directories = kept;
    }

    /// Removes everything that is not an existing directory. If one cannot be checked, returns
    /// the error and changes nothing.
    ///
    /// ```
    /// use syrp_io::{File, FileSearchPath};
    /// let mut path = FileSearchPath::new();
    /// path.add(File::from_cwd_relative("no such folder")?);
    /// path.remove_nonexistent_paths()?;
    /// assert!(path.directories().is_empty());
    /// # Ok::<(), syrp_io::IoError>(())
    /// ```
    #[doc(alias = "removeNonExistentPaths")]
    pub fn remove_nonexistent_paths(&mut self) -> Result<(), IoError> {
        let mut kept = Vec::new();
        for dir in &self.directories {
            if dir.is_directory()? {
                kept.push(dir.clone());
            }
        }
        self.directories = kept;
        Ok(())
    }

    /// Runs [`File::find_child_files`] in each directory in turn. Directories that do not exist
    /// are passed over. Overlapping directories give repeated results.
    ///
    /// ```
    /// use syrp_io::{FileKinds, FileSearchPath};
    /// assert!(FileSearchPath::new().find_child_files(FileKinds::FILES, true, "*")?.is_empty());
    /// # Ok::<(), syrp_io::IoError>(())
    /// ```
    #[doc(alias = "findChildFiles")]
    pub fn find_child_files(
        &self,
        kinds: FileKinds,
        recursive: bool,
        wildcard: &str,
    ) -> Result<Vec<File>, IoError> {
        let mut found = Vec::new();
        for dir in &self.directories {
            if dir.is_directory()? {
                found.extend(dir.find_child_files(kinds, recursive, wildcard)?);
            }
        }
        Ok(found)
    }

    /// Whether `file` is directly inside a listed directory or, if `recursive`, at any depth
    /// below one. Compares paths only: the file need not exist.
    ///
    /// ```
    /// use syrp_io::{File, FileSearchPath};
    /// let dir = File::current_working_directory()?;
    /// let path: FileSearchPath = [dir.clone()].into_iter().collect();
    /// assert!(path.is_file_in_path(&dir.child_file("a/b"), true));
    /// assert!(!path.is_file_in_path(&dir.child_file("a/b"), false));
    /// # Ok::<(), syrp_io::IoError>(())
    /// ```
    #[doc(alias = "isFileInPath")]
    pub fn is_file_in_path(&self, file: &File, recursive: bool) -> bool {
        let parent = file.parent_directory();
        self.directories
            .iter()
            .any(|dir| file.is_a_child_of(dir) && (recursive || parent == *dir))
    }
}

impl FromIterator<File> for FileSearchPath {
    fn from_iter<I: IntoIterator<Item = File>>(iter: I) -> Self {
        Self {
            directories: iter.into_iter().collect(),
        }
    }
}

impl fmt::Display for FileSearchPath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (i, dir) in self.directories.iter().enumerate() {
            if i > 0 {
                f.write_str(";")?;
            }
            let text = dir.full_path_name().to_string_lossy();
            if text.contains([';', '"']) || text.trim() != text {
                write!(f, "\"{}\"", text.replace('"', "\"\""))?;
            } else {
                f.write_str(&text)?;
            }
        }
        Ok(())
    }
}

impl FromStr for FileSearchPath {
    type Err = IoError;

    fn from_str(text: &str) -> Result<Self, IoError> {
        let mut path = Self::new();
        let mut item = String::new();
        // Length of `item` without unquoted trailing spaces.
        let mut end = 0;
        let mut quoted = false;
        let mut chars = text.chars().peekable();
        loop {
            match chars.next() {
                Some('"') if quoted && chars.peek() == Some(&'"') => {
                    chars.next();
                    item.push('"');
                    end = item.len();
                }
                Some('"') => quoted = !quoted,
                Some(c) if quoted || (c != ';' && !c.is_whitespace()) => {
                    item.push(c);
                    end = item.len();
                }
                Some(c) if c != ';' => {
                    if !item.is_empty() {
                        item.push(c);
                    }
                }
                separator => {
                    item.truncate(end);
                    if !item.is_empty() {
                        path.add(File::new(&item)?);
                    }
                    if separator.is_none() {
                        return Ok(path);
                    }
                    item.clear();
                    end = 0;
                }
            }
        }
    }
}
