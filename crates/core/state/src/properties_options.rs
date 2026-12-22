//! [`PropertiesFileOptions`]: where and how a settings file is stored.

use syrp_io::{File, SpecialLocation};

use crate::{StateError, StateErrorKind};

/// How the values are stored in a settings file. The first three layouts are Syrp's own;
/// the `Juce` ones need the `juce-compat` cargo feature and are for files that JUCE programs also
/// use.
///
/// ```
/// assert_eq!(syrp_state::StorageFormat::default(), syrp_state::StorageFormat::Xml);
/// ```
#[doc(alias = "PropertiesFile::StorageFormat")]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum StorageFormat {
    /// Readable XML text.
    #[doc(alias = "storeAsXML")]
    #[default]
    Xml,
    /// Length-prefixed text.
    #[doc(alias = "storeAsBinary")]
    Binary,
    /// `Binary`, compressed with gzip.
    #[doc(alias = "storeAsCompressedBinary")]
    CompressedBinary,
    /// The XML file of JUCE's `storeAsXML`, byte for byte.
    #[cfg(feature = "juce-compat")]
    JuceXml,
    /// The file of JUCE's `storeAsBinary`, byte for byte.
    #[cfg(feature = "juce-compat")]
    JuceBinary,
    /// The file of JUCE's `storeAsCompressedBinary`. The compressed bytes may differ from JUCE's,
    /// but what they unpack to does not.
    #[cfg(feature = "juce-compat")]
    JuceCompressedBinary,
}

/// The name, place and saving rules of an application's settings file.
///
/// # Default file
/// [`default_file`](Self::default_file) puts the file in a settings folder of the platform:
///
/// | Platform | Path | For all users |
/// |---|---|---|
/// | Linux | `$XDG_CONFIG_HOME/<folder>/<file>`, else `~/.config/...` | `/etc/xdg/<folder>/<file>` |
/// | macOS | `~/Library/<library sub-folder>/<folder>/<file>` | `/Library/...` |
/// | Windows | `<RoamingAppData>\<folder>\<file>` | `<ProgramData>\...` |
///
/// The base folders are [`SpecialLocation::UserApplicationData`] and
/// [`SpecialLocation::CommonApplicationData`]. `<folder>` is the folder name; if that is empty it
/// is the application name, or on macOS it is left out. `<file>` is the application name with the
/// suffix. A suffix with a leading dot replaces the name's own extension, and any other is added
/// after a dot: with `MyApp.exe`, `.settings` gives `MyApp.settings` and `settings` gives
/// `MyApp.exe.settings`.
///
/// Syrp's choices, where JUCE's documentation differs or is silent: Linux uses the XDG folders
/// rather than the home folder itself; characters that a file name cannot have are removed; a
/// folder name may hold several levels, but `.` and `..` are dropped, so the file always stays
/// below the base folder; and an empty suffix adds nothing.
///
/// ```
/// use syrp_state::PropertiesFileOptions;
/// let options = PropertiesFileOptions::new("My Synth")
///     .with_folder_name("My Company")
///     .with_base_directory(syrp_io::File::new(std::env::temp_dir())?);
/// let file = options.default_file()?;
/// assert_eq!(file.file_name(), "My Synth.settings");
/// assert_eq!(file.parent_directory().file_name(), "My Company");
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[doc(alias = "PropertiesFile::Options")]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PropertiesFileOptions {
    application_name: String,
    filename_suffix: String,
    folder_name: String,
    osx_library_sub_folder: String,
    base_directory: Option<File>,
    common_base_directory: Option<File>,
    common_to_all_users: bool,
    ignore_case_of_key_names: bool,
    do_not_save: bool,
    milliseconds_before_saving: i32,
    storage_format: StorageFormat,
    process_lock: bool,
}

