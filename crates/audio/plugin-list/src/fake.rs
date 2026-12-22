// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! `FakeFormat`: a scripted format for tests (feature `test-support`).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use crate::{PluginDescription, PluginFormatHandler, PluginListError};

#[derive(Debug, Clone)]
enum Script {
    Found(Vec<PluginDescription>),
    Fail(String),
    Crash,
}

/// A format whose answers are scripted per file, for tests of scanners and lists. Files it has
/// no script for are not plugin files.
///
/// A scripted file can give descriptions ([`with_file`](Self::with_file)), fail with a message
/// ([`with_failure`](Self::with_failure)) or crash ([`with_crash`](Self::with_crash)): a crash
/// panics inside `find_all_types_for_file`, standing in for a plugin that takes the scanner
/// down. [`with_delay`](Self::with_delay) makes every scan sleep first.
///
/// ```
/// use std::path::Path;
/// use syrp_plugin_list::{FakeFormat, PluginDescription, PluginFormatHandler};
/// let f = FakeFormat::new("Fake").with_file("/p/a", vec![PluginDescription::new("A", "Fake", "/p/a")]);
/// assert!(f.file_might_contain_plugins(Path::new("/p/a")));
/// assert_eq!(f.find_all_types_for_file(Path::new("/p/a"))?.len(), 1);
/// assert_eq!(f.scan_count(), 1);
/// # Ok::<(), syrp_plugin_list::PluginListError>(())
/// ```
#[derive(Debug)]
pub struct FakeFormat {
    name: String,
    files: HashMap<PathBuf, Script>,
    delay: Duration,
    search_paths: Vec<PathBuf>,
    trivial: bool,
    scans: AtomicUsize,
}

impl FakeFormat {
    /// A format with this name and no scripted files.
    ///
    /// ```
    /// use syrp_plugin_list::{FakeFormat, PluginFormatHandler};
    /// assert_eq!(FakeFormat::new("Fake").name(), "Fake");
    /// ```
    #[must_use]
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            files: HashMap::new(),
            delay: Duration::ZERO,
            search_paths: Vec::new(),
            trivial: false,
            scans: AtomicUsize::new(0),
        }
    }

    /// Scripts `path` to hold these plugins.
    ///
    /// ```
    /// use std::path::Path;
    /// use syrp_plugin_list::{FakeFormat, PluginFormatHandler};
    /// assert!(FakeFormat::new("F").with_file("/a", vec![]).file_might_contain_plugins(Path::new("/a")));
    /// ```
    #[must_use]
    pub fn with_file(mut self, path: impl Into<PathBuf>, plugins: Vec<PluginDescription>) -> Self {
        self.files.insert(path.into(), Script::Found(plugins));
        self
    }

    /// Scripts `path` to fail with [`PluginListError::ScanFailed`] and this message.
    ///
    /// ```
    /// use std::path::Path;
    /// use syrp_plugin_list::{FakeFormat, PluginFormatHandler};
    /// let f = FakeFormat::new("F").with_failure("/bad", "damaged");
    /// assert!(f.find_all_types_for_file(Path::new("/bad")).is_err());
    /// ```
    #[must_use]
    pub fn with_failure(mut self, path: impl Into<PathBuf>, message: impl Into<String>) -> Self {
        self.files.insert(path.into(), Script::Fail(message.into()));
        self
    }

    /// Scripts `path` to panic when scanned, simulating a plugin that crashes its scanner.
    ///
    /// ```
    /// use syrp_plugin_list::FakeFormat;
    /// let _ = FakeFormat::new("F").with_crash("/boom");
    /// ```
    #[must_use]
    pub fn with_crash(mut self, path: impl Into<PathBuf>) -> Self {
        self.files.insert(path.into(), Script::Crash);
        self
    }

    /// Makes every scan sleep for `delay` before it answers.
    ///
    /// ```
    /// use std::time::Duration;
    /// use syrp_plugin_list::FakeFormat;
    /// let _ = FakeFormat::new("F").with_delay(Duration::from_millis(1));
    /// ```
    #[must_use]
    pub fn with_delay(mut self, delay: Duration) -> Self {
        self.delay = delay;
        self
    }

    /// Sets what [`default_search_paths`](PluginFormatHandler::default_search_paths) returns.
    ///
    /// ```
    /// use std::path::PathBuf;
    /// use syrp_plugin_list::{FakeFormat, PluginFormatHandler};
    /// let f = FakeFormat::new("F").with_default_search_paths(vec![PathBuf::from("/x")]);
    /// assert_eq!(f.default_search_paths(), [PathBuf::from("/x")]);
    /// ```
    #[must_use]
    pub fn with_default_search_paths(mut self, paths: Vec<PathBuf>) -> Self {
        self.search_paths = paths;
        self
    }

    /// Sets what [`is_trivial_to_scan`](PluginFormatHandler::is_trivial_to_scan) returns.
    ///
    /// ```
    /// use syrp_plugin_list::{FakeFormat, PluginFormatHandler};
    /// assert!(FakeFormat::new("F").with_trivial_scan(true).is_trivial_to_scan());
    /// ```
    #[must_use]
    pub fn with_trivial_scan(mut self, trivial: bool) -> Self {
        self.trivial = trivial;
        self
    }

    /// How many times `find_all_types_for_file` has been called, including failed and crashed scans.
    ///
    /// ```
    /// assert_eq!(syrp_plugin_list::FakeFormat::new("F").scan_count(), 0);
    /// ```
    #[must_use]
    pub fn scan_count(&self) -> usize {
        self.scans.load(Ordering::SeqCst)
    }
}

