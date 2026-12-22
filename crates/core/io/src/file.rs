//! Absolute paths and filesystem operations.

use crate::{IoError, volume};
use std::cmp::Ordering;
use std::collections::HashSet;
use std::ffi::{OsStr, OsString};
use std::fs::{self, Metadata};
use std::io::{self, Read, Write};
use std::path::{Component, Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use syrp_sys::Time;

/// An absolute path. Comparison folds case on Windows and macOS, regardless of volume.
/// Paths are normalised lexically, without resolving symbolic links.
///
/// ```
/// let root = syrp_io::File::new(std::env::temp_dir())?;
/// assert_eq!(root.child_file("a/../b").parent_directory(), root);
/// # Ok::<(), syrp_io::IoError>(())
/// ```
#[derive(Clone, Debug)]
pub struct File(PathBuf);

impl AsRef<Path> for File {
    fn as_ref(&self) -> &Path {
        &self.0
    }
}
impl From<File> for PathBuf {
    fn from(file: File) -> Self {
        file.0
    }
}

fn key(s: &OsStr) -> std::borrow::Cow<'_, OsStr> {
    if !File::are_file_names_case_sensitive()
        && let Some(text) = s.to_str()
    {
        return OsString::from(text.to_lowercase()).into();
    }
    s.into()
}
impl std::hash::Hash for File {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        for part in self.0.iter().map(key) {
            part.hash(state);
        }
    }
}
impl Ord for File {
    fn cmp(&self, other: &Self) -> Ordering {
        self.0.iter().map(key).cmp(other.0.iter().map(key))
    }
}
impl PartialOrd for File {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}
impl PartialEq for File {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other).is_eq()
    }
}
impl Eq for File {}