impl PropertiesFileOptions {
    /// Options for the application called `application_name`. The other defaults are Syrp's
    /// choice, because JUCE's documentation gives none:
    ///
    /// | Option | Default |
    /// |---|---|
    /// | suffix | `.settings` |
    /// | folder name | empty |
    /// | macOS library sub-folder | `Application Support` |
    /// | milliseconds before saving | 1000 |
    /// | storage format | [`StorageFormat::Xml`] |
    /// | everything else | off |
    ///
    /// ```
    /// let options = syrp_state::PropertiesFileOptions::new("My Synth");
    /// assert_eq!(options.filename_suffix(), ".settings");
    /// ```
    #[must_use]
    pub fn new(application_name: impl Into<String>) -> Self {
        Self {
            application_name: application_name.into(),
            filename_suffix: ".settings".to_owned(),
            folder_name: String::new(),
            osx_library_sub_folder: "Application Support".to_owned(),
            base_directory: None,
            common_base_directory: None,
            common_to_all_users: false,
            ignore_case_of_key_names: false,
            do_not_save: false,
            milliseconds_before_saving: 1000,
            storage_format: StorageFormat::default(),
            process_lock: false,
        }
    }

    /// Sets the end of the file name. A leading dot makes a difference; see the
    /// [type documentation](Self#default-file).
    ///
    /// ```
    /// let options = syrp_state::PropertiesFileOptions::new("a.b").with_filename_suffix("ini");
    /// assert_eq!(options.filename_suffix(), "ini");
    /// ```
    #[doc(alias = "filenameSuffix")]
    #[must_use]
    pub fn with_filename_suffix(mut self, suffix: impl Into<String>) -> Self {
        self.filename_suffix = suffix.into();
        self
    }

    /// Sets the folder to keep the file in, such as a company name.
    ///
    /// ```
    /// let options = syrp_state::PropertiesFileOptions::new("a").with_folder_name("Company");
    /// assert_eq!(options.folder_name(), "Company");
    /// ```
    #[doc(alias = "folderName")]
    #[must_use]
    pub fn with_folder_name(mut self, folder: impl Into<String>) -> Self {
        self.folder_name = folder.into();
        self
    }

    /// Sets the folder inside `Library` that macOS uses. Other platforms ignore it.
    ///
    /// ```
    /// let options = syrp_state::PropertiesFileOptions::new("a")
    ///     .with_osx_library_sub_folder("Preferences");
    /// assert_eq!(options.osx_library_sub_folder(), "Preferences");
    /// ```
    #[doc(alias = "osxLibrarySubFolder")]
    #[must_use]
    pub fn with_osx_library_sub_folder(mut self, folder: impl Into<String>) -> Self {
        self.osx_library_sub_folder = folder.into();
        self
    }

    /// Uses `directory` in place of the platform's settings folder of the user, for tests and for
    /// applications that keep their settings beside themselves. The folders below it stay the
    /// same. (Syrp only.)
    ///
    /// ```
    /// let here = syrp_io::File::current_working_directory()?;
    /// let options = syrp_state::PropertiesFileOptions::new("a").with_base_directory(here.clone());
    /// assert_eq!(options.base_directory(), Some(&here));
    /// # Ok::<(), syrp_io::IoError>(())
    /// ```
    #[must_use]
    pub fn with_base_directory(mut self, directory: File) -> Self {
        self.base_directory = Some(directory);
        self
    }

    /// Like [`with_base_directory`](Self::with_base_directory), for the folder shared by all
    /// users.
    ///
    /// ```
    /// let here = syrp_io::File::current_working_directory()?;
    /// let options =
    ///     syrp_state::PropertiesFileOptions::new("a").with_common_base_directory(here.clone());
    /// assert_eq!(options.common_base_directory(), Some(&here));
    /// # Ok::<(), syrp_io::IoError>(())
    /// ```
    #[must_use]
    pub fn with_common_base_directory(mut self, directory: File) -> Self {
        self.common_base_directory = Some(directory);
        self
    }

    /// Sets whether the file is shared by all users of the computer.
    ///
    /// ```
    /// let options = syrp_state::PropertiesFileOptions::new("a").with_common_to_all_users(true);
    /// assert!(options.common_to_all_users());
    /// ```
    #[doc(alias = "commonToAllUsers")]
    #[must_use]
    pub fn with_common_to_all_users(mut self, common: bool) -> Self {
        self.common_to_all_users = common;
        self
    }

