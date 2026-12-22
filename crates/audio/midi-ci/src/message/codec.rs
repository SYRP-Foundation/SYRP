// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! [`Message::parse`] and [`Message::write`].

use super::{
    Acknowledgement, ChannelInGroup, DeviceFeatures, DeviceIdentity, DeviceInfo, Header, Message,
    MessageReport, Muid, Parsed, Profile, PropertyCapabilities, PropertyChunk, RequestId,
};
use crate::MidiCiError;
use crate::encoding::{check_7bit, pack_u14, pack_u28, unpack_u14, unpack_u28};

const UNIVERSAL_NON_REALTIME: u8 = 0x7E;
const MIDI_CI: u8 = 0x0D;
/// The versions this crate can read are those without a reserved major-version bit.
const MAX_VERSION: u8 = 0x0F;

/// Splits a payload into its header, sub-id and body. The version is not checked, so that a
/// message with an unsupported one can still be answered.
pub(crate) fn split(bytes: &[u8]) -> Result<(Header, u8, &[u8]), MidiCiError> {
    let payload = match bytes {
        [0xF0, inner @ .., 0xF7] => inner,
        _ => bytes,
    };
    let [UNIVERSAL_NON_REALTIME, _, MIDI_CI, ..] = payload.strip_prefix(&[0xF0]).unwrap_or(payload)
    else {
        return Err(MidiCiError::NotMidiCi);
    };
    check_7bit(payload, MidiCiError::Malformed)?;
    let mut reader = Reader(payload);
    let [_, device_id, _, sub_id, version] = reader.array()?;
    let header = Header {
        address: ChannelInGroup::from_device_id(device_id).map_err(|_| MidiCiError::Malformed)?,
        version,
        source: reader.muid()?,
        destination: reader.muid()?,
    };
    Ok((header, sub_id, reader.0))
}

impl Message {
    /// Reads one SysEx payload, with or without its `0xF0` and `0xF7`.
    ///
    /// A message of format version 1 gets the default (0, or `0x7F` for the function block)
    /// for each field that version 2 added. Bytes after the last known field are ignored, as
    /// later versions may add fields there. [`MidiCiError::UnsupportedVersion`] is for
    /// version 0 (Syrp's choice, as the specification only forbids sending it) and for a
    /// later major version.
    /// ```
    /// use syrp_midi_ci::{Message, MidiCiError};
    /// let mut bytes = vec![0xF0, 0x7E, 0x7F, 0x0D, 0x20, 2, 1, 0, 0, 0, 2, 0, 0, 0, 0xF7];
    /// assert_eq!(Message::parse(&bytes)?.message, Message::ProfileInquiry);
    /// bytes.truncate(9);
    /// assert_eq!(Message::parse(&bytes), Err(MidiCiError::Malformed));
    /// # Ok::<(), MidiCiError>(())
    /// ```
    pub fn parse(bytes: &[u8]) -> Result<Parsed, MidiCiError> {
        let (header, sub_id, body) = split(bytes)?;
        if !(1..=MAX_VERSION).contains(&header.version) {
            return Err(MidiCiError::UnsupportedVersion);
        }
        let message = read_body(sub_id, header.version >= 2, &mut Reader(body))?;
        Ok(Parsed { header, message })
    }

    /// The sub-id byte that names this message.
    /// ```
    /// assert_eq!(syrp_midi_ci::Message::ProfileInquiry.sub_id(), 0x20);
    /// ```
    #[must_use]
    pub fn sub_id(&self) -> u8 {
        match self {
            Message::ProfileInquiry => 0x20,
            Message::ProfileInquiryReply { .. } => 0x21,
            Message::ProfileOn { .. } => 0x22,
            Message::ProfileOff { .. } => 0x23,
            Message::ProfileEnabled { .. } => 0x24,
            Message::ProfileDisabled { .. } => 0x25,
            Message::ProfileAdded { .. } => 0x26,
            Message::ProfileRemoved { .. } => 0x27,
            Message::ProfileDetailsInquiry { .. } => 0x28,
            Message::ProfileDetailsReply { .. } => 0x29,
            Message::ProfileSpecificData { .. } => 0x2F,
            Message::PropertyCapabilities { .. } => 0x30,
            Message::PropertyCapabilitiesReply { .. } => 0x31,
            Message::PropertyGet(_) => 0x34,
            Message::PropertyGetReply(_) => 0x35,
            Message::PropertySet(_) => 0x36,
            Message::PropertySetReply(_) => 0x37,
            Message::PropertySubscribe(_) => 0x38,
            Message::PropertySubscribeReply(_) => 0x39,
            Message::PropertyNotify(_) => 0x3F,
            Message::ProcessInquiry => 0x40,
            Message::ProcessInquiryReply { .. } => 0x41,
            Message::MessageReportInquiry { .. } => 0x42,
            Message::MessageReportReply { .. } => 0x43,
            Message::MessageReportEnd => 0x44,
            Message::Discovery { .. } => 0x70,
            Message::DiscoveryReply { .. } => 0x71,
            Message::EndpointInquiry { .. } => 0x72,
            Message::EndpointReply { .. } => 0x73,
            Message::Ack(_) => 0x7D,
            Message::InvalidateMuid { .. } => 0x7E,
            Message::Nak(_) => 0x7F,
            Message::Generic { sub_id, .. } => *sub_id,
        }
    }

