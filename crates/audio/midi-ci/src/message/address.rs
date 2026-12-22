// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! Who a message is from and for: [`Muid`], [`ChannelInGroup`], [`ChannelAddress`], [`Header`].

use std::fmt;

use syrp_maths::Random;

use crate::MidiCiError;

/// A MIDI Unique Identifier: the 28-bit random number that names a MIDI-CI device (or one
/// function block of it) while it is running.
/// ```
/// use syrp_midi_ci::Muid;
/// assert_eq!(Muid::new(0x0FFF_FFFF)?, Muid::BROADCAST);
/// assert!(Muid::new(0x1000_0000).is_err());
/// # Ok::<(), syrp_midi_ci::MidiCiError>(())
/// ```
#[doc(alias = "midi_ci::MUID")]
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Muid(u32);

impl Muid {
    /// Addresses every device on the connection.
    pub const BROADCAST: Muid = Muid(0x0FFF_FFFF);
    /// The values from here up are reserved or the broadcast address.
    const FIRST_RESERVED: u32 = 0x0FFF_FF00;

    /// A MUID with a given value, which must be below 2^28. Reserved values are accepted
    /// here, because another device may send one.
    /// ```
    /// assert_eq!(syrp_midi_ci::Muid::new(5)?.get(), 5);
    /// # Ok::<(), syrp_midi_ci::MidiCiError>(())
    /// ```
    pub fn new(value: u32) -> Result<Self, MidiCiError> {
        if value > Self::BROADCAST.0 {
            return Err(MidiCiError::ValueOutOfRange);
        }
        Ok(Muid(value))
    }

    /// A random MUID that is neither reserved nor the broadcast address. Seed `random` from
    /// entropy, or devices that start together may choose the same MUID.
    /// ```
    /// use syrp_maths::Random;
    /// let muid = syrp_midi_ci::Muid::generate(&mut Random::with_entropy());
    /// assert!(muid.get() < 0x0FFF_FF00);
    /// ```
    #[must_use]
    pub fn generate(random: &mut Random) -> Self {
        loop {
            let value = (random.next_u64() >> 36) as u32;
            if value < Self::FIRST_RESERVED {
                return Muid(value);
            }
        }
    }

    /// The value, below 2^28.
    /// ```
    /// assert_eq!(syrp_midi_ci::Muid::BROADCAST.get(), 0x0FFF_FFFF);
    /// ```
    #[must_use]
    pub const fn get(self) -> u32 {
        self.0
    }
}

impl fmt::Debug for Muid {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Muid({:#09x})", self.0)
    }
}

/// The part of a group that a message is about: one channel, the whole group, or the whole
/// function block that the group belongs to. It is the device id byte of the message.
/// ```
/// use syrp_midi_ci::ChannelInGroup;
/// assert_eq!(ChannelInGroup::channel(16)?.device_id(), 0x0F);
/// assert_eq!(ChannelInGroup::WHOLE_BLOCK.device_id(), 0x7F);
/// # Ok::<(), syrp_midi_ci::MidiCiError>(())
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ChannelInGroup(u8);

impl ChannelInGroup {
    /// All 16 channels of the group.
    pub const WHOLE_GROUP: Self = ChannelInGroup(0x7E);
    /// Every group of the function block. On a MIDI 1.0 connection, the whole device.
    pub const WHOLE_BLOCK: Self = ChannelInGroup(0x7F);

    /// One channel, 1 to 16.
    /// ```
    /// assert!(syrp_midi_ci::ChannelInGroup::channel(0).is_err());
    /// ```
    pub fn channel(number: u8) -> Result<Self, MidiCiError> {
        match number {
            1..=16 => Ok(ChannelInGroup(number - 1)),
            _ => Err(MidiCiError::ValueOutOfRange),
        }
    }

    /// Reads a device id byte: `0x00` to `0x0F`, `0x7E` or `0x7F`. The others are reserved.
    /// ```
    /// use syrp_midi_ci::ChannelInGroup;
    /// assert_eq!(ChannelInGroup::from_device_id(0x7E)?, ChannelInGroup::WHOLE_GROUP);
    /// assert!(ChannelInGroup::from_device_id(0x10).is_err());
    /// # Ok::<(), syrp_midi_ci::MidiCiError>(())
    /// ```
    pub fn from_device_id(id: u8) -> Result<Self, MidiCiError> {
        match id {
            0x00..=0x0F | 0x7E | 0x7F => Ok(ChannelInGroup(id)),
            _ => Err(MidiCiError::ValueOutOfRange),
        }
    }

