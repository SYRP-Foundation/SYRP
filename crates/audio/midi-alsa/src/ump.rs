// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! What a UMP endpoint says about itself.

use syrp_device_api::DeviceId;
use syrp_midi::{UmpMessageType, UmpPacket};

use crate::AlsaMidiError;

/// The MIDI protocol an endpoint speaks.
/// ```
/// use syrp_midi_alsa::{UmpEndpointDetails, UmpProtocol};
/// assert_eq!(UmpEndpointDetails::new().protocol(), UmpProtocol::Midi2);
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum UmpProtocol {
    /// MIDI 1.0 messages in Universal MIDI Packets.
    Midi1,
    /// MIDI 2.0 channel voice messages.
    Midi2,
}

/// Which way MIDI flows through a function block.
/// ```
/// use syrp_midi_alsa::{UmpDirection, UmpFunctionBlock};
/// assert_eq!(UmpFunctionBlock::new("Keys", 0, 1).direction(), UmpDirection::Bidirectional);
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum UmpDirection {
    /// Not reported.
    Unknown,
    /// Into the endpoint.
    Input,
    /// Out of the endpoint.
    Output,
    /// Both ways.
    Bidirectional,
}

/// One function of a UMP endpoint: a named range of its 16 groups.
/// ```
/// let keys = syrp_midi_alsa::UmpFunctionBlock::new("Keys", 0, 2);
/// assert_eq!((keys.name(), keys.first_group(), keys.group_count()), ("Keys", 0, 2));
/// ```
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct UmpFunctionBlock {
    name: String,
    direction: UmpDirection,
    first_group: u8,
    group_count: u8,
    active: bool,
}

impl UmpFunctionBlock {
    /// An active, bidirectional block over `group_count` groups from `first_group` (0 to 15).
    /// The range is checked when an endpoint is created with it.
    /// ```
    /// assert!(syrp_midi_alsa::UmpFunctionBlock::new("Keys", 0, 1).is_active());
    /// ```
    pub fn new(name: impl Into<String>, first_group: u8, group_count: u8) -> Self {
        UmpFunctionBlock {
            name: name.into(),
            direction: UmpDirection::Bidirectional,
            first_group,
            group_count,
            active: true,
        }
    }

    /// Returns the block with its direction replaced.
    /// ```
    /// use syrp_midi_alsa::{UmpDirection, UmpFunctionBlock};
    /// let block = UmpFunctionBlock::new("In", 0, 1).with_direction(UmpDirection::Input);
    /// assert_eq!(block.direction(), UmpDirection::Input);
    /// ```
    #[must_use]
    pub fn with_direction(self, direction: UmpDirection) -> Self {
        UmpFunctionBlock { direction, ..self }
    }

    /// Returns the block switched on or off.
    /// ```
    /// let block = syrp_midi_alsa::UmpFunctionBlock::new("In", 0, 1).with_active(false);
    /// assert!(!block.is_active());
    /// ```
    #[must_use]
    pub fn with_active(self, active: bool) -> Self {
        UmpFunctionBlock { active, ..self }
    }

    /// The block's name.
    /// ```
    /// assert_eq!(syrp_midi_alsa::UmpFunctionBlock::new("Keys", 0, 1).name(), "Keys");
    /// ```
    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Which way MIDI flows.
    /// ```
    /// # use syrp_midi_alsa::{UmpDirection, UmpFunctionBlock};
    /// assert_ne!(UmpFunctionBlock::new("Keys", 0, 1).direction(), UmpDirection::Unknown);
    /// ```
    #[must_use]
    pub fn direction(&self) -> UmpDirection {
        self.direction
    }

    /// The first group, 0 to 15.
    /// ```
    /// assert_eq!(syrp_midi_alsa::UmpFunctionBlock::new("Keys", 3, 1).first_group(), 3);
    /// ```
    #[must_use]
    pub fn first_group(&self) -> u8 {
        self.first_group
    }

    /// How many groups the block spans.
    /// ```
    /// assert_eq!(syrp_midi_alsa::UmpFunctionBlock::new("Keys", 3, 2).group_count(), 2);
    /// ```
    #[must_use]
    pub fn group_count(&self) -> u8 {
        self.group_count
    }

