// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! `PluginDescription`: what a scanner learned about one plugin.

use syrp_plugin_api::{PluginCategory, PluginDescriptor, PluginFormat};
use syrp_sys::Time;

use crate::PluginListError;

/// One plugin as a scanner found it: names, format, where it lives, how to tell it from other
/// plugins, and its channel counts.
///
/// A plugin file can hold several plugins, and each has its own description. Fields are private;
/// read them with the getters and set them with the `with_` builders. Two descriptions are the
/// same plugin when [`is_duplicate_of`](Self::is_duplicate_of) says so, and are compared quickly
/// through [`identifier_string`](Self::identifier_string).
///
/// ```
/// use syrp_plugin_list::PluginDescription;
/// let d = PluginDescription::new("Gain", "VST3", "/plugins/gain.vst3")
///     .with_manufacturer("Example Audio")
///     .with_channels(2, 2)
///     .with_uid(0x1234);
/// assert_eq!((d.name(), d.manufacturer(), d.num_input_channels()), ("Gain", "Example Audio", 2));
/// assert!(!d.is_instrument());
/// ```
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub struct PluginDescription {
    name: String,
    descriptive_name: String,
    format_name: String,
    category: String,
    manufacturer: String,
    version: String,
    file_or_identifier: String,
    last_file_modification_time: Time,
    last_info_update_time: Time,
    deprecated_uid: u32,
    uid: u32,
    is_instrument: bool,
    num_input_channels: u32,
    num_output_channels: u32,
    has_shared_container: bool,
    has_ara_extension: bool,
}

/// FNV-1a over the bytes: Syrp's own hash for identifier strings and descriptor uids.
fn fnv1a(text: &str) -> u32 {
    text.bytes().fold(0x811c_9dc5_u32, |h, b| {
        (h ^ u32::from(b)).wrapping_mul(0x0100_0193)
    })
}

impl PluginDescription {
    /// A description with a name, a format name (such as `VST3`) and the file or identifier that
    /// locates the plugin. Everything else starts empty, zero or false.
    ///
    /// ```
    /// use syrp_plugin_list::PluginDescription;
    /// let d = PluginDescription::new("Gain", "CLAP", "com.example.gain");
    /// assert_eq!((d.name(), d.format_name(), d.file_or_identifier()), ("Gain", "CLAP", "com.example.gain"));
    /// assert_eq!(d.uid(), 0);
    /// ```
    #[must_use]
    pub fn new(
        name: impl Into<String>,
        format_name: impl Into<String>,
        file_or_identifier: impl Into<String>,
    ) -> Self {
        Self {
            name: name.into(),
            format_name: format_name.into(),
            file_or_identifier: file_or_identifier.into(),
            ..Self::default()
        }
    }

    /// The plugin's name.
    ///
    /// ```
    /// use syrp_plugin_list::PluginDescription;
    /// let d = PluginDescription::new("Gain", "VST3", "g.vst3").with_name("Gain");
    /// assert_eq!(d.name(), "Gain");
    /// ```
    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Sets the name (see [`name`](Self::name)).
    ///
    /// ```
    /// use syrp_plugin_list::PluginDescription;
    /// let d = PluginDescription::new("Gain", "VST3", "g.vst3").with_name("Gain");
    /// assert_eq!(d.name(), "Gain");
    /// ```
    #[must_use]
    pub fn with_name(mut self, value: impl Into<String>) -> Self {
        self.name = value.into();
        self
    }

    /// A longer name that can say more about the plugin, empty until set.
    ///
    /// ```
    /// use syrp_plugin_list::PluginDescription;
    /// let d = PluginDescription::new("Gain", "VST3", "g.vst3").with_descriptive_name("Gain (stereo)");
    /// assert_eq!(d.descriptive_name(), "Gain (stereo)");
    /// ```
    #[must_use]
    pub fn descriptive_name(&self) -> &str {
        &self.descriptive_name
    }

    /// Sets the descriptive name (see [`descriptive_name`](Self::descriptive_name)).
    ///
    /// ```
    /// use syrp_plugin_list::PluginDescription;
    /// let d = PluginDescription::new("Gain", "VST3", "g.vst3").with_descriptive_name("Gain (stereo)");
    /// assert_eq!(d.descriptive_name(), "Gain (stereo)");
    /// ```
    #[must_use]
    pub fn with_descriptive_name(mut self, value: impl Into<String>) -> Self {
        self.descriptive_name = value.into();
        self
    }

