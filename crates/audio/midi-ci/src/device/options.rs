// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! [`DeviceOptions`]: what a [`Device`](super::Device) says about itself.

use crate::encoding::check_7bit;
use crate::{DeviceFeatures, DeviceIdentity, DeviceInfo, MidiCiError};

/// Every device must be able to receive a SysEx message of this size (M2-101-UM §5.5.3).
pub(super) const MIN_SYSEX_SIZE: u32 = 128;
/// The same for a device that supports profiles or property exchange, and the most that may
/// be sent to the broadcast address.
pub(super) const MIN_INITIATOR_SYSEX_SIZE: u32 = 512;
/// The function block of a device that has none.
const NO_FUNCTION_BLOCK: u8 = 0x7F;

/// The configuration of a [`Device`](super::Device), fixed for its lifetime.
/// [`Device::new`](super::Device::new) checks it.
///
/// Real identities come from the MIDI Association, which assigns manufacturer ids. `0x7D` is
/// free for tests.
/// ```
/// use syrp_midi_ci::{DeviceIdentity, DeviceOptions};
/// let options = DeviceOptions {
///     identity: DeviceIdentity { manufacturer: [0x7D, 0, 0], ..Default::default() },
///     product_instance_id: "serial 42".into(),
///     ..DeviceOptions::default()
/// };
/// assert_eq!(options.max_sysex_size, 4096);
/// ```
#[doc(alias = "midi_ci::DeviceOptions")]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceOptions {
    /// Who made the device and what it is.
    pub identity: DeviceIdentity,
    /// The message categories to support. Requests of the others are refused.
    pub features: DeviceFeatures,
    /// The largest SysEx message the device accepts, `0xF0` and `0xF7` included: at least
    /// 128, or 512 with profiles or property exchange. The default is 4096 (Syrp's choice).
    pub max_sysex_size: u32,
    /// The largest SysEx message the device sends, whatever the receiver could take. At least
    /// 512. The default is 4096 (Syrp's choice).
    pub max_send_size: u32,
    /// How many property requests of one device can be arriving at once, 1 to 127. The default
    /// is 8 (Syrp's choice).
    pub max_property_requests: u8,
    /// The largest property body to receive, in bytes, both as it is sent and decoded. The
    /// bodies of all requests that are arriving share this size too, so that other devices
    /// cannot use up the memory. The default is 16 MiB (Syrp's choice).
    pub max_property_size: usize,
    /// Names this unit, such as its serial number: up to 16 printable ASCII characters. It
    /// should stay the same after a restart. Empty means that there is none to report.
    pub product_instance_id: String,
    /// The UMP function block the device stands for (0 to 31), or `0x7F` for none.
    pub function_block: u8,
    /// The UMP group (0 to 15) for messages that do not answer another. It must belong to
    /// the function block.
    /// The device cannot check that.
    pub group: u8,
}

impl Default for DeviceOptions {
    fn default() -> Self {
        DeviceOptions {
            identity: DeviceIdentity::default(),
            features: DeviceFeatures::default(),
            max_sysex_size: 4096,
            max_send_size: 4096,
            max_property_requests: 8,
            max_property_size: 16 << 20,
            product_instance_id: String::new(),
            function_block: NO_FUNCTION_BLOCK,
            group: 0,
        }
    }
}

impl DeviceOptions {
    pub(super) fn info(&self) -> DeviceInfo {
        DeviceInfo {
            identity: self.identity,
            features: self.features,
            max_sysex_size: self.max_sysex_size,
        }
    }

    pub(super) fn check(&self) -> Result<(), MidiCiError> {
        let id = self.product_instance_id.as_bytes();
        let least = match self.features {
            f if f.contains(DeviceFeatures::PROFILES) => MIN_INITIATOR_SYSEX_SIZE,
            f if f.contains(DeviceFeatures::PROPERTIES) => MIN_INITIATOR_SYSEX_SIZE,
            _ => MIN_SYSEX_SIZE,
        };
        let good = (least..1 << 28).contains(&self.max_sysex_size)
            && self.max_send_size >= MIN_INITIATOR_SYSEX_SIZE
            && (1..=127).contains(&self.max_property_requests)
            && id.len() <= 16
            && id.iter().all(|byte| (32..=126).contains(byte))
            && matches!(self.function_block, 0..=31 | NO_FUNCTION_BLOCK)
            && self.group < 16;
        let identity = &self.identity;
        for bytes in [
            &identity.manufacturer[..],
            &identity.family,
            &identity.model,
        ] {
            check_7bit(bytes, MidiCiError::ValueOutOfRange)?;
        }
        check_7bit(&identity.revision, MidiCiError::ValueOutOfRange)?;
        if good {
            Ok(())
        } else {
            Err(MidiCiError::ValueOutOfRange)
        }
    }
}
