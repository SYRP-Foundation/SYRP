// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! `PluginFormatHandler` and `FormatManager`: the roles of JUCE's plugin format classes that
//! deal with finding plugins. Creating instances belongs to the host crates.

use std::path::{Path, PathBuf};

use crate::{KnownPluginList, PluginDescription, PluginListError};

/// One plugin format (VST3, CLAP, LV2 ...) as far as scanning goes: where its plugins live, which
/// files might hold them, and how to read their descriptions.
///
/// The host crates (`syrp-host-*`) implement this and add creating plugin instances, which this
/// crate does not know about. Implementations must be usable from any thread: a scanner calls
/// them from a worker.
///
/// ```
/// use std::path::{Path, PathBuf};
/// use syrp_plugin_list::{PluginDescription, PluginFormatHandler, PluginListError};
///
/// struct Toy;
/// impl PluginFormatHandler for Toy {
///     fn name(&self) -> &str { "Toy" }
///     fn file_might_contain_plugins(&self, path: &Path) -> bool {
///         path.extension().is_some_and(|e| e == "toy")
///     }
///     fn find_all_types_for_file(&self, path: &Path) -> Result<Vec<PluginDescription>, PluginListError> {
///         Ok(vec![PluginDescription::new("Toy", "Toy", path.to_string_lossy())])
///     }
///     fn default_search_paths(&self) -> Vec<PathBuf> { vec![PathBuf::from("/toys")] }
///     fn search_paths_for_plugins(&self, _: &[PathBuf], _: bool, _: bool) -> Vec<String> { vec![] }
///     fn does_plugin_still_exist(&self, _: &PluginDescription) -> bool { true }
/// }
/// assert!(Toy.file_might_contain_plugins(Path::new("a.toy")));
/// assert!(Toy.can_scan_in_process());
/// ```
#[doc(alias = "AudioPluginFormat")]
pub trait PluginFormatHandler: Send + Sync {
    /// The format's name, as it appears in [`PluginDescription::format_name`].
    fn name(&self) -> &str;

    /// A quick check, by name or extension, of whether `path` could hold plugins of this format.
    /// It must not load the file.
    fn file_might_contain_plugins(&self, path: &Path) -> bool;

    /// Reads the description of every plugin in `path`, which may load the file. A file that
    /// holds none gives an empty list; a file that cannot be read gives
    /// [`PluginListError::ScanFailed`].
    fn find_all_types_for_file(
        &self,
        path: &Path,
    ) -> Result<Vec<PluginDescription>, PluginListError>;

    /// The folders this format's plugins are normally installed in.
    fn default_search_paths(&self) -> Vec<PathBuf>;

    /// The files or identifiers of plugins found under `paths`, descending into sub-folders when
    /// `recursive`. `allow_async` says the format may take its time (for example to ask the
    /// system for an index) instead of walking the folders.
    fn search_paths_for_plugins(
        &self,
        paths: &[PathBuf],
        recursive: bool,
        allow_async: bool,
    ) -> Vec<String>;

    /// Whether the plugin `description` is about still exists, cheaply, without loading it.
    fn does_plugin_still_exist(&self, description: &PluginDescription) -> bool;

    /// Whether scanning is so quick and safe that it needs no scanner process. Defaults to false.
    fn is_trivial_to_scan(&self) -> bool {
        false
    }

    /// Whether the format's plugins may be scanned inside the host process. Defaults to true.
    fn can_scan_in_process(&self) -> bool {
        true
    }

    /// Whether plugins of this format must be created on the message thread. Defaults to false.
    fn requires_message_thread_for_creation(&self) -> bool {
        false
    }
}

/// The formats a host supports, searched in the order they were added.
///
/// ```
/// use syrp_plugin_list::FormatManager;
/// let manager = FormatManager::new();
/// assert_eq!(manager.num_formats(), 0);
/// assert!(manager.format_by_name("VST3").is_none());
/// ```
#[doc(alias = "AudioPluginFormatManager")]
#[derive(Default)]
pub struct FormatManager {
    formats: Vec<Box<dyn PluginFormatHandler>>,
}