    /// Free-text category, such as `Dynamics`; empty until set.
    ///
    /// ```
    /// use syrp_plugin_list::PluginDescription;
    /// let d = PluginDescription::new("Gain", "VST3", "g.vst3").with_category("Dynamics");
    /// assert_eq!(d.category(), "Dynamics");
    /// ```
    #[must_use]
    pub fn category(&self) -> &str {
        &self.category
    }

    /// Sets the category (see [`category`](Self::category)).
    ///
    /// ```
    /// use syrp_plugin_list::PluginDescription;
    /// let d = PluginDescription::new("Gain", "VST3", "g.vst3").with_category("Dynamics");
    /// assert_eq!(d.category(), "Dynamics");
    /// ```
    #[must_use]
    pub fn with_category(mut self, value: impl Into<String>) -> Self {
        self.category = value.into();
        self
    }

    /// The manufacturer's name.
    ///
    /// ```
    /// use syrp_plugin_list::PluginDescription;
    /// let d = PluginDescription::new("Gain", "VST3", "g.vst3").with_manufacturer("Example Audio");
    /// assert_eq!(d.manufacturer(), "Example Audio");
    /// ```
    #[must_use]
    pub fn manufacturer(&self) -> &str {
        &self.manufacturer
    }

    /// Sets the manufacturer (see [`manufacturer`](Self::manufacturer)).
    ///
    /// ```
    /// use syrp_plugin_list::PluginDescription;
    /// let d = PluginDescription::new("Gain", "VST3", "g.vst3").with_manufacturer("Example Audio");
    /// assert_eq!(d.manufacturer(), "Example Audio");
    /// ```
    #[must_use]
    pub fn with_manufacturer(mut self, value: impl Into<String>) -> Self {
        self.manufacturer = value.into();
        self
    }

    /// The version, as the plugin reports it.
    ///
    /// ```
    /// use syrp_plugin_list::PluginDescription;
    /// let d = PluginDescription::new("Gain", "VST3", "g.vst3").with_version("1.2.0");
    /// assert_eq!(d.version(), "1.2.0");
    /// ```
    #[must_use]
    pub fn version(&self) -> &str {
        &self.version
    }

    /// Sets the version (see [`version`](Self::version)).
    ///
    /// ```
    /// use syrp_plugin_list::PluginDescription;
    /// let d = PluginDescription::new("Gain", "VST3", "g.vst3").with_version("1.2.0");
    /// assert_eq!(d.version(), "1.2.0");
    /// ```
    #[must_use]
    pub fn with_version(mut self, value: impl Into<String>) -> Self {
        self.version = value.into();
        self
    }

    /// The name of the plugin's format, such as `VST3` or `CLAP`.
    ///
    /// ```
    /// use syrp_plugin_list::PluginDescription;
    /// assert_eq!(PluginDescription::new("G", "LV2", "urn:g").format_name(), "LV2");
    /// ```
    #[must_use]
    pub fn format_name(&self) -> &str {
        &self.format_name
    }

    /// Sets the format name.
    ///
    /// ```
    /// use syrp_plugin_list::PluginDescription;
    /// let d = PluginDescription::new("G", "LV2", "urn:g").with_format_name("CLAP");
    /// assert_eq!(d.format_name(), "CLAP");
    /// ```
    #[must_use]
    pub fn with_format_name(mut self, value: impl Into<String>) -> Self {
        self.format_name = value.into();
        self
    }

    /// The plugin's file path, or for formats without files its identifier.
    ///
    /// ```
    /// use syrp_plugin_list::PluginDescription;
    /// assert_eq!(PluginDescription::new("G", "LV2", "urn:g").file_or_identifier(), "urn:g");
    /// ```
    #[must_use]
    pub fn file_or_identifier(&self) -> &str {
        &self.file_or_identifier
    }

    /// Sets the file or identifier.
    ///
    /// ```
    /// use syrp_plugin_list::PluginDescription;
    /// let d = PluginDescription::new("G", "LV2", "urn:g").with_file_or_identifier("urn:h");
    /// assert_eq!(d.file_or_identifier(), "urn:h");
    /// ```
    #[must_use]
    pub fn with_file_or_identifier(mut self, value: impl Into<String>) -> Self {
        self.file_or_identifier = value.into();
        self
    }

    /// When the plugin's file was last modified, as the scanner saw it. Zero until set.
    ///
    /// ```
    /// use syrp_plugin_list::PluginDescription;
    /// use syrp_sys::Time;
    /// let d = PluginDescription::new("G", "VST3", "g").with_last_file_modification_time(Time::from_millis(5));
    /// assert_eq!(d.last_file_modification_time().to_millis(), 5);
    /// ```
    #[must_use]
    pub fn last_file_modification_time(&self) -> Time {
        self.last_file_modification_time
    }

