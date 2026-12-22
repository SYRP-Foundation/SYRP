// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! Small values that message fields hold.

use crate::MidiCiError;

/// Who made a device and what it is, as in the MIDI 1.0 Device Inquiry reply. All bytes are
/// below `0x80`.
/// ```
/// use syrp_midi_ci::DeviceIdentity;
/// // 0x7D is the manufacturer id for tests and education.
/// let id = DeviceIdentity { manufacturer: [0x7D, 0, 0], ..DeviceIdentity::default() };
/// assert_eq!(id.model, [0, 0]);
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct DeviceIdentity {
    /// The manufacturer's SysEx id. A one-byte id is followed by two zeros.
    pub manufacturer: [u8; 3],
    /// The family, least significant byte first.
    pub family: [u8; 2],
    /// The model in the family, least significant byte first.
    pub model: [u8; 2],
    /// The software revision, in the manufacturer's own format.
    pub revision: [u8; 4],
}

/// What a device declares about itself in a discovery message and its reply.
/// ```
/// let info = syrp_midi_ci::DeviceInfo { max_sysex_size: 512, ..Default::default() };
/// assert_eq!(info.features.bits(), 0);
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct DeviceInfo {
    /// Who made it and what it is.
    pub identity: DeviceIdentity,
    /// The message categories it supports.
    pub features: DeviceFeatures,
    /// The largest SysEx message it can receive, in bytes.
    pub max_sysex_size: u32,
}

/// The categories of MIDI-CI messages a device supports, as the bitmap of a discovery message.
/// ```
/// use syrp_midi_ci::DeviceFeatures;
/// let features = DeviceFeatures::PROFILES | DeviceFeatures::PROPERTIES;
/// assert!(features.contains(DeviceFeatures::PROFILES));
/// assert!(!features.contains(DeviceFeatures::PROCESS_INQUIRY));
/// assert_eq!(features.bits(), 0x0C);
/// ```
#[doc(alias = "midi_ci::DeviceFeatures")]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct DeviceFeatures(pub(super) u8);

impl DeviceFeatures {
    /// Profile configuration.
    pub const PROFILES: Self = DeviceFeatures(1 << 2);
    /// Property exchange.
    pub const PROPERTIES: Self = DeviceFeatures(1 << 3);
    /// Process inquiry.
    pub const PROCESS_INQUIRY: Self = DeviceFeatures(1 << 4);

    /// Features from a bitmap, which must be below `0x80`. Reserved bits are kept.
    /// ```
    /// use syrp_midi_ci::DeviceFeatures;
    /// assert_eq!(DeviceFeatures::from_bits(0x04)?, DeviceFeatures::PROFILES);
    /// # Ok::<(), syrp_midi_ci::MidiCiError>(())
    /// ```
    pub fn from_bits(bits: u8) -> Result<Self, MidiCiError> {
        if bits >= 0x80 {
            return Err(MidiCiError::ValueOutOfRange);
        }
        Ok(DeviceFeatures(bits))
    }

    /// The bitmap.
    /// ```
    /// assert_eq!(syrp_midi_ci::DeviceFeatures::default().bits(), 0);
    /// ```
    #[must_use]
    pub const fn bits(self) -> u8 {
        self.0
    }

    /// Whether all of `features` are here.
    /// ```
    /// use syrp_midi_ci::DeviceFeatures;
    /// assert!(!DeviceFeatures::default().contains(DeviceFeatures::PROPERTIES));
    /// ```
    #[must_use]
    pub const fn contains(self, features: Self) -> bool {
        self.0 & features.0 == features.0
    }
}

impl std::ops::BitOr for DeviceFeatures {
    type Output = Self;

    fn bitor(self, other: Self) -> Self {
        DeviceFeatures(self.0 | other.0)
    }
}

/// The five bytes that name a profile, each below `0x80`. A profile of the MIDI Association
/// is `0x7E`, bank, number, version, level. Others start with the manufacturer's SysEx id.
/// ```
/// let profile = syrp_midi_ci::Profile([0x7E, 0x00, 0x01, 0x01, 0x00]);
/// assert_eq!(profile.0[0], 0x7E);
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Default)]
pub struct Profile(pub [u8; 5]);

/// The number, 0 to 127, that ties the messages of one property request together.
/// ```
/// use syrp_midi_ci::RequestId;
/// assert_eq!(RequestId::new(127)?.get(), 127);
/// assert!(RequestId::new(128).is_err());
/// # Ok::<(), syrp_midi_ci::MidiCiError>(())
/// ```
#[doc(alias = "midi_ci::RequestID")]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Default)]
pub struct RequestId(u8);

impl RequestId {
    /// A request id, which must be below 128.
    /// ```
    /// assert_eq!(syrp_midi_ci::RequestId::new(0)?, syrp_midi_ci::RequestId::default());
    /// # Ok::<(), syrp_midi_ci::MidiCiError>(())
    /// ```
    pub fn new(id: u8) -> Result<Self, MidiCiError> {
        if id >= 0x80 {
            return Err(MidiCiError::ValueOutOfRange);
        }
        Ok(RequestId(id))
    }

    /// The number.
    /// ```
    /// assert_eq!(syrp_midi_ci::RequestId::default().get(), 0);
    /// ```
    #[must_use]
    pub const fn get(self) -> u8 {
        self.0
    }
}