impl FormatManager {
    /// A manager with no formats.
    ///
    /// ```
    /// assert_eq!(syrp_plugin_list::FormatManager::new().num_formats(), 0);
    /// ```
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds a format after the existing ones.
    ///
    /// ```
    /// use syrp_plugin_list::{FakeFormat, FormatManager};
    /// let mut manager = FormatManager::new();
    /// manager.add_format(Box::new(FakeFormat::new("Fake")));
    /// assert_eq!(manager.num_formats(), 1);
    /// ```
    pub fn add_format(&mut self, format: Box<dyn PluginFormatHandler>) {
        self.formats.push(format);
    }

    /// How many formats were added.
    ///
    /// ```
    /// assert_eq!(syrp_plugin_list::FormatManager::new().num_formats(), 0);
    /// ```
    #[must_use]
    pub fn num_formats(&self) -> usize {
        self.formats.len()
    }

    /// The format at `index`, in the order added.
    ///
    /// ```
    /// assert!(syrp_plugin_list::FormatManager::new().format(0).is_none());
    /// ```
    #[must_use]
    pub fn format(&self, index: usize) -> Option<&dyn PluginFormatHandler> {
        self.formats.get(index).map(|f| &**f)
    }

    /// The first format whose name is exactly `name`.
    ///
    /// ```
    /// use syrp_plugin_list::{FakeFormat, FormatManager};
    /// let mut manager = FormatManager::new();
    /// manager.add_format(Box::new(FakeFormat::new("Fake")));
    /// assert!(manager.format_by_name("Fake").is_some());
    /// assert!(manager.format_by_name("fake").is_none());
    /// ```
    #[must_use]
    pub fn format_by_name(&self, name: &str) -> Option<&dyn PluginFormatHandler> {
        self.formats.iter().map(|f| &**f).find(|f| f.name() == name)
    }

    /// The format a description belongs to, by its format name.
    ///
    /// ```
    /// use syrp_plugin_list::{FakeFormat, FormatManager, PluginDescription};
    /// let mut manager = FormatManager::new();
    /// manager.add_format(Box::new(FakeFormat::new("Fake")));
    /// let d = PluginDescription::new("A", "Fake", "a");
    /// assert_eq!(manager.format_for(&d).map(|f| f.name().to_owned()), Some("Fake".to_owned()));
    /// ```
    #[must_use]
    pub fn format_for(&self, description: &PluginDescription) -> Option<&dyn PluginFormatHandler> {
        self.format_by_name(description.format_name())
    }

    /// Asks every format that [might contain plugins](PluginFormatHandler::file_might_contain_plugins)
    /// in `path`, adds what they find to `list` and returns the descriptions found (including
    /// ones the list already held).
    ///
    /// A blacklisted file is skipped and gives an empty result. If a format fails, the other
    /// formats are still tried. When nothing was found and at least one format failed, the first
    /// failure is returned as the error; otherwise the failures are dropped.
    ///
    /// ```
    /// use std::path::Path;
    /// use syrp_plugin_list::{FakeFormat, FormatManager, KnownPluginList, PluginDescription};
    /// let mut manager = FormatManager::new();
    /// manager.add_format(Box::new(
    ///     FakeFormat::new("Fake").with_file("/p/a.fake", vec![PluginDescription::new("A", "Fake", "/p/a.fake")]),
    /// ));
    /// let list = KnownPluginList::new();
    /// let found = manager.find_all_types_for_file(&list, Path::new("/p/a.fake"))?;
    /// assert_eq!((found.len(), list.num_types()), (1, 1));
    /// # Ok::<(), syrp_plugin_list::PluginListError>(())
    /// ```
    pub fn find_all_types_for_file(
        &self,
        list: &KnownPluginList,
        path: &Path,
    ) -> Result<Vec<PluginDescription>, PluginListError> {
        if list
            .blacklisted_files()
            .iter()
            .any(|f| Path::new(f) == path)
        {
            return Ok(Vec::new());
        }
        let mut found = Vec::new();
        let mut first_error = None;
        for format in &self.formats {
            if !format.file_might_contain_plugins(path) {
                continue;
            }
            match format.find_all_types_for_file(path) {
                Ok(types) => found.extend(types),
                Err(e) => {
                    first_error.get_or_insert(e);
                }
            }
        }
        match first_error {
            Some(e) if found.is_empty() => Err(e),
            _ => {
                for d in &found {
                    list.add_type(d.clone());
                }
                Ok(found)
            }
        }
    }
}