    /// Sets the file modification time.
    ///
    /// ```
    /// use syrp_plugin_list::PluginDescription;
    /// use syrp_sys::Time;
    /// let d = PluginDescription::new("G", "VST3", "g").with_last_file_modification_time(Time::from_millis(9));
    /// assert_eq!(d.last_file_modification_time(), Time::from_millis(9));
    /// ```
    #[must_use]
    pub fn with_last_file_modification_time(mut self, time: Time) -> Self {
        self.last_file_modification_time = time;
        self
    }

    /// When this description was last created or refreshed by a scan. Zero until set.
    ///
    /// ```
    /// use syrp_plugin_list::PluginDescription;
    /// use syrp_sys::Time;
    /// let d = PluginDescription::new("G", "VST3", "g").with_last_info_update_time(Time::from_millis(7));
    /// assert_eq!(d.last_info_update_time().to_millis(), 7);
    /// ```
    #[must_use]
    pub fn last_info_update_time(&self) -> Time {
        self.last_info_update_time
    }

    /// Sets the info update time.
    ///
    /// ```
    /// use syrp_plugin_list::PluginDescription;
    /// use syrp_sys::Time;
    /// let d = PluginDescription::new("G", "VST3", "g").with_last_info_update_time(Time::from_millis(3));
    /// assert_eq!(d.last_info_update_time(), Time::from_millis(3));
    /// ```
    #[must_use]
    pub fn with_last_info_update_time(mut self, time: Time) -> Self {
        self.last_info_update_time = time;
        self
    }

    /// An older unique id that the plugin once had, or zero. Lists saved with it still match.
    ///
    /// ```
    /// use syrp_plugin_list::PluginDescription;
    /// let d = PluginDescription::new("G", "VST3", "g").with_deprecated_uid(4);
    /// assert_eq!(d.deprecated_uid(), 4);
    /// ```
    #[must_use]
    pub fn deprecated_uid(&self) -> u32 {
        self.deprecated_uid
    }

    /// Sets the deprecated unique id.
    ///
    /// ```
    /// use syrp_plugin_list::PluginDescription;
    /// assert_eq!(PluginDescription::new("G", "VST3", "g").with_deprecated_uid(8).deprecated_uid(), 8);
    /// ```
    #[must_use]
    pub fn with_deprecated_uid(mut self, uid: u32) -> Self {
        self.deprecated_uid = uid;
        self
    }

    /// The plugin's unique id within its file and format.
    ///
    /// ```
    /// use syrp_plugin_list::PluginDescription;
    /// assert_eq!(PluginDescription::new("G", "VST3", "g").with_uid(9).uid(), 9);
    /// ```
    #[must_use]
    pub fn uid(&self) -> u32 {
        self.uid
    }

    /// Sets the unique id.
    ///
    /// ```
    /// use syrp_plugin_list::PluginDescription;
    /// assert_eq!(PluginDescription::new("G", "VST3", "g").with_uid(1).uid(), 1);
    /// ```
    #[must_use]
    pub fn with_uid(mut self, uid: u32) -> Self {
        self.uid = uid;
        self
    }

    /// Whether the plugin makes sound from notes instead of processing audio.
    ///
    /// ```
    /// use syrp_plugin_list::PluginDescription;
    /// assert!(PluginDescription::new("S", "VST3", "s").with_instrument(true).is_instrument());
    /// ```
    #[must_use]
    pub fn is_instrument(&self) -> bool {
        self.is_instrument
    }

    /// Sets the instrument flag.
    ///
    /// ```
    /// use syrp_plugin_list::PluginDescription;
    /// assert!(!PluginDescription::new("S", "VST3", "s").with_instrument(false).is_instrument());
    /// ```
    #[must_use]
    pub fn with_instrument(mut self, is_instrument: bool) -> Self {
        self.is_instrument = is_instrument;
        self
    }

    /// The number of audio input channels.
    ///
    /// ```
    /// use syrp_plugin_list::PluginDescription;
    /// assert_eq!(PluginDescription::new("G", "VST3", "g").with_channels(2, 1).num_input_channels(), 2);
    /// ```
    #[must_use]
    pub fn num_input_channels(&self) -> u32 {
        self.num_input_channels
    }

    /// The number of audio output channels.
    ///
    /// ```
    /// use syrp_plugin_list::PluginDescription;
    /// assert_eq!(PluginDescription::new("G", "VST3", "g").with_channels(2, 1).num_output_channels(), 1);
    /// ```
    #[must_use]
    pub fn num_output_channels(&self) -> u32 {
        self.num_output_channels
    }

