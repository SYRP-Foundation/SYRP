// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! The part of [`Device`] that deals with property exchange.

use std::collections::BTreeMap;
use std::time::Duration;

use super::subscriptions::Purpose;
use super::{Device, Sender, nak};
use crate::property::{
    Assembly, Broken, NoProperties, PropertyDelegate, PropertyExchangeError as Error,
    PropertyExchangeResult, PropertyReply, PropertyReplyHeader, PropertyRequestHeader, RequestKey,
    split, status,
};
use crate::{
    Acknowledgement, ChannelInGroup, DeviceFeatures, Message, MidiCiError, Muid,
    PropertyCapabilities, PropertyChunk, RequestId,
};

/// The longest time between a request and its reply, and between chunks (M2-103-UM §12.2).
const TIMEOUT: Duration = Duration::from_secs(3);
/// How many requests in several chunks are received at once, from all devices together
/// (Syrp's choice), so that they cannot use up the memory.
const MAX_INCOMING: usize = 128;

/// What a [`Device`] keeps for property exchange.
pub(super) struct Properties {
    pub(super) delegate: Box<dyn PropertyDelegate>,
    /// Requests of this device that have no reply yet.
    outgoing: BTreeMap<(Muid, RequestId), Outgoing>,
    /// Requests of other devices that are not complete yet.
    incoming: BTreeMap<(Muid, RequestId), Incoming>,
    /// How many requests this device has sent.
    serial: u64,
}

struct Outgoing {
    kind: Kind,
    serial: u64,
    reply: Assembly,
    deadline: Duration,
    done: Done,
}

/// Who gets the result of a request.
pub(super) enum Done {
    /// The caller who made it.
    Call(Box<dyn FnOnce(PropertyExchangeResult) + Send>),
    /// The subscription that needed it.
    Subscription(Purpose),
}

struct Incoming {
    kind: Kind,
    request: Assembly,
    deadline: Duration,
}

/// The kinds of request. The numbers are the sub-ids; that of the reply is one higher.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Kind {
    Get = 0x34,
    Set = 0x36,
    Subscribe = 0x38,
}

impl Kind {
    fn request(self, chunk: PropertyChunk) -> Message {
        match self {
            Kind::Get => Message::PropertyGet(chunk),
            Kind::Set => Message::PropertySet(chunk),
            Kind::Subscribe => Message::PropertySubscribe(chunk),
        }
    }

    fn reply(self, chunk: PropertyChunk) -> Message {
        match self {
            Kind::Get => Message::PropertyGetReply(chunk),
            Kind::Set => Message::PropertySetReply(chunk),
            Kind::Subscribe => Message::PropertySubscribeReply(chunk),
        }
    }

    /// A NAK about the request, which has reached a chunk.
    fn nak(self, id: RequestId, status: u8, status_data: u8, chunk: u16) -> Acknowledgement {
        let [low, high] = crate::encoding::pack_u14(chunk).unwrap_or_default();
        Acknowledgement {
            details: [id.get(), low, high, 0, 0],
            ..Acknowledgement::new(self as u8, status, status_data)
        }
    }
}

impl Properties {
    pub(super) fn new() -> Self {
        Properties {
            delegate: Box::new(NoProperties),
            outgoing: BTreeMap::new(),
            incoming: BTreeMap::new(),
            serial: 0,
        }
    }
}

impl Device {
    /// Lets `delegate` answer the property requests of other devices. Without one, every
    /// resource is unknown. The options need [`DeviceFeatures::PROPERTIES`], or requests are
    /// refused before they reach the delegate.
    /// ```
    /// use syrp_midi_ci::property::PropertyDelegate;
    /// use syrp_midi_ci::{Device, DeviceOptions};
    /// struct Nothing;
    /// impl PropertyDelegate for Nothing {}
    /// let mut device = Device::new(DeviceOptions::default(), |_: u8, _: &[u8]| {})?;
    /// device.set_property_delegate(Box::new(Nothing));
    /// # Ok::<(), syrp_midi_ci::MidiCiError>(())
    /// ```
    pub fn set_property_delegate(&mut self, delegate: Box<dyn PropertyDelegate>) {
        self.properties.delegate = delegate;
    }