    /// The device id byte.
    /// ```
    /// assert_eq!(syrp_midi_ci::ChannelInGroup::WHOLE_GROUP.device_id(), 0x7E);
    /// ```
    #[must_use]
    pub const fn device_id(self) -> u8 {
        self.0
    }

    /// The channel, 1 to 16, unless this is a whole group or block.
    /// ```
    /// use syrp_midi_ci::ChannelInGroup;
    /// assert_eq!(ChannelInGroup::channel(3)?.channel_number(), Some(3));
    /// assert_eq!(ChannelInGroup::WHOLE_GROUP.channel_number(), None);
    /// # Ok::<(), syrp_midi_ci::MidiCiError>(())
    /// ```
    #[must_use]
    pub fn channel_number(self) -> Option<u8> {
        (self.0 < 16).then_some(self.0 + 1)
    }
}

/// A [`ChannelInGroup`] together with its UMP group, 0 to 15. The group is not part of the
/// message: it comes from the packets that carry it, and is 0 on a MIDI 1.0 connection.
/// ```
/// use syrp_midi_ci::{ChannelAddress, ChannelInGroup};
/// let address = ChannelAddress::new(3, ChannelInGroup::channel(1)?)?;
/// assert_eq!((address.group(), address.channel().device_id()), (3, 0));
/// # Ok::<(), syrp_midi_ci::MidiCiError>(())
/// ```
#[doc(alias = "midi_ci::ChannelAddress")]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ChannelAddress {
    group: u8,
    channel: ChannelInGroup,
}

impl ChannelAddress {
    /// The whole function block. Its group is 0, and has no meaning.
    pub const BLOCK: Self = ChannelAddress {
        group: 0,
        channel: ChannelInGroup::WHOLE_BLOCK,
    };

    /// An address in `group`, which must be below 16.
    /// ```
    /// use syrp_midi_ci::{ChannelAddress, ChannelInGroup};
    /// assert!(ChannelAddress::new(16, ChannelInGroup::WHOLE_BLOCK).is_err());
    /// ```
    pub fn new(group: u8, channel: ChannelInGroup) -> Result<Self, MidiCiError> {
        if group >= 16 {
            return Err(MidiCiError::ValueOutOfRange);
        }
        Ok(ChannelAddress { group, channel })
    }

    /// The UMP group, 0 to 15.
    /// ```
    /// use syrp_midi_ci::{ChannelAddress, ChannelInGroup};
    /// assert_eq!(ChannelAddress::new(2, ChannelInGroup::WHOLE_BLOCK)?.group(), 2);
    /// # Ok::<(), syrp_midi_ci::MidiCiError>(())
    /// ```
    #[must_use]
    pub const fn group(self) -> u8 {
        self.group
    }

    /// The part of the group.
    /// ```
    /// use syrp_midi_ci::{ChannelAddress, ChannelInGroup};
    /// let address = ChannelAddress::new(2, ChannelInGroup::WHOLE_GROUP)?;
    /// assert_eq!(address.channel(), ChannelInGroup::WHOLE_GROUP);
    /// # Ok::<(), syrp_midi_ci::MidiCiError>(())
    /// ```
    #[must_use]
    pub const fn channel(self) -> ChannelInGroup {
        self.channel
    }
}

/// The fields that every MIDI-CI message starts with.
/// ```
/// use syrp_midi_ci::{ChannelInGroup, Header, Muid};
/// let header = Header::new(ChannelInGroup::WHOLE_BLOCK, Muid::new(7)?, Muid::BROADCAST);
/// assert_eq!(header.version, Header::VERSION);
/// # Ok::<(), syrp_midi_ci::MidiCiError>(())
/// ```
#[doc(alias = "Message::Header")]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Header {
    /// What the message is about: the destination in an inquiry, the source in a reply.
    pub address: ChannelInGroup,
    /// The message format version, 1 to 15.
    pub version: u8,
    /// The sender.
    pub source: Muid,
    /// The receiver, or [`Muid::BROADCAST`].
    pub destination: Muid,
}

impl Header {
    /// The message format version of MIDI-CI 1.2, which this crate sends.
    pub const VERSION: u8 = 2;

    /// A header with [`VERSION`](Self::VERSION).
    /// ```
    /// use syrp_midi_ci::{ChannelInGroup, Header, Muid};
    /// let (a, b) = (Muid::new(1)?, Muid::new(2)?);
    /// assert_eq!(Header::new(ChannelInGroup::WHOLE_BLOCK, a, b).destination, b);
    /// # Ok::<(), syrp_midi_ci::MidiCiError>(())
    /// ```
    #[must_use]
    pub const fn new(address: ChannelInGroup, source: Muid, destination: Muid) -> Self {
        Header {
            address,
            version: Self::VERSION,
            source,
            destination,
        }
    }
}