    /// Sets the input and output channel counts.
    ///
    /// ```
    /// use syrp_plugin_list::PluginDescription;
    /// let d = PluginDescription::new("G", "VST3", "g").with_channels(0, 2);
    /// assert_eq!((d.num_input_channels(), d.num_output_channels()), (0, 2));
    /// ```
    #[must_use]
    pub fn with_channels(mut self, inputs: u32, outputs: u32) -> Self {
        self.num_input_channels = inputs;
        self.num_output_channels = outputs;
        self
    }

    /// Whether the plugin is one of several inside a shell plugin file that is scanned as a whole.
    ///
    /// ```
    /// use syrp_plugin_list::PluginDescription;
    /// assert!(PluginDescription::new("G", "VST3", "g").with_shared_container(true).has_shared_container());
    /// ```
    #[must_use]
    pub fn has_shared_container(&self) -> bool {
        self.has_shared_container
    }

    /// Sets the shell-plugin flag.
    ///
    /// ```
    /// use syrp_plugin_list::PluginDescription;
    /// assert!(!PluginDescription::new("G", "VST3", "g").with_shared_container(false).has_shared_container());
    /// ```
    #[must_use]
    pub fn with_shared_container(mut self, shared: bool) -> Self {
        self.has_shared_container = shared;
        self
    }

    /// Whether the plugin offers an ARA (Audio Random Access) extension.
    ///
    /// ```
    /// use syrp_plugin_list::PluginDescription;
    /// assert!(PluginDescription::new("G", "VST3", "g").with_ara_extension(true).has_ara_extension());
    /// ```
    #[must_use]
    pub fn has_ara_extension(&self) -> bool {
        self.has_ara_extension
    }

    /// Sets the ARA flag.
    ///
    /// ```
    /// use syrp_plugin_list::PluginDescription;
    /// assert!(!PluginDescription::new("G", "VST3", "g").with_ara_extension(false).has_ara_extension());
    /// ```
    #[must_use]
    pub fn with_ara_extension(mut self, ara: bool) -> Self {
        self.has_ara_extension = ara;
        self
    }

    /// A string that identifies this plugin again later. It is built as
    /// `format-name-filehash-uid` and is much cheaper to compare than the whole description.
    ///
    /// Syrp's choice: the name has every character other than a letter or digit replaced by `_`;
    /// the file hash is FNV-1a over the UTF-8 bytes of [`file_or_identifier`](Self::file_or_identifier)
    /// as written (paths are not normalised); the hash and the uid are 8 lowercase hex digits.
    ///
    /// ```
    /// use syrp_plugin_list::PluginDescription;
    /// let d = PluginDescription::new("My Gain", "VST3", "/p/gain.vst3").with_uid(0xabc);
    /// let id = d.identifier_string();
    /// assert!(id.starts_with("VST3-My_Gain-"));
    /// assert!(id.ends_with("-00000abc"));
    /// ```
    #[must_use]
    pub fn identifier_string(&self) -> String {
        let name: String = self
            .name
            .chars()
            .map(|c| if c.is_alphanumeric() { c } else { '_' })
            .collect();
        format!(
            "{}-{name}-{:08x}-{:08x}",
            self.format_name,
            fnv1a(&self.file_or_identifier),
            self.uid
        )
    }

    /// Whether `identifier` is this plugin's [`identifier_string`](Self::identifier_string).
    ///
    /// ```
    /// use syrp_plugin_list::PluginDescription;
    /// let d = PluginDescription::new("G", "VST3", "g.vst3");
    /// assert!(d.matches_identifier_string(&d.identifier_string()));
    /// assert!(!d.matches_identifier_string("VST3-G-00000000-00000000"));
    /// ```
    #[must_use]
    pub fn matches_identifier_string(&self, identifier: &str) -> bool {
        self.identifier_string() == identifier
    }

