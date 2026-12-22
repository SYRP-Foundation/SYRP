//! Wildcard matching and file filters.

use crate::File;
use std::ffi::OsStr;

/// A parsed `;`-separated wildcard list. An empty list matches nothing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Wildcards(Vec<Vec<char>>);

impl Wildcards {
    pub(crate) fn parse(list: &str) -> Self {
        let patterns = list.split(';').map(str::trim).filter(|p| !p.is_empty());
        Self(patterns.map(|p| p.chars().map(fold).collect()).collect())
    }

    /// Whether any pattern matches the whole name. Invalid Unicode matches as U+FFFD.
    pub(crate) fn matches(&self, name: &OsStr) -> bool {
        let name: Vec<char> = name.to_string_lossy().chars().map(fold).collect();
        self.0.iter().any(|p| matches(p, &name))
    }
}

/// Folds case where file names ignore it. One character in gives one out, so that `?` still
/// counts characters of the original name.
fn fold(c: char) -> char {
    if File::are_file_names_case_sensitive() {
        return c;
    }
    let mut lower = c.to_lowercase();
    match (lower.next(), lower.next()) {
        (Some(l), None) => l,
        _ => c,
    }
}

/// `*` matches any run and `?` one character. Only the latest `*` ever needs revisiting, which
/// keeps this at O(pattern * name).
fn matches(pattern: &[char], name: &[char]) -> bool {
    let (mut p, mut n) = (0, 0);
    let mut star = None;
    while n < name.len() {
        match pattern.get(p) {
            Some('*') => {
                star = Some((p, n));
                p += 1;
            }
            Some(&c) if c == '?' || c == name[n] => {
                p += 1;
                n += 1;
            }
            _ => match star {
                Some((at, from)) => {
                    star = Some((at, from + 1));
                    p = at + 1;
                    n = from + 1;
                }
                None => return false,
            },
        }
    }
    pattern[p..].iter().all(|&c| c == '*')
}

/// Decides which files and directories to show or use, for example in a file browser.
///
/// ```
/// use syrp_io::{File, FileFilter};
/// struct Takes;
/// impl FileFilter for Takes {
///     fn description(&self) -> &str {
///         "Takes"
///     }
///     fn is_file_suitable(&self, file: &File) -> bool {
///         file.file_name().to_string_lossy().starts_with("take")
///     }
///     fn is_directory_suitable(&self, _: &File) -> bool {
///         true
///     }
/// }
/// assert!(Takes.is_file_suitable(&File::from_cwd_relative("take 1.wav")?));
/// # Ok::<(), syrp_io::IoError>(())
/// ```
pub trait FileFilter {
    /// Text for the user, such as "Audio files".
    fn description(&self) -> &str;
    /// Whether to accept this file.
    fn is_file_suitable(&self, file: &File) -> bool;
    /// Whether to accept this directory.
    fn is_directory_suitable(&self, directory: &File) -> bool;
}

/// A [`FileFilter`] that matches names against wildcard lists.
///
/// Patterns are separated by `;`. `*` matches any run of characters and `?` exactly one, and
/// case is ignored where file names ignore it. An empty list accepts nothing.
///
/// ```
/// use syrp_io::{File, FileFilter, WildcardFileFilter};
/// let filter = WildcardFileFilter::new("*.wav;*.aif?", "*", "Audio files");
/// let dir = File::current_working_directory()?;
/// assert!(filter.is_file_suitable(&dir.child_file("a.aiff")));
/// assert!(!filter.is_file_suitable(&dir.child_file("a.txt")));
/// assert_eq!(filter.description(), "Audio files");
/// # Ok::<(), syrp_io::IoError>(())
/// ```
#[derive(Debug, Clone)]
pub struct WildcardFileFilter {
    files: Wildcards,
    directories: Wildcards,
    description: String,
}

impl WildcardFileFilter {
    /// Creates a filter from file patterns, directory patterns and a description.
    ///
    /// ```
    /// let _ = syrp_io::WildcardFileFilter::new("*.mid", "*", "MIDI files");
    /// ```
    pub fn new(
        file_patterns: &str,
        directory_patterns: &str,
        description: impl Into<String>,
    ) -> Self {
        Self {
            files: Wildcards::parse(file_patterns),
            directories: Wildcards::parse(directory_patterns),
            description: description.into(),
        }
    }
}

impl FileFilter for WildcardFileFilter {
    fn description(&self) -> &str {
        &self.description
    }
    fn is_file_suitable(&self, file: &File) -> bool {
        self.files.matches(file.file_name())
    }
    fn is_directory_suitable(&self, directory: &File) -> bool {
        self.directories.matches(directory.file_name())
    }
}