    /// Adds this message to `out` as one SysEx payload, without `0xF0` and `0xF7`, as a
    /// UMP connection wants it. A MIDI 1.0 connection needs them added.
    ///
    /// For a `header` of version 1 the fields that version 2 added are left out. When a value
    /// does not fit its field, this fails with [`MidiCiError::ValueOutOfRange`] and leaves
    /// `out` as it was.
    /// ```
    /// use syrp_midi_ci::{ChannelInGroup, Header, Message, Muid};
    /// let header = Header::new(ChannelInGroup::WHOLE_BLOCK, Muid::new(1)?, Muid::new(2)?);
    /// let mut out = Vec::new();
    /// assert!(Message::EndpointInquiry { status: 0x80 }.write(&header, &mut out).is_err());
    /// assert!(out.is_empty());
    /// # Ok::<(), syrp_midi_ci::MidiCiError>(())
    /// ```
    pub fn write(&self, header: &Header, out: &mut Vec<u8>) -> Result<(), MidiCiError> {
        let start = out.len();
        let result = self.try_write(header, &mut Writer(out));
        if result.is_err() {
            out.truncate(start);
        }
        result
    }

    fn try_write(&self, header: &Header, w: &mut Writer<'_>) -> Result<(), MidiCiError> {
        if !(1..=MAX_VERSION).contains(&header.version) {
            return Err(MidiCiError::ValueOutOfRange);
        }
        let v2 = header.version >= 2;
        let device_id = header.address.device_id();
        w.bytes(&[UNIVERSAL_NON_REALTIME, device_id, MIDI_CI])?;
        w.bytes(&[self.sub_id(), header.version])?;
        w.u28(header.source.get())?;
        w.u28(header.destination.get())?;
        match self {
            Message::ProfileInquiry | Message::ProcessInquiry | Message::MessageReportEnd => Ok(()),
            Message::Discovery {
                info,
                output_path_id,
            } => {
                w.info(info)?;
                w.added(v2, &[*output_path_id])
            }
            Message::DiscoveryReply {
                info,
                output_path_id,
                function_block,
            } => {
                w.info(info)?;
                w.added(v2, &[*output_path_id, *function_block])
            }
            Message::EndpointInquiry { status } => w.bytes(&[*status]),
            Message::EndpointReply { status, data } => {
                w.bytes(&[*status])?;
                w.sized(data)
            }
            Message::InvalidateMuid { target } => w.u28(target.get()),
            Message::Nak(_) if !v2 => Ok(()),
            Message::Ack(ack) | Message::Nak(ack) => {
                w.bytes(&[ack.original_sub_id, ack.status, ack.status_data])?;
                w.bytes(&ack.details)?;
                w.sized(&ack.text)
            }
            Message::ProfileInquiryReply { enabled, disabled } => {
                for list in [enabled, disabled] {
                    w.len14(list.len())?;
                    for profile in list {
                        w.bytes(&profile.0)?;
                    }
                }
                Ok(())
            }
            Message::ProfileOn { profile, channels }
            | Message::ProfileEnabled { profile, channels }
            | Message::ProfileDisabled { profile, channels } => {
                w.bytes(&profile.0)?;
                w.added(v2, &pack_u14(*channels)?)
            }
            Message::ProfileOff { profile } => {
                w.bytes(&profile.0)?;
                w.added(v2, &[0, 0]) // reserved
            }
            Message::ProfileAdded { profile } | Message::ProfileRemoved { profile } => {
                w.bytes(&profile.0)
            }
            Message::ProfileDetailsInquiry { profile, target } => {
                w.bytes(&profile.0)?;
                w.bytes(&[*target])
            }
            Message::ProfileDetailsReply {
                profile,
                target,
                data,
            } => {
                w.bytes(&profile.0)?;
                w.bytes(&[*target])?;
                w.sized(data)
            }
            Message::ProfileSpecificData { profile, data } => {
                w.bytes(&profile.0)?;
                w.u28(u32::try_from(data.len()).map_err(|_| MidiCiError::ValueOutOfRange)?)?;
                w.bytes(data)
            }
            Message::PropertyCapabilities(limits) | Message::PropertyCapabilitiesReply(limits) => {
                w.bytes(&[limits.simultaneous_requests])?;
                w.added(v2, &[limits.major, limits.minor])
            }
            Message::PropertyGet(chunk)
            | Message::PropertyGetReply(chunk)
            | Message::PropertySet(chunk)
            | Message::PropertySetReply(chunk)
            | Message::PropertySubscribe(chunk)
            | Message::PropertySubscribeReply(chunk)
            | Message::PropertyNotify(chunk) => {
                w.bytes(&[chunk.request_id.get()])?;
                w.sized(&chunk.header)?;
                w.bytes(&pack_u14(chunk.total_chunks)?)?;
                w.bytes(&pack_u14(chunk.this_chunk)?)?;
                w.sized(&chunk.body)
            }
            Message::ProcessInquiryReply { features } => w.bytes(&[*features]),
            Message::MessageReportInquiry { control, report } => {
                w.bytes(&[*control])?;
                w.report(report)
            }
            Message::MessageReportReply { report } => w.report(report),
            Message::Generic { body, .. } => w.bytes(body),
        }
    }
}