impl PluginFormatHandler for FakeFormat {
    fn name(&self) -> &str {
        &self.name
    }

    fn file_might_contain_plugins(&self, path: &Path) -> bool {
        self.files.contains_key(path)
    }

    fn find_all_types_for_file(
        &self,
        path: &Path,
    ) -> Result<Vec<PluginDescription>, PluginListError> {
        self.scans.fetch_add(1, Ordering::SeqCst);
        if !self.delay.is_zero() {
            std::thread::sleep(self.delay);
        }
        match self.files.get(path) {
            Some(Script::Found(plugins)) => Ok(plugins.clone()),
            Some(Script::Fail(message)) => Err(PluginListError::ScanFailed {
                file: path.to_string_lossy().into_owned(),
                message: message.clone(),
            }),
            Some(Script::Crash) => panic!(
                "FakeFormat: simulated crash while scanning {}",
                path.display()
            ),
            None => Ok(Vec::new()),
        }
    }

    fn default_search_paths(&self) -> Vec<PathBuf> {
        self.search_paths.clone()
    }

    /// The scripted files under any of `paths` (every one when `recursive`, only direct children
    /// otherwise), sorted by name.
    fn search_paths_for_plugins(
        &self,
        paths: &[PathBuf],
        recursive: bool,
        _allow_async: bool,
    ) -> Vec<String> {
        let mut found: Vec<String> = self
            .files
            .keys()
            .filter(|file| {
                paths.iter().any(|root| {
                    file.strip_prefix(root)
                        .is_ok_and(|rest| recursive || rest.components().count() == 1)
                })
            })
            .map(|file| file.to_string_lossy().into_owned())
            .collect();
        found.sort();
        found
    }

    /// True while the description's file is scripted and still lists a duplicate of it.
    fn does_plugin_still_exist(&self, description: &PluginDescription) -> bool {
        match self.files.get(Path::new(description.file_or_identifier())) {
            Some(Script::Found(plugins)) => plugins.iter().any(|p| p.is_duplicate_of(description)),
            _ => false,
        }
    }

    fn is_trivial_to_scan(&self) -> bool {
        self.trivial
    }
}