fn legal(name: &str, path: bool) -> String {
    name.chars()
        .enumerate()
        .filter_map(|(i, c)| {
            let separator =
                path && (c == '/' || (cfg!(windows) && (c == '\\' || (i == 1 && c == ':'))));
            (separator || (!c.is_control() && !r#"<>:"/\|?*"#.contains(c))).then_some(c)
        })
        .collect()
}

pub(crate) fn time(t: SystemTime) -> Time {
    let ms = match t.duration_since(UNIX_EPOCH) {
        Ok(d) => d.as_millis() as i64,
        Err(e) => -(e.duration().as_millis() as i64),
    };
    Time::from_millis(ms)
}

impl File {
    #[doc = "Constructs an absolute path. Relative paths are rejected.\n\n    let _ = syrp_io::File::new(std::env::temp_dir());"]
    pub fn new(path: impl AsRef<Path>) -> Result<Self, IoError> {
        let path = path.as_ref();
        if !path.is_absolute() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("expected absolute path: {}", path.display()),
            )
            .into());
        }
        let mut out = PathBuf::new();
        for c in path.components() {
            match c {
                Component::ParentDir => {
                    out.pop();
                }
                Component::CurDir => (),
                _ => out.push(c),
            }
        }
        Ok(Self(out))
    }
    #[doc = "Resolves a path against the process working directory.\n\n    let _ = syrp_io::File::from_cwd_relative(\".\");"]
    pub fn from_cwd_relative(path: impl AsRef<Path>) -> Result<Self, IoError> {
        Self::new(std::env::current_dir()?.join(path))
    }
    #[doc = "The absolute path, without lossy conversion.\n\n    fn example(f: &syrp_io::File) { let _ = f.full_path_name(); }"]
    #[doc(alias = "getFullPathName")]
    pub fn full_path_name(&self) -> &Path {
        self.as_ref()
    }
    #[doc = "Last component, empty at a root.\n\n    fn example(f: &syrp_io::File) { let _ = f.file_name(); }"]
    #[doc(alias = "getFileName")]
    pub fn file_name(&self) -> &OsStr {
        self.0.file_name().unwrap_or_default()
    }
    #[doc = "Last extension including the dot, empty for a bare name.\n\n    fn example(f: &syrp_io::File) { let _ = f.file_extension(); }"]
    #[doc(alias = "getFileExtension")]
    pub fn file_extension(&self) -> OsString {
        let Some(ext) = self.0.extension() else {
            return OsString::new();
        };
        let mut dot = OsString::from(".");
        dot.push(ext);
        dot
    }
    #[doc = "Last component without its final extension.\n\n    fn example(f: &syrp_io::File) { let _ = f.file_name_without_extension(); }"]
    #[doc(alias = "getFileNameWithoutExtension")]
    pub fn file_name_without_extension(&self) -> &OsStr {
        self.0.file_stem().unwrap_or_default()
    }
    #[doc = "The enclosing directory. A root is its own parent.\n\n    fn example(f: &syrp_io::File) { let _ = f.parent_directory(); }"]
    #[doc(alias = "getParentDirectory")]
    pub fn parent_directory(&self) -> Self {
        Self(self.0.parent().unwrap_or(&self.0).to_owned())
    }
    #[doc = "Resolves a relative path. An absolute argument replaces the base.\n\n    fn example(f: &syrp_io::File) { let _ = f.child_file(\"sub\"); }"]
    #[doc(alias = "getChildFile")]
    pub fn child_file(&self, rel: impl AsRef<Path>) -> Self {
        let path = self.0.join(rel);
        // A drive-relative Windows path can remove the root. Keep the original base in that case.
        Self::new(path).unwrap_or_else(|_| self.clone())
    }
    #[doc = "Resolves a path against the parent.\n\n    fn example(f: &syrp_io::File) { let _ = f.sibling_file(\"other\"); }"]
    #[doc(alias = "getSiblingFile")]
    pub fn sibling_file(&self, rel: impl AsRef<Path>) -> Self {
        self.parent_directory().child_file(rel)
    }
    #[doc = "Replaces the last extension. A leading dot is optional.\n\n    fn example(f: &syrp_io::File) { let _ = f.with_file_extension(\"txt\"); }"]
    #[doc(alias = "withFileExtension")]
    pub fn with_file_extension(&self, ext: &str) -> Self {
        if ext.contains(std::path::is_separator) {
            return self.clone();
        }
        Self(self.0.with_extension(ext.trim_start_matches('.')))
    }
    #[doc = "True for a strict descendant at any depth.\n\n    fn example(f: &syrp_io::File, dir: &syrp_io::File) { let _ = f.is_a_child_of(dir); }"]
    #[doc(alias = "isAChildOf")]
    pub fn is_a_child_of(&self, dir: &Self) -> bool {
        let mut path = self.0.iter().map(key);
        dir.0.iter().map(key).all(|c| path.next() == Some(c)) && path.next().is_some()
    }
    #[doc = "Relative path from a directory, or the absolute path for distinct roots.\n\n    fn example(f: &syrp_io::File, dir: &syrp_io::File) { let _ = f.relative_path_from(dir); }"]
    #[doc(alias = "getRelativePathFrom")]
    pub fn relative_path_from(&self, dir: &Self) -> PathBuf {
        let shared = self
            .0
            .iter()
            .zip(&dir.0)
            .take_while(|(a, b)| key(a) == key(b))
            .count();
        if shared == 0 {
            return self.0.clone();
        }
        let mut out: PathBuf = dir.0.iter().skip(shared).map(|_| "..").collect();
        out.extend(self.0.iter().skip(shared));
        if out.as_os_str().is_empty() {
            out.push(".")
        }
        out
    }
    /// Finds an unused name, trying the bare name then numbers starting at 2.
    #[doc = "This does not reserve the name.\n\n    fn example(f: &syrp_io::File) { let _ = f.nonexistent_child_file(\"take\", \".wav\", true); }"]
    #[doc(alias = "getNonexistentChildFile")]
    pub fn nonexistent_child_file(
        &self,
        prefix: &str,
        suffix: &str,
        numbers_in_brackets: bool,
    ) -> Result<Self, IoError> {
        let first = Path::new(prefix).components().next();
        if matches!(first, Some(Component::Prefix(_)))
            || prefix.contains(std::path::is_separator)
            || suffix.contains(std::path::is_separator)
        {
            return Err(self.at(io::ErrorKind::InvalidInput.into()));
        }
        for n in 1u64.. {
            let number = if n == 1 {
                String::new()
            } else if numbers_in_brackets {
                format!(" ({n})")
            } else {
                n.to_string()
            };
            let f = self.child_file(format!("{prefix}{number}{suffix}"));
            if !f.exists()? && !f.is_symbolic_link()? {
                return Ok(f);
            }
        }
        unreachable!()
    }
    #[doc = "Removes control characters, separators and Windows-forbidden punctuation.\n\n    let _ = syrp_io::File::create_legal_file_name(\"a:b\");"]
    #[doc(alias = "createLegalFileName")]
    pub fn create_legal_file_name(name: &str) -> String {
        legal(name, false)
    }
    #[doc = "Like file name cleaning, retaining platform path separators and drive colons.\n\n    let _ = syrp_io::File::create_legal_path_name(\"dir/a?\");"]
    #[doc(alias = "createLegalPathName")]
    pub fn create_legal_path_name(name: &str) -> String {
        legal(name, true)
    }
    #[doc = "Platform default for comparison.\n\n    let _ = syrp_io::File::are_file_names_case_sensitive();"]
    #[doc(alias = "areFileNamesCaseSensitive")]
    pub const fn are_file_names_case_sensitive() -> bool {
        !cfg!(any(windows, target_os = "macos"))
    }

    pub(crate) fn at(&self, e: io::Error) -> IoError {
        IoError::from(e).with_path(&self.0)
    }
    fn meta(&self) -> Result<Metadata, IoError> {
        fs::metadata(self).map_err(|e| self.at(e))
    }
    fn check(
        &self,
        result: io::Result<Metadata>,
        test: impl FnOnce(Metadata) -> bool,
    ) -> Result<bool, IoError> {
        match result {
            Ok(m) => Ok(test(m)),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
            Err(e) => Err(self.at(e)),
        }
    }
    #[doc = "Whether the path resolves to an existing entry.\n\n    fn example(f: &syrp_io::File) { let _ = f.exists(); }"]
    pub fn exists(&self) -> Result<bool, IoError> {
        self.0.try_exists().map_err(|e| self.at(e))
    }
    #[doc = "Whether this resolves to a regular file.\n\n    fn example(f: &syrp_io::File) { let _ = f.exists_as_file(); }"]
    #[doc(alias = "existsAsFile")]
    pub fn exists_as_file(&self) -> Result<bool, IoError> {
        self.check(fs::metadata(self), |m| m.is_file())
    }
    #[doc = "Whether this resolves to a directory.\n\n    fn example(f: &syrp_io::File) { let _ = f.is_directory(); }"]
    #[doc(alias = "isDirectory")]
    pub fn is_directory(&self) -> Result<bool, IoError> {
        self.check(fs::metadata(self), |m| m.is_dir())
    }
    #[doc = "File length in bytes.\n\n    fn example(f: &syrp_io::File) { let _ = f.size(); }"]
    #[doc(alias = "getSize")]
    pub fn size(&self) -> Result<u64, IoError> {
        Ok(self.meta()?.len())
    }
    #[doc = "Last modification time.\n\n    fn example(f: &syrp_io::File) { let _ = f.last_modification_time(); }"]
    #[doc(alias = "getLastModificationTime")]
    pub fn last_modification_time(&self) -> Result<Time, IoError> {
        self.meta()?.modified().map(time).map_err(|e| self.at(e))
    }
    #[doc = "Sets the modification time without truncating the file.\n\n    fn example(f: &syrp_io::File) { let _ = f.set_last_modification_time(syrp_sys::Time::now()); }"]
    #[doc(alias = "setLastModificationTime")]
    pub fn set_last_modification_time(&self, t: Time) -> Result<(), IoError> {
        let ms = t.to_millis();
        let d = Duration::from_millis(ms.unsigned_abs());
        let value = if ms < 0 {
            UNIX_EPOCH.checked_sub(d)
        } else {
            UNIX_EPOCH.checked_add(d)
        }
        .ok_or_else(|| self.at(io::ErrorKind::InvalidInput.into()))?;
        let mut options = fs::OpenOptions::new();
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            use windows_sys::Win32::Storage::FileSystem::{
                FILE_FLAG_BACKUP_SEMANTICS, FILE_WRITE_ATTRIBUTES,
            };
            options
                .access_mode(FILE_WRITE_ATTRIBUTES)
                .custom_flags(FILE_FLAG_BACKUP_SEMANTICS);
        }
        #[cfg(not(windows))]
        options.read(true);
        options
            .open(self)
            .and_then(|f| f.set_modified(value))
            .map_err(|e| self.at(e))
    }
    #[doc = "Last access time.\n\n    fn example(f: &syrp_io::File) { let _ = f.last_access_time(); }"]
    #[doc(alias = "getLastAccessTime")]
    pub fn last_access_time(&self) -> Result<Time, IoError> {
        self.meta()?.accessed().map(time).map_err(|e| self.at(e))
    }
    #[doc = "Creation time where supported.\n\n    fn example(f: &syrp_io::File) { let _ = f.creation_time(); }"]
    #[doc(alias = "getCreationTime")]
    pub fn creation_time(&self) -> Result<Time, IoError> {
        self.meta()?.created().map(time).map_err(|e| self.at(e))
    }
    #[doc = "Tests write permissions on the file or the nearest existing parent.\n\n    fn example(f: &syrp_io::File) { let _ = f.has_write_access(); }"]
    #[doc(alias = "hasWriteAccess")]
    pub fn has_write_access(&self) -> Result<bool, IoError> {
        let mut f = self.clone();
        while !f.exists()? && f != f.parent_directory() {
            f = f.parent_directory()
        }
        volume::writable(&f).map_err(|e| f.at(e))
    }
    #[doc = "Includes broken symbolic links.\n\n    fn example(f: &syrp_io::File) { let _ = f.is_symbolic_link(); }"]
    #[doc(alias = "isSymbolicLink")]
    pub fn is_symbolic_link(&self) -> Result<bool, IoError> {
        self.check(fs::symlink_metadata(self), |m| m.is_symlink())
    }
    #[doc = "Resolves one link relative to its parent. Other entries return themselves.\n\n    fn example(f: &syrp_io::File) { let _ = f.linked_target(); }"]
    #[doc(alias = "getLinkedTarget")]
    pub fn linked_target(&self) -> Result<Self, IoError> {
        if self.is_symbolic_link()? {
            Ok(self.sibling_file(fs::read_link(self).map_err(|e| self.at(e))?))
        } else {
            Ok(self.clone())
        }
    }
    #[doc = "Creates missing parent directories as well.\n\n    fn example(f: &syrp_io::File) { let _ = f.create_directory(); }"]
    #[doc(alias = "createDirectory")]
    pub fn create_directory(&self) -> Result<(), IoError> {
        fs::create_dir_all(self).map_err(|e| self.at(e))
    }
    #[doc = "Creates an empty file and parents, preserving existing contents.\n\n    fn example(f: &syrp_io::File) { let _ = f.create(); }"]
    pub fn create(&self) -> Result<(), IoError> {
        self.parent_directory().create_directory()?;
        if self.exists_as_file()? {
            return Ok(());
        }
        fs::File::create_new(self)
            .map(|_| ())
            .map_err(|e| self.at(e))
    }
    #[doc = "Removes a file, symbolic link or empty directory. Missing entries are fine.\n\n    fn example(f: &syrp_io::File) { let _ = f.delete_file(); }"]
    #[doc(alias = "deleteFile")]
    pub fn delete_file(&self) -> Result<(), IoError> {
        let m = match fs::symlink_metadata(self) {
            Ok(m) => m,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(self.at(e)),
        };
        let dir = m.is_dir();
        #[cfg(windows)]
        let dir = {
            use std::os::windows::fs::FileTypeExt;
            dir || m.file_type().is_symlink_dir()
        };
        if dir {
            fs::remove_dir(self)
        } else {
            fs::remove_file(self)
        }
        .map_err(|e| self.at(e))
    }
    #[doc = "Deletes a tree. Following directory links can remove contents outside this tree.\n\n    fn example(f: &syrp_io::File) { let _ = f.delete_recursively(false); }"]
    #[doc(alias = "deleteRecursively")]
    pub fn delete_recursively(&self, follow_symlinks: bool) -> Result<(), IoError> {
        if follow_symlinks {
            return self.remove_tree(&mut HashSet::new());
        }
        if self.is_symbolic_link()? || !self.is_directory()? {
            return self.delete_file();
        }
        fs::remove_dir_all(self).map_err(|e| self.at(e))
    }
    fn remove_tree(&self, seen: &mut HashSet<PathBuf>) -> Result<(), IoError> {
        if self.is_directory()? && seen.insert(fs::canonicalize(self).map_err(|e| self.at(e))?) {
            for entry in fs::read_dir(self).map_err(|e| self.at(e))? {
                Self(entry.map_err(|e| self.at(e))?.path()).remove_tree(seen)?;
            }
        }
        self.delete_file()
    }
    #[doc = "Renames this entry to the destination.\n\n    fn example(f: &syrp_io::File, dest: &syrp_io::File) { let _ = f.move_file_to(dest); }"]
    #[doc(alias = "moveFileTo")]
    pub fn move_file_to(&self, dest: &Self) -> Result<(), IoError> {
        fs::rename(self, dest).map_err(|e| self.at(e))
    }
    #[doc = "Replaces the destination with this file by rename.\n\n    fn example(f: &syrp_io::File, dest: &syrp_io::File) { let _ = f.replace_with_file(dest); }"]
    #[doc(alias = "replaceWithFile")]
    pub fn replace_with_file(&self, dest: &Self) -> Result<(), IoError> {
        self.move_file_to(dest)
    }
    #[doc = "Copies contents and permissions. Refuses to overwrite the source through an alias.\n\n    fn example(f: &syrp_io::File, dest: &syrp_io::File) { let _ = f.copy_file_to(dest); }"]
    #[doc(alias = "copyFileTo")]
    pub fn copy_file_to(&self, dest: &Self) -> Result<(), IoError> {
        if dest.exists()? && same_file::is_same_file(self, dest).map_err(|e| self.at(e))? {
            return Ok(());
        }
        fs::copy(self, dest).map(|_| ()).map_err(|e| dest.at(e))
    }
    #[doc = "Copies ordinary entries between disjoint trees, skipping symbolic links.\n\n    fn example(f: &syrp_io::File, dest: &syrp_io::File) { let _ = f.copy_directory_to(dest); }"]
    #[doc(alias = "copyDirectoryTo")]
    pub fn copy_directory_to(&self, dest: &Self) -> Result<(), IoError> {
        let src = Self(fs::canonicalize(self).map_err(|e| self.at(e))?);
        // Resolve the nearest existing ancestor before creating anything.
        let mut base = dest.clone();
        while !base.exists()? && base != base.parent_directory() {
            base = base.parent_directory();
        }
        let resolved = Self(fs::canonicalize(&base).map_err(|e| base.at(e))?);
        if resolved == src
            || resolved.is_a_child_of(&src)
            || (base == *dest && src.is_a_child_of(&resolved))
        {
            return Err(dest.at(io::ErrorKind::InvalidInput.into()));
        }
        dest.create_directory()?;
        for entry in fs::read_dir(self).map_err(|e| self.at(e))? {
            let entry = entry.map_err(|e| self.at(e))?;
            let target = dest.child_file(entry.file_name());
            let ty = entry.file_type().map_err(|e| self.at(e))?;
            let child = Self(entry.path());
            if target.is_symbolic_link()? {
                return Err(target.at(io::ErrorKind::InvalidInput.into()));
            }
            if ty.is_dir() {
                child.copy_directory_to(&target)?
            } else if ty.is_file() {
                child.copy_file_to(&target)?
            }
        }
        Ok(())
    }
    #[doc = "Reads UTF-8 text.\n\n    fn example(f: &syrp_io::File) { let _ = f.load_file_as_string(); }"]
    #[doc(alias = "loadFileAsString")]
    pub fn load_file_as_string(&self) -> Result<String, IoError> {
        fs::read_to_string(self).map_err(|e| self.at(e))
    }
    #[doc = "Reads all bytes.\n\n    fn example(f: &syrp_io::File) { let _ = f.load_file_as_data(); }"]
    #[doc(alias = "loadFileAsData")]
    pub fn load_file_as_data(&self) -> Result<Vec<u8>, IoError> {
        fs::read(self).map_err(|e| self.at(e))
    }
    #[doc = "Writes UTF-8 text in place.\n\n    fn example(f: &syrp_io::File) { let _ = f.replace_with_text(\"text\"); }"]
    #[doc(alias = "replaceWithText")]
    pub fn replace_with_text(&self, text: &str) -> Result<(), IoError> {
        self.replace_with_data(text.as_bytes())
    }
    #[doc = "Writes bytes, truncating existing contents.\n\n    fn example(f: &syrp_io::File) { let _ = f.replace_with_data(b\"abc\"); }"]
    #[doc(alias = "replaceWithData")]
    pub fn replace_with_data(&self, data: &[u8]) -> Result<(), IoError> {
        fs::write(self, data).map_err(|e| self.at(e))
    }
    #[doc = "Appends UTF-8 text.\n\n    fn example(f: &syrp_io::File) { let _ = f.append_text(\"text\"); }"]
    #[doc(alias = "appendText")]
    pub fn append_text(&self, text: &str) -> Result<(), IoError> {
        self.append_data(text.as_bytes())
    }
    #[doc = "Appends bytes, creating the file if missing.\n\n    fn example(f: &syrp_io::File) { let _ = f.append_data(b\"abc\"); }"]
    #[doc(alias = "appendData")]
    pub fn append_data(&self, data: &[u8]) -> Result<(), IoError> {
        fs::OpenOptions::new()
            .append(true)
            .create(true)
            .open(self)
            .and_then(|mut f| f.write_all(data))
            .map_err(|e| self.at(e))
    }
    #[doc = "Reads UTF-8 lines without their terminators.\n\n    fn example(f: &syrp_io::File) { let _ = f.read_lines(); }"]
    #[doc(alias = "readLines")]
    pub fn read_lines(&self) -> Result<Vec<String>, IoError> {
        let text = self.load_file_as_string()?;
        Ok(text.lines().map(str::to_owned).collect())
    }
    #[doc = "Compares the bytes of two files.\n\n    fn example(f: &syrp_io::File, dest: &syrp_io::File) { let _ = f.has_identical_content_to(dest); }"]
    #[doc(alias = "hasIdenticalContentTo")]
    pub fn has_identical_content_to(&self, other: &Self) -> Result<bool, IoError> {
        if self.size()? != other.size()? {
            return Ok(false);
        }
        let mut left = fs::File::open(self).map_err(|e| self.at(e))?;
        let mut right = fs::File::open(other).map_err(|e| other.at(e))?;
        let (mut a, mut b) = ([0; 8192], [0; 8192]);
        loop {
            let n = left.read(&mut a).map_err(|e| self.at(e))?;
            if n == 0 {
                return Ok(right.read(&mut b).map_err(|e| other.at(e))? == 0);
            }
            right.read_exact(&mut b[..n]).map_err(|e| other.at(e))?;
            if a[..n] != b[..n] {
                return Ok(false);
            }
        }
    }
    #[doc = "Available bytes on this volume.\n\n    fn example(f: &syrp_io::File) { let _ = f.bytes_free_on_volume(); }"]
    #[doc(alias = "getBytesFreeOnVolume")]
    pub fn bytes_free_on_volume(&self) -> Result<u64, IoError> {
        volume::space(self).map(|s| s.0).map_err(|e| self.at(e))
    }
    #[doc = "Total bytes on this volume.\n\n    fn example(f: &syrp_io::File) { let _ = f.volume_total_size(); }"]
    #[doc(alias = "getVolumeTotalSize")]
    pub fn volume_total_size(&self) -> Result<u64, IoError> {
        volume::space(self).map(|s| s.1).map_err(|e| self.at(e))
    }
    #[doc = "Moves an entry to the user trash. Linux requires the same volume as the home trash.\n\n    fn example(f: &syrp_io::File) { let _ = f.move_to_trash(); }"]
    #[doc(alias = "moveToTrash")]
    pub fn move_to_trash(&self) -> Result<(), IoError> {
        volume::trash(self).map_err(|e| self.at(e))
    }
}