/// Reads the fields after the header. `v2` says whether those of version 2 are present. Bytes
/// that are left over are ignored on purpose: a later version may add fields.
fn read_body(sub_id: u8, v2: bool, r: &mut Reader<'_>) -> Result<Message, MidiCiError> {
    Ok(match sub_id {
        0x20 => Message::ProfileInquiry,
        0x21 => Message::ProfileInquiryReply {
            enabled: r.profiles()?,
            disabled: r.profiles()?,
        },
        0x22 => Message::ProfileOn {
            profile: r.profile()?,
            channels: unpack_u14(r.added(v2, [0; 2])?)?,
        },
        0x23 => {
            let profile = r.profile()?;
            r.added(v2, [0; 2])?; // reserved
            Message::ProfileOff { profile }
        }
        0x24 => Message::ProfileEnabled {
            profile: r.profile()?,
            channels: unpack_u14(r.added(v2, [0; 2])?)?,
        },
        0x25 => Message::ProfileDisabled {
            profile: r.profile()?,
            channels: unpack_u14(r.added(v2, [0; 2])?)?,
        },
        0x26 => Message::ProfileAdded {
            profile: r.profile()?,
        },
        0x27 => Message::ProfileRemoved {
            profile: r.profile()?,
        },
        0x28 => Message::ProfileDetailsInquiry {
            profile: r.profile()?,
            target: r.byte()?,
        },
        0x29 => Message::ProfileDetailsReply {
            profile: r.profile()?,
            target: r.byte()?,
            data: r.sized()?,
        },
        0x2F => {
            let profile = r.profile()?;
            let len = unpack_u28(r.array()?)? as usize;
            let data = r.take(len)?.to_vec();
            Message::ProfileSpecificData { profile, data }
        }
        0x30 => Message::PropertyCapabilities(r.limits(v2)?),
        0x31 => Message::PropertyCapabilitiesReply(r.limits(v2)?),
        0x34 => Message::PropertyGet(r.chunk()?),
        0x35 => Message::PropertyGetReply(r.chunk()?),
        0x36 => Message::PropertySet(r.chunk()?),
        0x37 => Message::PropertySetReply(r.chunk()?),
        0x38 => Message::PropertySubscribe(r.chunk()?),
        0x39 => Message::PropertySubscribeReply(r.chunk()?),
        0x3F => Message::PropertyNotify(r.chunk()?),
        0x40 => Message::ProcessInquiry,
        0x41 => Message::ProcessInquiryReply {
            features: r.byte()?,
        },
        0x42 => Message::MessageReportInquiry {
            control: r.byte()?,
            report: r.report()?,
        },
        0x43 => Message::MessageReportReply {
            report: r.report()?,
        },
        0x44 => Message::MessageReportEnd,
        0x70 => Message::Discovery {
            info: r.info()?,
            output_path_id: r.added(v2, [0])?[0],
        },
        0x71 => Message::DiscoveryReply {
            info: r.info()?,
            output_path_id: r.added(v2, [0])?[0],
            function_block: r.added(v2, [0x7F])?[0],
        },
        0x72 => Message::EndpointInquiry { status: r.byte()? },
        0x73 => Message::EndpointReply {
            status: r.byte()?,
            data: r.sized()?,
        },
        0x7D => Message::Ack(r.acknowledgement()?),
        0x7E => Message::InvalidateMuid { target: r.muid()? },
        0x7F if v2 => Message::Nak(r.acknowledgement()?),
        0x7F => Message::Nak(Acknowledgement::default()),
        _ => Message::Generic {
            sub_id,
            body: r.0.to_vec(),
        },
    })
}