    /// The property exchange limits of another device, once it has told them.
    /// ```
    /// use syrp_midi_ci::{Device, DeviceOptions, Muid};
    /// let device = Device::new(DeviceOptions::default(), |_: u8, _: &[u8]| {})?;
    /// assert_eq!(device.property_capabilities(Muid::new(1)?), None);
    /// # Ok::<(), syrp_midi_ci::MidiCiError>(())
    /// ```
    #[doc(alias = "getNumPropertyExchangeRequestsSupportedForMuid")]
    #[must_use]
    pub fn property_capabilities(&self, muid: Muid) -> Option<PropertyCapabilities> {
        self.known.get(&muid)?.properties
    }

    /// Asks a device how many requests it handles at once, and tells it the same.
    /// [`DeviceListener::property_capabilities_received`](crate::DeviceListener::property_capabilities_received)
    /// hears the answer. The first request to a device does this by itself.
    ///
    /// [`MidiCiError::UnknownDevice`] when no such device was found.
    /// ```
    /// use syrp_midi_ci::{Device, DeviceOptions, MidiCiError, Muid};
    /// let mut device = Device::new(DeviceOptions::default(), |_: u8, _: &[u8]| {})?;
    /// let result = device.send_property_capabilities_inquiry(Muid::new(1)?);
    /// assert_eq!(result, Err(MidiCiError::UnknownDevice));
    /// # Ok::<(), MidiCiError>(())
    /// ```
    #[doc(alias = "sendPropertyCapabilitiesInquiry")]
    pub fn send_property_capabilities_inquiry(&mut self, muid: Muid) -> Result<(), MidiCiError> {
        let known = self.known.get_mut(&muid);
        let known = known.ok_or(MidiCiError::UnknownDevice)?;
        known.properties_asked = true;
        let group = known.device.group;
        let message = Message::PropertyCapabilities(self.own_property_capabilities());
        self.send(group, ChannelInGroup::WHOLE_BLOCK, muid, &message)
    }

    /// Asks a device for a resource. `done` gets the result, during a later call of this
    /// device's methods, unless the request is aborted.
    ///
    /// - [`MidiCiError::UnknownDevice`] when no such device was found.
    /// - [`MidiCiError::TooManyRequests`] when the device already works on as many requests of
    ///   this one as it can. That number is 1 until it has told its limits.
    /// - [`MidiCiError::MessageTooLarge`] when the device cannot take a header this large.
    /// ```
    /// use std::time::Duration;
    /// use syrp_midi_ci::property::PropertyRequestHeader;
    /// use syrp_midi_ci::{Device, DeviceOptions, MidiCiError, Muid};
    /// let mut device = Device::new(DeviceOptions::default(), |_: u8, _: &[u8]| {})?;
    /// let header = PropertyRequestHeader::new("DeviceInfo");
    /// let result = device.get_property(Duration::ZERO, Muid::new(1)?, &header, |result| {
    ///     println!("{result:?}");
    /// });
    /// assert_eq!(result, Err(MidiCiError::UnknownDevice));
    /// # Ok::<(), MidiCiError>(())
    /// ```
    #[doc(alias = "sendPropertyGetInquiry")]
    pub fn get_property(
        &mut self,
        now: Duration,
        muid: Muid,
        header: &PropertyRequestHeader,
        done: impl FnOnce(PropertyExchangeResult) + Send + 'static,
    ) -> Result<RequestKey, MidiCiError> {
        self.tick(now);
        self.request(
            muid,
            Kind::Get,
            &header.to_json(),
            &[],
            Done::Call(Box::new(done)),
        )
    }

    /// Asks a device to change a resource. The header's `mutual_encoding` says how to encode
    /// `body`. See [`get_property`](Self::get_property) for `done` and the errors.
    /// [`MidiCiError::InvalidEncoding`] also tells of a body with bytes above `0x7F` that is
    /// to be sent as it is.
    /// ```
    /// use std::time::Duration;
    /// use syrp_midi_ci::property::PropertyRequestHeader;
    /// use syrp_midi_ci::{Device, DeviceOptions, MidiCiError, Muid};
    /// let mut device = Device::new(DeviceOptions::default(), |_: u8, _: &[u8]| {})?;
    /// let header = PropertyRequestHeader::new("CurrentMode");
    /// let muid = Muid::new(1)?;
    /// let result = device.set_property(Duration::ZERO, muid, &header, br#""multi""#, |_| {});
    /// assert_eq!(result, Err(MidiCiError::UnknownDevice));
    /// # Ok::<(), MidiCiError>(())
    /// ```
    #[doc(alias = "sendPropertySetInquiry")]
    pub fn set_property(
        &mut self,
        now: Duration,
        muid: Muid,
        header: &PropertyRequestHeader,
        body: &[u8],
        done: impl FnOnce(PropertyExchangeResult) + Send + 'static,
    ) -> Result<RequestKey, MidiCiError> {
        self.tick(now);
        let body = header.mutual_encoding.encode(body)?;
        self.request(
            muid,
            Kind::Set,
            &header.to_json(),
            &body,
            Done::Call(Box::new(done)),
        )
    }

