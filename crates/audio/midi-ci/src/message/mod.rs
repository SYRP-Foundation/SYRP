// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! The MIDI-CI messages: [`Message`], its [`Header`] and the types of their fields.
//!
//! The types are plain data with public fields, one field per field of the specification.
//! [`Message::write`] checks that every value fits.

mod address;
mod codec;
mod fields;

pub use address::{ChannelAddress, ChannelInGroup, Header, Muid};
pub(crate) use codec::split;
pub use fields::{DeviceFeatures, DeviceIdentity, DeviceInfo, Profile};

/// A message with its header, as [`Message::parse`] returns it.
/// ```
/// use syrp_midi_ci::{ChannelInGroup, Header, Message, Muid, Parsed};
/// let header = Header::new(ChannelInGroup::WHOLE_GROUP, Muid::new(1)?, Muid::new(2)?);
/// let sent = Parsed { header, message: Message::ProfileInquiry };
/// let mut bytes = Vec::new();
/// sent.message.write(&sent.header, &mut bytes)?;
/// assert_eq!(Message::parse(&bytes)?, sent);
/// # Ok::<(), syrp_midi_ci::MidiCiError>(())
/// ```
#[doc(alias = "Message::Parsed")]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Parsed {
    /// The header.
    pub header: Header,
    /// The message.
    pub message: Message,
}

/// The management and profile configuration messages of MIDI-CI 1.2 (M2-101-UM, message
/// format version 2). Property exchange and process inquiry are still generic.
///
/// The Protocol Negotiation messages of version 1.1, deprecated in 1.2, and any message this
/// crate does not know are [`Message::Generic`].
/// ```
/// use syrp_midi_ci::{Header, Message};
/// let bytes = [0x7E, 0x7F, 0x0D, 0x7E, 2, 1, 0, 0, 0, 0x7F, 0x7F, 0x7F, 0x7F, 9, 0, 0, 0];
/// let Message::InvalidateMuid { target } = Message::parse(&bytes)?.message else { panic!() };
/// assert_eq!(target.get(), 9);
/// # Ok::<(), syrp_midi_ci::MidiCiError>(())
/// ```
#[doc(alias = "midi_ci::Message")]
#[doc(alias = "midi_ci::Parser")]
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum Message {
    /// Asks every device to introduce itself (sub-id `0x70`).
    Discovery {
        /// Who is asking, and what it supports.
        info: DeviceInfo,
        /// Which of the sender's outputs this is, 0 if it has one. New in version 2.
        output_path_id: u8,
    },
    /// Answers [`Message::Discovery`] (`0x71`).
    DiscoveryReply {
        /// Who is answering, and what it supports.
        info: DeviceInfo,
        /// The `output_path_id` of the inquiry. New in version 2.
        output_path_id: u8,
        /// The sender's function block, `0x7F` if it has none. New in version 2.
        function_block: u8,
    },
    /// Asks for information about the UMP endpoint (`0x72`).
    EndpointInquiry {
        /// What to return: 0 is the product instance id, the others are reserved.
        status: u8,
    },
    /// Answers [`Message::EndpointInquiry`] (`0x73`).
    EndpointReply {
        /// The `status` of the inquiry.
        status: u8,
        /// The information, 7-bit.
        data: Vec<u8>,
    },
    /// Declares that a MUID is no longer valid (`0x7E`).
    InvalidateMuid {
        /// The MUID to forget.
        target: Muid,
    },
    /// Reports success or progress (`0x7D`).
    #[doc(alias = "ACK")]
    Ack(Acknowledgement),
    /// Reports a failure (`0x7F`). All its fields are new in version 2.
    #[doc(alias = "NAK")]
    Nak(Acknowledgement),

    /// Asks for the profiles at an address (`0x20`).
    ProfileInquiry,
    /// Answers [`Message::ProfileInquiry`] (`0x21`).
    ProfileInquiryReply {
        /// The supported profiles that are on.
        enabled: Vec<Profile>,
        /// The supported profiles that are off.
        disabled: Vec<Profile>,
    },
    /// Asks to turn a profile on (`0x22`).
    ProfileOn {
        /// The profile.
        profile: Profile,
        /// How many channels to use; 0 for a whole group or block. New in version 2.
        channels: u16,
    },
    /// Asks to turn a profile off (`0x23`).
    ProfileOff {
        /// The profile.
        profile: Profile,
    },
    /// Reports that a profile is on (`0x24`).
    ProfileEnabled {
        /// The profile.
        profile: Profile,
        /// How many channels it uses; 0 for a whole group or block. New in version 2.
        channels: u16,
    },
    /// Reports that a profile is off (`0x25`).
    ProfileDisabled {
        /// The profile.
        profile: Profile,
        /// How many channels it used; 0 for a whole group or block. New in version 2.
        channels: u16,
    },
    /// Reports that a profile is now supported (`0x26`).
    ProfileAdded {
        /// The profile.
        profile: Profile,
    },
    /// Reports that a profile is no longer supported (`0x27`).
    ProfileRemoved {
        /// The profile.
        profile: Profile,
    },
    /// Asks for details of a profile (`0x28`).
    ProfileDetailsInquiry {
        /// The profile.
        profile: Profile,
        /// Which details: below `0x40` common to all profiles, else defined by the profile.
        target: u8,
    },
    /// Answers [`Message::ProfileDetailsInquiry`] (`0x29`).
    ProfileDetailsReply {
        /// The profile.
        profile: Profile,
        /// The `target` of the inquiry.
        target: u8,
        /// The details, 7-bit.
        data: Vec<u8>,
    },
    /// Data whose meaning the profile defines (`0x2F`).
    ProfileSpecificData {
        /// The profile.
        profile: Profile,
        /// The data, 7-bit.
        data: Vec<u8>,
    },

    /// A message this crate does not know. Writing one with the sub-id of a known message
    /// and parsing it again gives that message.
    #[doc(alias = "Message::Generic")]
    Generic {
        /// The sub-id that names the message.
        sub_id: u8,
        /// Everything after the header, 7-bit.
        body: Vec<u8>,
    },
}

/// The fields that ACK and NAK messages share.
/// ```
/// use syrp_midi_ci::Acknowledgement;
/// let nak = Acknowledgement::new(0x34, 0x43, 5);
/// assert_eq!((nak.original_sub_id, nak.status, nak.status_data), (0x34, 0x43, 5));
/// ```
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Acknowledgement {
    /// The sub-id of the message this is about.
    pub original_sub_id: u8,
    /// What happened.
    pub status: u8,
    /// More about `status`, such as a time to wait in units of 100 ms.
    pub status_data: u8,
    /// For profiles, the profile. For property exchange, the request id and the chunk number.
    pub details: [u8; 5],
    /// Text for people, 7-bit. [`encoding::text_from_7bit`](crate::encoding::text_from_7bit)
    /// reads it and [`encoding::text_to_7bit`](crate::encoding::text_to_7bit) makes it.
    pub text: Vec<u8>,
}

impl Acknowledgement {
    /// One without details or text.
    /// ```
    /// assert!(syrp_midi_ci::Acknowledgement::new(0x20, 0x01, 0).text.is_empty());
    /// ```
    #[must_use]
    pub fn new(original_sub_id: u8, status: u8, status_data: u8) -> Self {
        Acknowledgement {
            original_sub_id,
            status,
            status_data,
            ..Self::default()
        }
    }
}
