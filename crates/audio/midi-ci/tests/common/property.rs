// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! Two devices for property exchange, and messages between them made by hand.

use std::time::Duration;

use syrp_midi_ci::property::{
    PropertyDelegate, PropertyReply, PropertyReplyHeader, PropertyRequestHeader, status,
};
use syrp_midi_ci::{
    ChannelInGroup, DeviceFeatures, DeviceOptions, Header, Message, Muid, PropertyChunk, RequestId,
};

use super::{Station, options, pump};

pub const NOW: Duration = Duration::ZERO;

/// One resource, "Data", which can be read and written, in any encoding.
pub struct Store(pub Vec<u8>);

impl PropertyDelegate for Store {
    fn get(&mut self, _: Muid, header: &PropertyRequestHeader) -> PropertyReply {
        if header.resource != "Data" {
            return PropertyReply::with_status(status::NOT_FOUND);
        }
        let mutual_encoding = header.mutual_encoding;
        let header = PropertyReplyHeader {
            mutual_encoding,
            ..Default::default()
        };
        PropertyReply {
            header,
            body: self.0.clone(),
        }
    }
    fn set(&mut self, _: Muid, _: &PropertyRequestHeader, body: &[u8]) -> PropertyReplyHeader {
        self.0 = body.to_vec();
        PropertyReplyHeader::with_status(status::ACCEPTED)
    }
}

pub fn with_properties(model: u8) -> DeviceOptions {
    DeviceOptions {
        features: DeviceFeatures::PROPERTIES,
        max_sysex_size: 512,
        ..options(model)
    }
}

/// Two devices that know each other. The second one has a `Store`.
pub fn pair_with(second: DeviceOptions) -> (Station, Station) {
    let mut a = Station::new(with_properties(1), 1);
    let mut b = Station::new(second, 2);
    b.device
        .set_property_delegate(Box::new(Store(b"[1]".to_vec())));
    a.device.send_discovery(NOW);
    pump(NOW, &mut [&mut a, &mut b]);
    (a, b)
}

pub fn pair() -> (Station, Station) {
    pair_with(with_properties(2))
}

/// A header that asks for "Data".
pub fn data() -> PropertyRequestHeader {
    PropertyRequestHeader::new("Data")
}

/// Hands `message` to `to` as if it came from `from`.
pub fn tell(now: Duration, from: &Station, to: &mut Station, message: &Message) {
    let header = Header::new(ChannelInGroup::WHOLE_BLOCK, from.muid(), to.muid());
    let mut bytes = Vec::new();
    message.write(&header, &mut bytes).unwrap();
    to.device.process_message(now, 0, &bytes).unwrap();
}

pub fn chunk(id: RequestId, total: u16, this: u16, body: &[u8]) -> PropertyChunk {
    let header: &[u8] = if this == 1 { br#"{"status":200}"# } else { b"" };
    PropertyChunk {
        total_chunks: total,
        this_chunk: this,
        body: body.to_vec(),
        ..PropertyChunk::single(id, header)
    }
}

/// The status of the only message `station` sent, which must be a NAK about a property.
pub fn nak_sent(station: &Station) -> (u8, u8, u8) {
    let sent = station.messages();
    let [Message::Nak(nak)] = &sent.iter().map(|p| p.message.clone()).collect::<Vec<_>>()[..]
    else {
        panic!("{sent:?}")
    };
    (nak.original_sub_id, nak.status, nak.status_data)
}