    /// Ends a request and tells the other device. Its `done` is never called. Returns whether
    /// the request was still waiting.
    /// ```
    /// use syrp_midi_ci::{Device, property::RequestKey};
    /// fn give_up(device: &mut Device, key: RequestKey) {
    ///     if !device.abort_property_request(key) { println!("already done"); }
    /// }
    /// ```
    #[doc(alias = "abortPropertyRequest")]
    pub fn abort_property_request(&mut self, key: RequestKey) -> bool {
        let place = (key.muid, key.id);
        match self.properties.outgoing.get(&place) {
            Some(outgoing) if outgoing.serial == key.serial => {}
            _ => return false,
        }
        self.end_outgoing(place, nak::TERMINATED, 1);
        true
    }

    /// How many requests of other devices have started to arrive and are not complete.
    /// ```
    /// use syrp_midi_ci::{Device, DeviceOptions};
    /// let device = Device::new(DeviceOptions::default(), |_: u8, _: &[u8]| {})?;
    /// assert_eq!(device.incoming_property_requests(), 0);
    /// # Ok::<(), syrp_midi_ci::MidiCiError>(())
    /// ```
    #[doc(alias = "countOngoingTransactions")]
    #[must_use]
    pub fn incoming_property_requests(&self) -> usize {
        self.properties.incoming.len()
    }

    fn own_property_capabilities(&self) -> PropertyCapabilities {
        PropertyCapabilities {
            simultaneous_requests: self.options.max_property_requests,
            major: 0,
            minor: 0,
        }
    }

    pub(super) fn request(
        &mut self,
        muid: Muid,
        kind: Kind,
        header: &str,
        body: &[u8],
        done: Done,
    ) -> Result<RequestKey, MidiCiError> {
        let known = self.known.get(&muid).ok_or(MidiCiError::UnknownDevice)?;
        let (group, asked) = (known.device.group, known.properties_asked);
        // A device that claims to handle no request at all still gets one at a time.
        let most = known.properties.map_or(1, |p| p.simultaneous_requests);
        let running = (self.properties.outgoing.keys())
            .filter(|place| place.0 == muid)
            .count();
        if running >= usize::from(most.max(1)) {
            return Err(MidiCiError::TooManyRequests);
        }
        let serial = self.properties.serial;
        // Going round all ids keeps a late reply away from a new request.
        let id = (serial..serial + 128)
            .filter_map(|n| RequestId::new((n % 128) as u8).ok())
            .find(|&id| !self.properties.outgoing.contains_key(&(muid, id)))
            .ok_or(MidiCiError::TooManyRequests)?;
        let chunks = split(id, header.as_bytes(), body, self.send_limit(muid))?;
        if !asked {
            self.send_property_capabilities_inquiry(muid)?;
        }
        for chunk in chunks {
            let message = kind.request(chunk);
            self.send(group, ChannelInGroup::WHOLE_BLOCK, muid, &message)?;
        }
        self.properties.serial += 1;
        let outgoing = Outgoing {
            kind,
            serial,
            reply: Assembly::default(),
            deadline: self.now + TIMEOUT,
            done,
        };
        self.properties.outgoing.insert((muid, id), outgoing);
        Ok(RequestKey { muid, id, serial })
    }

    /// Takes a request out and tells the other device why with a NAK.
    fn end_outgoing(&mut self, place: (Muid, RequestId), status: u8, data: u8) -> Option<Outgoing> {
        let outgoing = self.properties.outgoing.remove(&place)?;
        let nak = (outgoing.kind).nak(place.1, status, data, outgoing.reply.received);
        self.send_property_nak(place.0, nak);
        Some(outgoing)
    }

    fn send_property_nak(&mut self, muid: Muid, nak: Acknowledgement) {
        let group = self.device(muid).map_or(self.options.group, |d| d.group);
        let message = Message::Nak(nak);
        let sent = self.send(group, ChannelInGroup::WHOLE_BLOCK, muid, &message);
        debug_assert_eq!(sent, Ok(()), "a NAK without text always fits");
    }