    /// Whether the block is in use.
    /// ```
    /// assert!(syrp_midi_alsa::UmpFunctionBlock::new("Keys", 0, 1).is_active());
    /// ```
    #[must_use]
    pub fn is_active(&self) -> bool {
        self.active
    }

    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    fn is_valid(&self) -> bool {
        let last = self.first_group.checked_add(self.group_count);
        self.name.len() < 128
            && !self.name.contains('\0')
            && self.group_count > 0
            && last.is_some_and(|last| last <= 16)
    }
}

/// The manufacturer and model of a MIDI 2.0 device, as in a MIDI device identity reply.
/// ```
/// use syrp_midi_alsa::UmpDeviceIdentity;
/// let id = UmpDeviceIdentity::new([0x7D, 0, 0], 1, 2, [0, 0, 0, 1]);
/// assert_eq!((id.manufacturer(), id.family(), id.model()), ([0x7D, 0, 0], 1, 2));
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct UmpDeviceIdentity {
    manufacturer: [u8; 3],
    family: u16,
    model: u16,
    revision: [u8; 4],
}

impl UmpDeviceIdentity {
    /// An identity. `manufacturer` is a SysEx id; `family` and `model` have 14 bits.
    /// ```
    /// let _id = syrp_midi_alsa::UmpDeviceIdentity::new([0x7D, 0, 0], 0, 0, [0; 4]);
    /// ```
    #[must_use]
    pub const fn new(manufacturer: [u8; 3], family: u16, model: u16, revision: [u8; 4]) -> Self {
        UmpDeviceIdentity {
            manufacturer,
            family,
            model,
            revision,
        }
    }

    /// The manufacturer's SysEx id.
    /// ```
    /// # use syrp_midi_alsa::UmpDeviceIdentity;
    /// assert_eq!(UmpDeviceIdentity::new([1, 2, 3], 0, 0, [0; 4]).manufacturer(), [1, 2, 3]);
    /// ```
    #[must_use]
    pub const fn manufacturer(self) -> [u8; 3] {
        self.manufacturer
    }

    /// The device family.
    /// ```
    /// # use syrp_midi_alsa::UmpDeviceIdentity;
    /// assert_eq!(UmpDeviceIdentity::new([0; 3], 5, 0, [0; 4]).family(), 5);
    /// ```
    #[must_use]
    pub const fn family(self) -> u16 {
        self.family
    }

    /// The model within the family.
    /// ```
    /// # use syrp_midi_alsa::UmpDeviceIdentity;
    /// assert_eq!(UmpDeviceIdentity::new([0; 3], 0, 6, [0; 4]).model(), 6);
    /// ```
    #[must_use]
    pub const fn model(self) -> u16 {
        self.model
    }

    /// The software revision.
    /// ```
    /// # use syrp_midi_alsa::UmpDeviceIdentity;
    /// assert_eq!(UmpDeviceIdentity::new([0; 3], 0, 0, [1; 4]).revision(), [1; 4]);
    /// ```
    #[must_use]
    pub const fn revision(self) -> [u8; 4] {
        self.revision
    }

    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    fn is_valid(self) -> bool {
        let bytes = self.manufacturer.iter().chain(&self.revision);
        bytes.copied().all(|b| b < 0x80) && self.family < 1 << 14 && self.model < 1 << 14
    }
}

/// A UMP endpoint's own description: what ALSA learned about a device, or what a virtual
/// endpoint should say about itself.
/// ```
/// use syrp_midi_alsa::{UmpEndpointDetails, UmpFunctionBlock, UmpProtocol};
/// let details = UmpEndpointDetails::new()
///     .with_protocol(UmpProtocol::Midi1)
///     .with_product_instance_id("SN-0001")
///     .with_function_block(UmpFunctionBlock::new("Keys", 0, 1));
/// assert_eq!(details.function_blocks().len(), 1);
/// ```
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct UmpEndpointDetails {
    protocol: UmpProtocol,
    identity: UmpDeviceIdentity,
    product_instance_id: String,
    static_blocks: bool,
    blocks: Vec<UmpFunctionBlock>,
}