/// What is left of a payload whose bytes are all below `0x80`.
struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn take(&mut self, len: usize) -> Result<&'a [u8], MidiCiError> {
        let (head, tail) = self.0.split_at_checked(len).ok_or(MidiCiError::Malformed)?;
        self.0 = tail;
        Ok(head)
    }

    fn array<const N: usize>(&mut self) -> Result<[u8; N], MidiCiError> {
        let (head, tail) = self.0.split_first_chunk().ok_or(MidiCiError::Malformed)?;
        self.0 = tail;
        Ok(*head)
    }

    /// Fields that version 2 added: `default` in a message of version 1.
    fn added<const N: usize>(
        &mut self,
        v2: bool,
        default: [u8; N],
    ) -> Result<[u8; N], MidiCiError> {
        if v2 { self.array() } else { Ok(default) }
    }

    fn byte(&mut self) -> Result<u8, MidiCiError> {
        self.array().map(|[byte]| byte)
    }

    fn muid(&mut self) -> Result<Muid, MidiCiError> {
        Muid::new(unpack_u28(self.array()?)?)
    }

    fn profile(&mut self) -> Result<Profile, MidiCiError> {
        self.array().map(Profile)
    }

    /// Bytes after their own 14-bit length.
    fn sized(&mut self) -> Result<Vec<u8>, MidiCiError> {
        let len = unpack_u14(self.array()?)?;
        Ok(self.take(usize::from(len))?.to_vec())
    }

    fn profiles(&mut self) -> Result<Vec<Profile>, MidiCiError> {
        let count = usize::from(unpack_u14(self.array()?)?);
        let (ids, _) = self.take(count * 5)?.as_chunks();
        Ok(ids.iter().map(|&id| Profile(id)).collect())
    }

    fn info(&mut self) -> Result<DeviceInfo, MidiCiError> {
        Ok(DeviceInfo {
            identity: DeviceIdentity {
                manufacturer: self.array()?,
                family: self.array()?,
                model: self.array()?,
                revision: self.array()?,
            },
            features: DeviceFeatures(self.byte()?),
            max_sysex_size: unpack_u28(self.array()?)?,
        })
    }

    fn limits(&mut self, v2: bool) -> Result<PropertyCapabilities, MidiCiError> {
        let simultaneous_requests = self.byte()?;
        let [major, minor] = self.added(v2, [0; 2])?;
        Ok(PropertyCapabilities {
            simultaneous_requests,
            major,
            minor,
        })
    }

    fn acknowledgement(&mut self) -> Result<Acknowledgement, MidiCiError> {
        let [original_sub_id, status, status_data] = self.array()?;
        Ok(Acknowledgement {
            original_sub_id,
            status,
            status_data,
            details: self.array()?,
            text: self.sized()?,
        })
    }

    fn chunk(&mut self) -> Result<PropertyChunk, MidiCiError> {
        Ok(PropertyChunk {
            request_id: RequestId::new(self.byte()?)?,
            header: self.sized()?,
            total_chunks: unpack_u14(self.array()?)?,
            this_chunk: unpack_u14(self.array()?)?,
            body: self.sized()?,
        })
    }

    fn report(&mut self) -> Result<MessageReport, MidiCiError> {
        let [system, _reserved, channel, note] = self.array()?;
        Ok(MessageReport {
            system,
            channel,
            note,
        })
    }
}

/// Appends checked fields.
struct Writer<'a>(&'a mut Vec<u8>);

impl Writer<'_> {
    fn bytes(&mut self, bytes: &[u8]) -> Result<(), MidiCiError> {
        check_7bit(bytes, MidiCiError::ValueOutOfRange)?;
        self.0.extend_from_slice(bytes);
        Ok(())
    }

    fn added(&mut self, v2: bool, bytes: &[u8]) -> Result<(), MidiCiError> {
        if v2 { self.bytes(bytes) } else { Ok(()) }
    }

    fn u28(&mut self, value: u32) -> Result<(), MidiCiError> {
        self.bytes(&pack_u28(value)?)
    }

    fn len14(&mut self, len: usize) -> Result<(), MidiCiError> {
        let len = u16::try_from(len).map_err(|_| MidiCiError::ValueOutOfRange)?;
        self.bytes(&pack_u14(len)?)
    }

    fn sized(&mut self, bytes: &[u8]) -> Result<(), MidiCiError> {
        self.len14(bytes.len())?;
        self.bytes(bytes)
    }

    fn info(&mut self, info: &DeviceInfo) -> Result<(), MidiCiError> {
        self.bytes(&info.identity.manufacturer)?;
        self.bytes(&info.identity.family)?;
        self.bytes(&info.identity.model)?;
        self.bytes(&info.identity.revision)?;
        self.bytes(&[info.features.bits()])?;
        self.u28(info.max_sysex_size)
    }

    fn report(&mut self, report: &MessageReport) -> Result<(), MidiCiError> {
        self.bytes(&[report.system, 0, report.channel, report.note])
    }
}