    /// Passes a result on, and uses the place that it frees.
    fn finished(&mut self, done: Done, result: PropertyExchangeResult) {
        match done {
            Done::Call(call) => call(result),
            Done::Subscription(purpose) => self.subscription_answered(purpose, result),
        }
        self.send_subscriptions();
    }

    /// Ends the requests that take too long.
    pub(super) fn tick_properties(&mut self) {
        let now = self.now;
        let late = |deadline: Duration| deadline <= now;
        let places: Vec<_> = (self.properties.outgoing.iter())
            .filter(|(_, outgoing)| late(outgoing.deadline))
            .map(|(&place, _)| place)
            .collect();
        for place in places {
            if let Some(outgoing) = self.end_outgoing(place, nak::TIMEOUT, 0) {
                self.finished(outgoing.done, Err(Error::Timeout));
            }
        }
        self.properties.incoming.retain(|_, i| !late(i.deadline));
        self.send_subscriptions();
    }

    /// Ends every request to or from a device whose MUID is no longer valid, or with `None`
    /// from every device, because this one's is not.
    pub(super) fn lose_properties(&mut self, muid: Option<Muid>) {
        self.lose_subscriptions(muid);
        let lost = |place: &(Muid, RequestId)| muid.is_none_or(|muid| place.0 == muid);
        self.properties.incoming.retain(|place, _| !lost(place));
        let places: Vec<_> = (self.properties.outgoing.keys().copied())
            .filter(lost)
            .collect();
        for place in places {
            if let Some(outgoing) = self.properties.outgoing.remove(&place) {
                self.finished(outgoing.done, Err(Error::DeviceLost));
            }
        }
    }

    /// Handles a property exchange message to this device alone. Returns any other message.
    pub(super) fn handle_property_message(
        &mut self,
        from: &Sender<'_>,
        message: Message,
    ) -> Option<Message> {
        let muid = from.header.source;
        let supported = self.options.features.contains(DeviceFeatures::PROPERTIES);
        match message {
            Message::PropertyCapabilities(theirs) if supported => {
                self.property_capabilities_told(muid, theirs);
                let ours = self.own_property_capabilities();
                self.reply(from, &Message::PropertyCapabilitiesReply(ours));
            }
            Message::PropertyCapabilitiesReply(theirs) => {
                self.property_capabilities_told(muid, theirs);
            }
            Message::PropertyGet(chunk) if supported => self.requested(from, Kind::Get, &chunk),
            Message::PropertySet(chunk) if supported => self.requested(from, Kind::Set, &chunk),
            Message::PropertySubscribe(chunk) if supported || self.subscriptions().count() > 0 => {
                self.requested(from, Kind::Subscribe, &chunk);
            }
            Message::PropertySubscribeReply(chunk) => self.replied(muid, Kind::Subscribe, &chunk),
            Message::PropertyGetReply(chunk) => self.replied(muid, Kind::Get, &chunk),
            Message::PropertySetReply(chunk) => self.replied(muid, Kind::Set, &chunk),
            // Older devices send these instead of an ACK or a NAK (M2-103-UM §12).
            Message::PropertyNotify(chunk) => {
                let header = PropertyReplyHeader::parse(&chunk.header);
                match header.map(|header| header.status) {
                    Ok(100) => self.wait_longer((muid, chunk.request_id), TIMEOUT),
                    Ok(144) => self.ended((muid, chunk.request_id), None, Error::Terminated),
                    Ok(408) => self.ended((muid, chunk.request_id), None, Error::Timeout),
                    _ => {}
                }
            }
            other => return Some(other),
        }
        None
    }

    fn property_capabilities_told(&mut self, muid: Muid, theirs: PropertyCapabilities) {
        if let Some(known) = self.known.get_mut(&muid) {
            known.properties = Some(theirs);
            self.notify(|l| l.property_capabilities_received(muid, theirs));
        }
    }