    /// Whether both descriptions are the same plugin: same format name, same file or identifier,
    /// and a matching unique id.
    ///
    /// Syrp's choice for "matching": the uids are equal, or one plugin's non-zero
    /// [`deprecated_uid`](Self::deprecated_uid) equals the other's uid or deprecated uid. This
    /// lets a rescanned plugin that changed its uid replace its old entry. Names, versions and
    /// times are not compared.
    ///
    /// ```
    /// use syrp_plugin_list::PluginDescription;
    /// let old = PluginDescription::new("G", "VST3", "g.vst3").with_uid(1);
    /// let new = PluginDescription::new("G 2", "VST3", "g.vst3").with_uid(2).with_deprecated_uid(1);
    /// assert!(new.is_duplicate_of(&old));
    /// assert!(!new.is_duplicate_of(&old.clone().with_uid(3)));
    /// ```
    #[must_use]
    pub fn is_duplicate_of(&self, other: &Self) -> bool {
        let uid_match = self.uid == other.uid
            || (self.deprecated_uid != 0
                && (self.deprecated_uid == other.uid
                    || self.deprecated_uid == other.deprecated_uid))
            || (other.deprecated_uid != 0 && other.deprecated_uid == self.uid);
        self.format_name == other.format_name
            && self.file_or_identifier == other.file_or_identifier
            && uid_match
    }

    /// Builds a description from a [`PluginDescriptor`] for one of its formats.
    ///
    /// The format name comes from [`format_name_of`](Self::format_name_of), the descriptor's id
    /// in that format is the file or identifier, and the uid is its FNV-1a hash (Syrp's choice).
    /// The name, vendor (manufacturer) and version (`major.minor.patch`) carry over. The
    /// category is the first category's name, and the plugin is an instrument when the
    /// descriptor lists the instrument category. Channel counts stay zero: a descriptor does not
    /// know them. Fails with [`PluginListError::NoIdForFormat`] when the descriptor has no id for `format`.
    ///
    /// ```
    /// use syrp_plugin_api::{PluginCategory, PluginDescriptor, PluginFormat};
    /// use syrp_plugin_list::PluginDescription;
    /// let d = PluginDescriptor::new("Synth", "Example", (1, 2, 0))
    ///     .with_id(PluginFormat::Clap, "com.example.synth")
    ///     .with_category(PluginCategory::Instrument);
    /// let pd = PluginDescription::from_descriptor(&d, PluginFormat::Clap)?;
    /// assert_eq!((pd.format_name(), pd.version(), pd.is_instrument()), ("CLAP", "1.2.0", true));
    /// assert!(PluginDescription::from_descriptor(&d, PluginFormat::Vst3).is_err());
    /// # Ok::<(), syrp_plugin_list::PluginListError>(())
    /// ```
    pub fn from_descriptor(
        descriptor: &PluginDescriptor,
        format: PluginFormat,
    ) -> Result<Self, PluginListError> {
        let format_name = Self::format_name_of(format);
        let id = descriptor
            .id(format)
            .ok_or(PluginListError::NoIdForFormat {
                format: format_name,
            })?;
        let (major, minor, patch) = descriptor.version();
        let category = descriptor
            .categories()
            .first()
            .map_or("", |c| category_name(*c));
        Ok(Self::new(descriptor.name(), format_name, id)
            .with_descriptive_name(descriptor.name())
            .with_manufacturer(descriptor.vendor())
            .with_version(format!("{major}.{minor}.{patch}"))
            .with_category(category)
            .with_uid(fnv1a(id))
            .with_instrument(
                descriptor
                    .categories()
                    .contains(&PluginCategory::Instrument),
            ))
    }

    /// The format name used in descriptions for a [`PluginFormat`]: `CLAP`, `VST3`,
    /// `AudioUnit`, `LV2` or `AAX` (`Unknown` for a format added later).
    ///
    /// ```
    /// use syrp_plugin_api::PluginFormat;
    /// use syrp_plugin_list::PluginDescription;
    /// assert_eq!(PluginDescription::format_name_of(PluginFormat::AudioUnit), "AudioUnit");
    /// ```
    #[must_use]
    pub fn format_name_of(format: PluginFormat) -> &'static str {
        match format {
            PluginFormat::Clap => "CLAP",
            PluginFormat::Vst3 => "VST3",
            PluginFormat::AudioUnit => "AudioUnit",
            PluginFormat::Lv2 => "LV2",
            PluginFormat::Aax => "AAX",
            _ => "Unknown",
        }
    }
}

fn category_name(category: PluginCategory) -> &'static str {
    match category {
        PluginCategory::Instrument => "Instrument",
        PluginCategory::Effect => "Effect",
        PluginCategory::MidiEffect => "MIDI Effect",
        PluginCategory::Analyzer => "Analyzer",
        PluginCategory::Delay => "Delay",
        PluginCategory::Reverb => "Reverb",
        PluginCategory::Dynamics => "Dynamics",
        PluginCategory::Filter => "Filter",
        PluginCategory::Distortion => "Distortion",
        PluginCategory::Modulation => "Modulation",
        PluginCategory::Utility => "Utility",
        _ => "Other",
    }
}