impl Default for UmpEndpointDetails {
    fn default() -> Self {
        UmpEndpointDetails {
            protocol: UmpProtocol::Midi2,
            // 0x7D is the SysEx id reserved for non-commercial use.
            identity: UmpDeviceIdentity::new([0x7D, 0, 0], 0, 0, [0; 4]),
            product_instance_id: String::new(),
            static_blocks: false,
            blocks: Vec::new(),
        }
    }
}

impl UmpEndpointDetails {
    /// A MIDI 2.0 endpoint with the non-commercial manufacturer id and no function blocks.
    /// ```
    /// assert!(syrp_midi_alsa::UmpEndpointDetails::new().function_blocks().is_empty());
    /// ```
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Returns the details with the protocol replaced.
    /// ```
    /// # use syrp_midi_alsa::{UmpEndpointDetails, UmpProtocol};
    /// let _details = UmpEndpointDetails::new().with_protocol(UmpProtocol::Midi1);
    /// ```
    #[must_use]
    pub fn with_protocol(self, protocol: UmpProtocol) -> Self {
        UmpEndpointDetails { protocol, ..self }
    }

    /// Returns the details with the device identity replaced.
    /// ```
    /// # use syrp_midi_alsa::{UmpDeviceIdentity, UmpEndpointDetails};
    /// let id = UmpDeviceIdentity::new([0x7D, 0, 0], 1, 2, [0; 4]);
    /// assert_eq!(UmpEndpointDetails::new().with_identity(id).identity(), id);
    /// ```
    #[must_use]
    pub fn with_identity(self, identity: UmpDeviceIdentity) -> Self {
        UmpEndpointDetails { identity, ..self }
    }

    /// Returns the details with the product instance id (a serial number, say) replaced: up to
    /// 42 printable ASCII characters.
    /// ```
    /// # use syrp_midi_alsa::UmpEndpointDetails;
    /// let details = UmpEndpointDetails::new().with_product_instance_id("7");
    /// assert_eq!(details.product_instance_id(), "7");
    /// ```
    #[must_use]
    pub fn with_product_instance_id(self, id: impl Into<String>) -> Self {
        UmpEndpointDetails {
            product_instance_id: id.into(),
            ..self
        }
    }

    /// Returns the details with one more function block.
    /// ```
    /// # use syrp_midi_alsa::{UmpEndpointDetails, UmpFunctionBlock};
    /// let _details = UmpEndpointDetails::new().with_function_block(UmpFunctionBlock::new("A", 0, 1));
    /// ```
    #[must_use]
    pub fn with_function_block(mut self, block: UmpFunctionBlock) -> Self {
        self.blocks.push(block);
        self
    }

    /// Returns the details with a promise, or none, that the function blocks never change.
    /// ```
    /// # use syrp_midi_alsa::UmpEndpointDetails;
    /// assert!(UmpEndpointDetails::new().with_static_blocks(true).has_static_blocks());
    /// ```
    #[must_use]
    pub fn with_static_blocks(self, static_blocks: bool) -> Self {
        UmpEndpointDetails {
            static_blocks,
            ..self
        }
    }

    /// The protocol in use.
    /// ```
    /// # use syrp_midi_alsa::{UmpEndpointDetails, UmpProtocol};
    /// assert_eq!(UmpEndpointDetails::new().protocol(), UmpProtocol::Midi2);
    /// ```
    #[must_use]
    pub fn protocol(&self) -> UmpProtocol {
        self.protocol
    }

    /// The device identity.
    /// ```
    /// # use syrp_midi_alsa::UmpEndpointDetails;
    /// assert_eq!(UmpEndpointDetails::new().identity().family(), 0);
    /// ```
    #[must_use]
    pub fn identity(&self) -> UmpDeviceIdentity {
        self.identity
    }

    /// The product instance id; may be empty.
    /// ```
    /// # use syrp_midi_alsa::UmpEndpointDetails;
    /// assert_eq!(UmpEndpointDetails::new().product_instance_id(), "");
    /// ```
    #[must_use]
    pub fn product_instance_id(&self) -> &str {
        &self.product_instance_id
    }