    /// A NAK or ACK about a property request.
    pub(super) fn property_acknowledged(&mut self, from: &Sender<'_>, message: &Message) {
        let muid = from.header.source;
        let (Message::Ack(about) | Message::Nak(about)) = message else {
            return;
        };
        // One of version 1 does not say what it is about. The request then times out.
        if !matches!(about.original_sub_id, 0x34..=0x39) {
            return;
        }
        let Ok(id) = RequestId::new(about.details[0]) else {
            return;
        };
        let place = (muid, id);
        // The sub-id is that of the inquiry, whichever side sends this (M2-103-UM §12), so it
        // tells the kind of the request, but not whose request it is.
        let kind = Some(about.original_sub_id & !1);
        match (message, about.status) {
            (Message::Ack(_), 0x10) => {
                let time = 100 * u64::from(about.status_data);
                self.wait_longer(place, Duration::from_millis(time));
            }
            (Message::Ack(_), _) => {}
            // The device that sent the request ends it.
            (_, nak::TERMINATED) if about.status_data == 1 => {
                self.properties.incoming.remove(&place);
            }
            // The device that answers it ends it.
            (_, nak::TERMINATED) => self.own_ended(place, kind, Error::Terminated),
            (_, nak::TIMEOUT) => self.ended(place, kind, Error::Timeout),
            _ => self.ended(place, kind, Error::Refused(about.clone())),
        }
    }

    fn wait_longer(&mut self, place: (Muid, RequestId), time: Duration) {
        if let Some(outgoing) = self.properties.outgoing.get_mut(&place) {
            outgoing.deadline += time;
        }
    }

    /// The other device ended a request: its own, if one is arriving, or else this device's.
    /// `kind` is the sub-id of the inquiry, if the message says it.
    fn ended(&mut self, place: (Muid, RequestId), kind: Option<u8>, error: Error) {
        let incoming = self.properties.incoming.get(&place);
        if incoming.is_some_and(|incoming| kind.is_none_or(|kind| kind == incoming.kind as u8)) {
            self.properties.incoming.remove(&place);
        } else {
            self.own_ended(place, kind, error);
        }
    }

    /// The other device ended a request of this one.
    fn own_ended(&mut self, place: (Muid, RequestId), kind: Option<u8>, error: Error) {
        let outgoing = self.properties.outgoing.get(&place);
        if outgoing.is_some_and(|outgoing| kind.is_none_or(|kind| kind == outgoing.kind as u8))
            && let Some(outgoing) = self.properties.outgoing.remove(&place)
        {
            self.finished(outgoing.done, Err(error));
        }
    }

    /// Handles a chunk of a reply. One that nobody waits for is ignored.
    fn replied(&mut self, muid: Muid, kind: Kind, chunk: &PropertyChunk) {
        let place = (muid, chunk.request_id);
        let most = self.options.max_property_size;
        let outgoing = self.properties.outgoing.get_mut(&place);
        let Some(outgoing) = outgoing.filter(|outgoing| outgoing.kind == kind) else {
            return;
        };
        let (ended, result) = match outgoing.reply.add(chunk, most) {
            Ok(false) => {
                outgoing.deadline = self.now + TIMEOUT;
                return;
            }
            Ok(true) => {
                let outgoing = self.properties.outgoing.remove(&place);
                let result = outgoing.as_ref().map(|o| finish(&o.reply, most));
                (outgoing, result.unwrap_or(Err(Error::Damaged)))
            }
            Err(Broken::Unusable) => {
                let outgoing = self.properties.outgoing.remove(&place);
                (outgoing, Err(Error::Damaged))
            }
            Err(Broken::OutOfOrder) => {
                let outgoing = self.end_outgoing(place, nak::OUT_OF_ORDER, 0);
                (outgoing, Err(Error::Damaged))
            }
            Err(Broken::TooLarge) => {
                let outgoing = self.end_outgoing(place, nak::TERMINATED, 1);
                (outgoing, Err(Error::TooLarge))
            }
        };
        if let Some(outgoing) = ended {
            self.finished(outgoing.done, result);
        }
    }