    /// Sets whether keys that differ only in case are the same key.
    ///
    /// ```
    /// let options = syrp_state::PropertiesFileOptions::new("a").with_ignore_case_of_key_names(true);
    /// assert!(options.ignore_case_of_key_names());
    /// ```
    #[doc(alias = "ignoreCaseOfKeyNames")]
    #[must_use]
    pub fn with_ignore_case_of_key_names(mut self, ignore: bool) -> Self {
        self.ignore_case_of_key_names = ignore;
        self
    }

    /// Sets whether the file is never written, so that changes last only while the program runs.
    ///
    /// ```
    /// let options = syrp_state::PropertiesFileOptions::new("a").with_do_not_save(true);
    /// assert!(options.do_not_save());
    /// ```
    #[doc(alias = "doNotSave")]
    #[must_use]
    pub fn with_do_not_save(mut self, do_not_save: bool) -> Self {
        self.do_not_save = do_not_save;
        self
    }

    /// Sets how long after the last change the file is saved. Zero saves at once, and a negative
    /// value never saves by itself.
    ///
    /// ```
    /// let options = syrp_state::PropertiesFileOptions::new("a").with_milliseconds_before_saving(-1);
    /// assert_eq!(options.milliseconds_before_saving(), -1);
    /// ```
    #[doc(alias = "millisecondsBeforeSaving")]
    #[must_use]
    pub fn with_milliseconds_before_saving(mut self, milliseconds: i32) -> Self {
        self.milliseconds_before_saving = milliseconds;
        self
    }

    /// Sets the layout of the file.
    ///
    /// ```
    /// use syrp_state::{PropertiesFileOptions, StorageFormat};
    /// let options = PropertiesFileOptions::new("a").with_storage_format(StorageFormat::Binary);
    /// assert_eq!(options.storage_format(), StorageFormat::Binary);
    /// ```
    #[doc(alias = "storageFormat")]
    #[must_use]
    pub fn with_storage_format(mut self, format: StorageFormat) -> Self {
        self.storage_format = format;
        self
    }

    /// Sets whether loading and saving hold an exclusive lock on a file beside this one, named
    /// with `.lock` added, so that several processes can use the same file.
    ///
    /// ```
    /// let options = syrp_state::PropertiesFileOptions::new("a").with_process_lock(true);
    /// assert!(options.process_lock());
    /// ```
    #[doc(alias = "processLock")]
    #[must_use]
    pub fn with_process_lock(mut self, lock: bool) -> Self {
        self.process_lock = lock;
        self
    }

    /// The application's name. See [`new`](Self::new).
    #[doc(alias = "applicationName")]
    #[must_use]
    pub fn application_name(&self) -> &str {
        &self.application_name
    }

    /// See [`with_filename_suffix`](Self::with_filename_suffix).
    #[must_use]
    pub fn filename_suffix(&self) -> &str {
        &self.filename_suffix
    }

    /// See [`with_folder_name`](Self::with_folder_name).
    #[must_use]
    pub fn folder_name(&self) -> &str {
        &self.folder_name
    }

    /// See [`with_osx_library_sub_folder`](Self::with_osx_library_sub_folder).
    #[must_use]
    pub fn osx_library_sub_folder(&self) -> &str {
        &self.osx_library_sub_folder
    }

    /// See [`with_base_directory`](Self::with_base_directory).
    #[must_use]
    pub fn base_directory(&self) -> Option<&File> {
        self.base_directory.as_ref()
    }

    /// See [`with_common_base_directory`](Self::with_common_base_directory).
    #[must_use]
    pub fn common_base_directory(&self) -> Option<&File> {
        self.common_base_directory.as_ref()
    }

    /// See [`with_common_to_all_users`](Self::with_common_to_all_users).
    #[must_use]
    pub fn common_to_all_users(&self) -> bool {
        self.common_to_all_users
    }

    /// See [`with_ignore_case_of_key_names`](Self::with_ignore_case_of_key_names).
    #[must_use]
    pub fn ignore_case_of_key_names(&self) -> bool {
        self.ignore_case_of_key_names
    }

    /// See [`with_do_not_save`](Self::with_do_not_save).
    #[must_use]
    pub fn do_not_save(&self) -> bool {
        self.do_not_save
    }

    /// See [`with_milliseconds_before_saving`](Self::with_milliseconds_before_saving).
    #[must_use]
    pub fn milliseconds_before_saving(&self) -> i32 {
        self.milliseconds_before_saving
    }