    /// The function blocks.
    /// ```
    /// # use syrp_midi_alsa::UmpEndpointDetails;
    /// assert_eq!(UmpEndpointDetails::new().function_blocks(), []);
    /// ```
    #[must_use]
    pub fn function_blocks(&self) -> &[UmpFunctionBlock] {
        &self.blocks
    }

    /// Whether the function blocks never change.
    /// ```
    /// # use syrp_midi_alsa::UmpEndpointDetails;
    /// assert!(!UmpEndpointDetails::new().has_static_blocks());
    /// ```
    #[must_use]
    pub fn has_static_blocks(&self) -> bool {
        self.static_blocks
    }

    /// Checks the limits of the UMP specification and of ALSA's fields.
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    pub(crate) fn validate(&self, name: &str) -> Result<(), AlsaMidiError> {
        let id = &self.product_instance_id;
        let ok = (1..=98).contains(&name.len())
            && !name.contains('\0')
            && id.len() <= 42
            && id.bytes().all(|b| (32..=126).contains(&b))
            && self.identity.is_valid()
            && self.blocks.len() <= 32
            && self.blocks.iter().all(UmpFunctionBlock::is_valid)
            && !(self.static_blocks && self.blocks.iter().any(|b| !b.active));
        ok.then_some(()).ok_or(AlsaMidiError::InvalidUmpDetails)
    }
}

/// A UMP endpoint: a MIDI 2.0 device of the kernel, or a virtual one of this program.
/// ```
/// use syrp_midi_alsa::UmpEndpointInfo;
/// fn blocks(endpoint: &UmpEndpointInfo) -> usize {
///     endpoint.details().map_or(0, |d| d.function_blocks().len())
/// }
/// ```
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct UmpEndpointInfo {
    pub(crate) id: DeviceId,
    pub(crate) name: String,
    pub(crate) protocol: UmpProtocol,
    pub(crate) details: Option<UmpEndpointDetails>,
}

impl UmpEndpointInfo {
    /// The id to open the endpoint with.
    /// ```
    /// # fn f(endpoint: &syrp_midi_alsa::UmpEndpointInfo) {
    /// println!("{}", endpoint.id());
    /// # }
    /// ```
    #[must_use]
    pub fn id(&self) -> &DeviceId {
        &self.id
    }

    /// The name to show to users.
    /// ```
    /// # fn f(endpoint: &syrp_midi_alsa::UmpEndpointInfo) {
    /// println!("{}", endpoint.name());
    /// # }
    /// ```
    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The protocol of the packets it sends and receives.
    /// ```
    /// # fn f(endpoint: &syrp_midi_alsa::UmpEndpointInfo) {
    /// println!("{:?}", endpoint.protocol());
    /// # }
    /// ```
    #[must_use]
    pub fn protocol(&self) -> UmpProtocol {
        self.protocol
    }

    /// The endpoint's description of itself, with its function blocks. `None` if ALSA has none.
    /// ```
    /// # fn f(endpoint: &syrp_midi_alsa::UmpEndpointInfo) {
    /// println!("{:?}", endpoint.details().map(|d| d.function_blocks()));
    /// # }
    /// ```
    #[must_use]
    pub fn details(&self) -> Option<&UmpEndpointDetails> {
        self.details.as_ref()
    }
}

/// Cuts a stream of UMP words, in any pieces, into packets.
#[derive(Debug, Default)]
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(crate) struct PacketReader {
    /// The start of a packet whose end has not come yet.
    words: [u32; 4],
    len: usize,
}

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
impl PacketReader {
    /// Calls `emit` with each complete packet. A packet that its message type does not allow is
    /// skipped; the rest is read, and the first such error returned.
    pub(crate) fn feed(
        &mut self,
        words: &[u32],
        mut emit: impl FnMut(&UmpPacket),
    ) -> Result<(), AlsaMidiError> {
        let mut result = Ok(());
        for word in words {
            self.words[self.len] = *word;
            self.len += 1;
            let message_type = UmpMessageType::from_nibble((self.words[0] >> 28) as u8);
            if self.len == message_type.word_count() {
                match UmpPacket::read(&self.words[..self.len]) {
                    Ok((packet, _)) => emit(&packet),
                    Err(_) => result = result.and(Err(AlsaMidiError::MalformedUmp)),
                }
                self.len = 0;
            }
        }
        result
    }
}