    /// Handles a chunk of a request.
    fn requested(&mut self, from: &Sender<'_>, kind: Kind, chunk: &PropertyChunk) {
        let id = chunk.request_id;
        let place = (from.header.source, id);
        let mut incoming = self.properties.incoming.remove(&place);
        if chunk.this_chunk == 1 {
            // A new request, also if the old one with this id never ended.
            let theirs = |other: &&(Muid, RequestId)| other.0 == place.0;
            let running = self.properties.incoming.keys().filter(theirs).count();
            let full = self.properties.incoming.len() >= MAX_INCOMING
                || running >= usize::from(self.options.max_property_requests);
            if full {
                self.answer(from, kind, id, refusal(status::TOO_MANY_REQUESTS));
                return;
            }
            incoming = Some(Incoming {
                kind,
                request: Assembly::default(),
                deadline: Duration::ZERO,
            });
        }
        // The other chunks of a refused request are ignored.
        let Some(mut incoming) = incoming else {
            return;
        };
        if incoming.kind != kind {
            let nak = kind.nak(id, nak::OUT_OF_ORDER, 0, chunk.this_chunk);
            self.send_property_nak(place.0, nak);
            return;
        }
        let most = self.options.max_property_size;
        let others = self.properties.incoming.values();
        let others = others.map(|other| other.request.body.len()).sum::<usize>();
        let body = incoming.request.body.len() + chunk.body.len();
        if body <= most && body > most.saturating_sub(others) {
            // It would fit if it were alone, so it can be sent again later.
            self.answer(from, kind, id, refusal(status::TOO_MANY_REQUESTS));
            return;
        }
        match incoming.request.add(chunk, most) {
            Ok(false) => {
                incoming.deadline = self.now + TIMEOUT;
                self.properties.incoming.insert(place, incoming);
            }
            Ok(true) => {
                let reply = self.answer_to(place.0, kind, &incoming.request);
                let reply = reply.unwrap_or_else(|error| refusal(status_of(error)));
                self.answer(from, kind, id, reply);
            }
            Err(Broken::OutOfOrder) => {
                let nak = kind.nak(id, nak::OUT_OF_ORDER, 0, chunk.this_chunk);
                self.send_property_nak(place.0, nak);
            }
            Err(Broken::Unusable) => self.answer(from, kind, id, refusal(status::BAD_DATA)),
            Err(Broken::TooLarge) => self.answer(from, kind, id, refusal(status::TOO_LARGE)),
        }
    }

    /// Asks the delegate about a complete request.
    fn answer_to(
        &mut self,
        muid: Muid,
        kind: Kind,
        request: &Assembly,
    ) -> Result<PropertyReply, MidiCiError> {
        if kind == Kind::Subscribe {
            return self.subscription_requested(muid, &request.header, &request.body);
        }
        let header = PropertyRequestHeader::parse(&request.header)?;
        if header.extended.get("flowControl") == Some(&true.into()) {
            return Ok(refusal(status::FLOW_CONTROL_NOT_SUPPORTED));
        }
        match kind {
            Kind::Get => Ok(self.properties.delegate.get(muid, &header)),
            _ => {
                let most = self.options.max_property_size;
                let body = header.mutual_encoding.decode(&request.body, most)?;
                Ok(PropertyReply {
                    header: self.properties.delegate.set(muid, &header, &body),
                    body: Vec::new(),
                })
            }
        }
    }

    /// Sends a reply in as many chunks as it takes, or refuses if that is impossible.
    fn answer(&mut self, from: &Sender<'_>, kind: Kind, id: RequestId, reply: PropertyReply) {
        let muid = from.header.source;
        let limit = self.send_limit(muid);
        let body = reply.header.mutual_encoding.encode(&reply.body);
        let chunks = match body {
            Ok(body) => split(id, reply.header.to_json().as_bytes(), &body, limit),
            // The delegate named an encoding that cannot hold its data.
            Err(_) => {
                let header = PropertyReplyHeader::with_status(status::INTERNAL_ERROR);
                split(id, header.to_json().as_bytes(), &[], limit)
            }
        };
        let Ok(chunks) = chunks else {
            self.send_nak(from, nak::REFUSED);
            return;
        };
        for chunk in chunks {
            self.reply(from, &kind.reply(chunk));
        }
    }
}

fn refusal(status: u16) -> PropertyReply {
    PropertyReply::with_status(status)
}

/// The status for a request that cannot be read.
fn status_of(error: MidiCiError) -> u16 {
    match error {
        MidiCiError::UnsupportedEncoding => status::UNSUPPORTED_ENCODING,
        MidiCiError::TooLarge => status::TOO_LARGE,
        MidiCiError::InvalidEncoding => status::BAD_DATA,
        _ => status::BAD_REQUEST,
    }
}

/// Reads a complete reply.
fn finish(reply: &Assembly, max_body: usize) -> PropertyExchangeResult {
    let header = PropertyReplyHeader::parse(&reply.header).map_err(|_| Error::Damaged)?;
    if header.status == status::TOO_MANY_REQUESTS {
        return Err(Error::TooManyRequests);
    }
    match header.mutual_encoding.decode(&reply.body, max_body) {
        Ok(body) => Ok(PropertyReply { header, body }),
        Err(MidiCiError::TooLarge) => Err(Error::TooLarge),
        Err(_) => Err(Error::Damaged),
    }
}