    /// See [`with_storage_format`](Self::with_storage_format).
    #[must_use]
    pub fn storage_format(&self) -> StorageFormat {
        self.storage_format
    }

    /// See [`with_process_lock`](Self::with_process_lock).
    #[must_use]
    pub fn process_lock(&self) -> bool {
        self.process_lock
    }

    /// The file these options describe, by the [table above](Self#default-file). Nothing is
    /// created.
    ///
    /// # Errors
    /// - `SYRP-STATE-0024` if the application name is empty once cleaned.
    /// - `SYRP-STATE-0025` on macOS if the library sub-folder is empty.
    /// - `SYRP-STATE-0026` if the platform gives no settings folder.
    ///
    /// ```
    /// use syrp_state::{PropertiesFileOptions, StateErrorKind};
    /// let err = PropertiesFileOptions::new("").default_file().unwrap_err();
    /// assert_eq!(err.kind(), StateErrorKind::MissingApplicationName);
    /// ```
    #[doc(alias = "getDefaultFile")]
    pub fn default_file(&self) -> Result<File, StateError> {
        let parts = self.relative_path(cfg!(target_os = "macos"))?;
        let (chosen, location) = if self.common_to_all_users {
            let location = SpecialLocation::CommonApplicationData;
            (&self.common_base_directory, location)
        } else {
            (&self.base_directory, SpecialLocation::UserApplicationData)
        };
        let base = match chosen {
            Some(directory) => directory.clone(),
            None => File::special_location(location)
                .map_err(|_| StateError::new(StateErrorKind::NoSettingsFolder))?,
        };
        Ok(parts.iter().fold(base, |dir, part| dir.child_file(part)))
    }

    /// The folders below the base folder, then the file name.
    fn relative_path(&self, macos: bool) -> Result<Vec<String>, StateError> {
        let name = File::create_legal_file_name(&self.application_name);
        let name = name.trim();
        if name.trim_matches('.').is_empty() {
            return Err(StateError::new(StateErrorKind::MissingApplicationName));
        }
        let mut parts = Vec::new();
        if macos {
            parts = folders(&self.osx_library_sub_folder);
            if parts.is_empty() {
                return Err(StateError::new(StateErrorKind::MissingLibrarySubFolder));
            }
        }
        let folder = folders(&self.folder_name);
        if folder.is_empty() && !macos {
            parts.push(name.to_owned());
        }
        parts.extend(folder);

        let suffix = File::create_legal_file_name(&self.filename_suffix);
        parts.push(if suffix.starts_with('.') {
            let stem = match name.rsplit_once('.') {
                Some((stem, _)) if !stem.is_empty() => stem,
                _ => name,
            };
            format!("{stem}{suffix}")
        } else if suffix.is_empty() {
            name.to_owned()
        } else {
            format!("{name}.{suffix}")
        });
        Ok(parts)
    }
}

/// The levels of a folder name that are safe to put below another folder.
fn folders(path: &str) -> Vec<String> {
    path.split(['/', '\\'])
        .map(|part| File::create_legal_file_name(part).trim().to_owned())
        .filter(|part| !part.trim_matches('.').is_empty())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn path(options: &PropertiesFileOptions, macos: bool) -> String {
        options.relative_path(macos).unwrap().join("/")
    }

    #[test]
    fn b2_folder_rules_of_each_platform() {
        let options = PropertiesFileOptions::new("Synth").with_osx_library_sub_folder("Prefs");
        assert_eq!(path(&options, true), "Prefs/Synth.settings");
        assert_eq!(path(&options, false), "Synth/Synth.settings");
        let options = options.with_folder_name("Company");
        assert_eq!(path(&options, true), "Prefs/Company/Synth.settings");
        assert_eq!(path(&options, false), "Company/Synth.settings");
    }

    #[test]
    fn b2_macos_needs_a_library_sub_folder() {
        let options = PropertiesFileOptions::new("Synth").with_osx_library_sub_folder("");
        let err = options.relative_path(true).unwrap_err();
        assert_eq!(err.kind(), StateErrorKind::MissingLibrarySubFolder);
        assert_eq!(path(&options, false), "Synth/Synth.settings");
    }
}
