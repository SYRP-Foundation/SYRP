// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! The part of [`Device`] that deals with subscriptions.

use std::collections::{BTreeMap, VecDeque};
use std::sync::Arc;
use std::time::Duration;

use super::Device;
use super::properties::{Done, Kind};
use crate::property::{
    PropertyExchangeError as Error, PropertyExchangeResult, PropertyReply, PropertyReplyHeader,
    PropertySubscriptionHeader, SubscriptionCommand, status,
};
use crate::subscription::{Subscriber, SubscriptionKey};
use crate::{MidiCiError, Muid};

/// How long to wait before a message is sent again, if the other device does not say
/// (Syrp's choice).
const RETRY_AFTER: Duration = Duration::from_secs(1);
/// How often an update or an end is sent before the subscription counts as broken (Syrp's
/// choice).
const MAX_ATTEMPTS: u32 = 3;
/// How many subscriptions of other devices there can be (Syrp's choice).
const MAX_SUBSCRIBERS: usize = 1024;
/// How many of them one device can have, so that it leaves room for others (Syrp's choice).
const MAX_SUBSCRIBERS_EACH: usize = 128;
/// How many updates can wait for one subscriber before the subscription counts as broken
/// (Syrp's choice).
const MAX_WAITING: usize = 1024;

/// What a [`Device`] keeps for subscriptions.
#[derive(Default)]
pub(super) struct Subscriptions {
    /// This device's subscriptions to others.
    ours: BTreeMap<SubscriptionKey, Ours>,
    /// The subscriptions of others to this device, by their number.
    theirs: BTreeMap<u64, Theirs>,
    /// How many subscriptions there have been, in both directions.
    serial: u64,
}

struct Ours {
    /// The start message, which says what the subscription is about.
    header: PropertySubscriptionHeader,
    state: State,
    /// Set when the subscription ended here and only the other device must still hear of it.
    ending: bool,
    attempts: u32,
    retry_at: Duration,
}

#[derive(PartialEq)]
enum State {
    /// The start or the end message has not been sent, or is to be sent again.
    ToSend,
    /// It was sent and has no reply yet.
    Sent,
    /// The other device has accepted.
    Active,
}

struct Theirs {
    about: Subscriber,
    /// The messages for the subscriber, header and encoded body, oldest first. They are sent
    /// one after the other, so that they arrive in order even if one must be sent again.
    /// The subscribers of a resource share each body.
    waiting: VecDeque<(String, Arc<[u8]>)>,
    sent: bool,
    /// Set when the last of `waiting` ends the subscription.
    ending: bool,
    attempts: u32,
    retry_at: Duration,
}

/// What a finished request was for.
#[derive(Debug, Clone, Copy)]
pub(super) enum Purpose {
    /// Starting or ending a subscription of this device.
    Ours(SubscriptionKey),
    /// Telling a subscriber something.
    Theirs(u64),
}

/// This device's subscriptions to the resources of others.
impl Device {
    /// Subscribes to a resource. The header's `resource` and `res_id` name it, and its command
    /// is taken to be a start.
    ///
    /// [`DeviceListener::subscription_changed`](crate::DeviceListener::subscription_changed)
    /// hears whether the other device accepts, and
    /// [`DeviceListener::subscription_data_received`](crate::DeviceListener::subscription_data_received)
    /// hears every update. If the other device is busy, the device tries again by itself.
    ///
    /// [`MidiCiError::UnknownDevice`] when no such device was found, and
    /// [`MidiCiError::MessageTooLarge`] when it cannot take a header this large.
    /// ```
    /// use std::time::Duration;
    /// use syrp_midi_ci::property::{PropertySubscriptionHeader, SubscriptionCommand};
    /// use syrp_midi_ci::{Device, DeviceOptions, MidiCiError, Muid};
    /// let mut device = Device::new(DeviceOptions::default(), |_: u8, _: &[u8]| {})?;
    /// let mut header = PropertySubscriptionHeader::new(SubscriptionCommand::Start);
    /// header.resource = "CurrentMode".into();
    /// let result = device.begin_subscription(Duration::ZERO, Muid::new(1)?, &header);
    /// assert_eq!(result, Err(MidiCiError::UnknownDevice));
    /// # Ok::<(), MidiCiError>(())
    /// ```
    #[doc(alias = "beginSubscription")]
    pub fn begin_subscription(
        &mut self,
        now: Duration,
        muid: Muid,
        header: &PropertySubscriptionHeader,
    ) -> Result<SubscriptionKey, MidiCiError> {
        self.tick(now);
        self.device(muid).ok_or(MidiCiError::UnknownDevice)?;
        let mut header = header.clone();
        header.command = SubscriptionCommand::Start;
        header.subscribe_id.clear();
        let serial = self.subscriptions.next();
        let key = SubscriptionKey { muid, serial };
        let ours = Ours {
            header,
            state: State::ToSend,
            ending: false,
            attempts: 0,
            retry_at: self.now,
        };
        self.subscriptions.ours.insert(key, ours);
        let sent = self.send_ours(key);
        if let Err(error) = sent {
            self.subscriptions.ours.remove(&key);
            return Err(error);
        }
        Ok(key)
    }

    /// Ends a subscription, also one that the other device has not accepted yet. Returns
    /// whether there was one. The listeners do not hear of it.
    /// ```
    /// use std::time::Duration;
    /// use syrp_midi_ci::{Device, subscription::SubscriptionKey};
    /// fn stop(device: &mut Device, now: Duration, key: SubscriptionKey) {
    ///     if !device.end_subscription(now, key) { println!("it had ended before"); }
    /// }
    /// ```
    #[doc(alias = "endSubscription")]
    pub fn end_subscription(&mut self, now: Duration, key: SubscriptionKey) -> bool {
        self.tick(now);
        let ours = self.subscriptions.ours.get_mut(&key);
        let Some(ours) = ours.filter(|ours| !ours.ending) else {
            return false;
        };
        ours.ending = true;
        match ours.state {
            // The other device knows nothing of it.
            State::ToSend => {
                self.subscriptions.ours.remove(&key);
            }
            // The end needs the id that the reply will bring.
            State::Sent => {}
            State::Active => {
                ours.send_end(self.now);
                self.send_subscriptions();
            }
        }
        true
    }

    /// This device's subscriptions, oldest first for each device, with the header that names
    /// the resource. Its `subscribe_id` is empty until the other device has accepted.
    /// ```
    /// use syrp_midi_ci::{Device, DeviceOptions};
    /// let device = Device::new(DeviceOptions::default(), |_: u8, _: &[u8]| {})?;
    /// assert_eq!(device.subscriptions().count(), 0);
    /// # Ok::<(), syrp_midi_ci::MidiCiError>(())
    /// ```
    #[doc(alias = "getOngoingSubscriptions")]
    #[doc(alias = "getSubscribeIdForKey")]
    #[doc(alias = "getResourceForKey")]
    pub fn subscriptions(
        &self,
    ) -> impl Iterator<Item = (SubscriptionKey, &PropertySubscriptionHeader)> {
        let ours = self.subscriptions.ours.iter();
        ours.filter(|(_, ours)| !ours.ending)
            .map(|(&key, ours)| (key, &ours.header))
    }

    /// Sends the start or the end of a subscription, or leaves it for a later tick if the
    /// other device cannot take it now.
    fn send_ours(&mut self, key: SubscriptionKey) -> Result<(), MidiCiError> {
        let Some(ours) = self.subscriptions.ours.get(&key) else {
            return Ok(());
        };
        let json = if ours.ending {
            end_message(&ours.header.subscribe_id, "initiator")
        } else {
            ours.header.to_json()
        };
        let done = Done::Subscription(Purpose::Ours(key));
        match self.request(key.muid, Kind::Subscribe, &json, &[], done) {
            Ok(_) => {
                if let Some(ours) = self.subscriptions.ours.get_mut(&key) {
                    ours.state = State::Sent;
                }
                Ok(())
            }
            Err(MidiCiError::TooManyRequests | MidiCiError::UnknownDevice) => Ok(()),
            Err(error) => Err(error),
        }
    }

    /// Handles the reply to the start or the end of a subscription.
    fn ours_answered(&mut self, key: SubscriptionKey, result: PropertyExchangeResult) {
        let now = self.now;
        let Some(ours) = self.subscriptions.ours.get_mut(&key) else {
            return;
        };
        let retry = retry_time(&result);
        let starting = ours.header.subscribe_id.is_empty();
        if let (Some(time), true) = (retry, !ours.ending || !starting) {
            ours.attempts += 1;
            // A start is repeated for as long as somebody wants the subscription.
            if !ours.ending || ours.attempts < MAX_ATTEMPTS {
                ours.state = State::ToSend;
                ours.retry_at = now + time;
                return;
            }
        }
        let id = match result {
            Ok(reply) if starting && reply.header.is_success() => {
                let id = reply.header.extended.get("subscribeId");
                id.and_then(|id| id.as_str()).map(str::to_owned)
            }
            _ => None,
        };
        let Some(id) = id.filter(|id| !id.is_empty()) else {
            // Refused, or ended as asked.
            let ending = ours.ending;
            self.subscriptions.ours.remove(&key);
            if !ending {
                self.notify(|l| l.subscription_changed(key, None));
            }
            return;
        };
        ours.header.subscribe_id.clone_from(&id);
        if ours.ending {
            ours.send_end(now);
        } else {
            ours.state = State::Active;
            self.notify(|l| l.subscription_changed(key, Some(&id)));
        }
    }

    /// Handles an update or an end from the device that has the resource.
    fn subscription_told(
        &mut self,
        muid: Muid,
        header: &PropertySubscriptionHeader,
        body: &[u8],
    ) -> Result<PropertyReply, MidiCiError> {
        let ours = self.subscriptions.ours.iter().find(|(key, ours)| {
            key.muid == muid && !ours.ending && ours.header.subscribe_id == header.subscribe_id
        });
        let Some((&key, _)) = ours.filter(|_| !header.subscribe_id.is_empty()) else {
            return Ok(PropertyReply::with_status(status::NOT_FOUND));
        };
        if header.command == SubscriptionCommand::End {
            self.subscriptions.ours.remove(&key);
            self.notify(|l| l.subscription_changed(key, None));
        } else {
            let most = self.options.max_property_size;
            let body = header.mutual_encoding.decode(body, most)?;
            self.notify(|l| l.subscription_data_received(key, header, &body));
        }
        Ok(PropertyReply::with_status(status::OK))
    }
}

/// The subscriptions of others to this device's resources.
impl Device {
    /// The subscriptions of other devices, oldest first.
    /// ```
    /// use syrp_midi_ci::{Device, DeviceOptions};
    /// let device = Device::new(DeviceOptions::default(), |_: u8, _: &[u8]| {})?;
    /// assert_eq!(device.subscribers().count(), 0);
    /// # Ok::<(), syrp_midi_ci::MidiCiError>(())
    /// ```
    #[doc(alias = "findSubscriptionsForDevice")]
    pub fn subscribers(&self) -> impl Iterator<Item = &Subscriber> {
        let theirs = self.subscriptions.theirs.values();
        theirs.filter(|t| !t.ending).map(|theirs| &theirs.about)
    }

    /// Tells every subscriber of a resource that it changed. The header's `resource` and
    /// `res_id` name it, and its command says what `body` holds:
    ///
    /// - [`Full`](SubscriptionCommand::Full): the whole resource.
    /// - [`Partial`](SubscriptionCommand::Partial): the properties that changed.
    /// - [`Notify`](SubscriptionCommand::Notify): nothing. The subscribers get the resource
    ///   again. This is best for data that does not fit into one message.
    ///
    /// Every update is sent, in the order of the calls. Returns how many subscribers there are.
    ///
    /// [`MidiCiError::ValueOutOfRange`] for other commands, and the errors of
    /// [`Encoding::encode`](crate::Encoding::encode).
    /// ```
    /// use std::time::Duration;
    /// use syrp_midi_ci::property::{PropertySubscriptionHeader, SubscriptionCommand};
    /// use syrp_midi_ci::{Device, DeviceOptions};
    /// let mut device = Device::new(DeviceOptions::default(), |_: u8, _: &[u8]| {})?;
    /// let mut header = PropertySubscriptionHeader::new(SubscriptionCommand::Full);
    /// header.resource = "CurrentMode".into();
    /// let count = device.update_subscribers(Duration::ZERO, &header, br#""multichannel""#)?;
    /// assert_eq!(count, 0);
    /// # Ok::<(), syrp_midi_ci::MidiCiError>(())
    /// ```
    #[doc(alias = "sendSubscriptionUpdate")]
    pub fn update_subscribers(
        &mut self,
        now: Duration,
        header: &PropertySubscriptionHeader,
        body: &[u8],
    ) -> Result<usize, MidiCiError> {
        self.tick(now);
        let body = match header.command {
            SubscriptionCommand::Partial | SubscriptionCommand::Full => {
                header.mutual_encoding.encode(body)?
            }
            SubscriptionCommand::Notify => Vec::new(),
            _ => return Err(MidiCiError::ValueOutOfRange),
        };
        let body: Arc<[u8]> = body.into();
        let mut header = header.clone();
        // The subscribers know the resource by their id.
        let resource = std::mem::take(&mut header.resource);
        let res_id = std::mem::take(&mut header.res_id);
        let mut broken = Vec::new();
        let mut count = 0;
        for (&serial, theirs) in &mut self.subscriptions.theirs {
            let about = &theirs.about;
            if theirs.ending || about.resource != resource || about.res_id != res_id {
                continue;
            }
            if theirs.waiting.len() >= MAX_WAITING {
                broken.push(serial);
                continue;
            }
            header.subscribe_id.clone_from(&about.subscribe_id);
            theirs.waiting.push_back((header.to_json(), body.clone()));
            count += 1;
        }
        for serial in broken {
            self.lose_subscriber(serial);
        }
        self.send_subscriptions();
        Ok(count)
    }

    /// Ends the subscription of another device, for example before its resource goes away.
    /// Updates that wait are sent first. Returns whether there was such a subscription. The
    /// delegate does not hear of it.
    /// ```
    /// use std::time::Duration;
    /// use syrp_midi_ci::{Device, DeviceOptions, Muid};
    /// let mut device = Device::new(DeviceOptions::default(), |_: u8, _: &[u8]| {})?;
    /// assert!(!device.end_subscriber(Duration::ZERO, Muid::new(1)?, "s0"));
    /// # Ok::<(), syrp_midi_ci::MidiCiError>(())
    /// ```
    #[doc(alias = "terminateSubscription")]
    pub fn end_subscriber(&mut self, now: Duration, muid: Muid, subscribe_id: &str) -> bool {
        self.tick(now);
        let Some(serial) = self.subscriber(muid, subscribe_id) else {
            return false;
        };
        if let Some(theirs) = self.subscriptions.theirs.get_mut(&serial) {
            let end = end_message(subscribe_id, "responder");
            theirs.waiting.push_back((end, Arc::default()));
            theirs.ending = true;
        }
        self.send_subscriptions();
        true
    }

    fn subscriber(&self, muid: Muid, subscribe_id: &str) -> Option<u64> {
        let mut theirs = self.subscriptions.theirs.iter();
        let found = theirs.find(|(_, theirs)| {
            let about = &theirs.about;
            !theirs.ending && about.muid == muid && about.subscribe_id == subscribe_id
        });
        found.map(|(&serial, _)| serial)
    }

    /// Answers a complete subscription message.
    pub(super) fn subscription_requested(
        &mut self,
        muid: Muid,
        header: &[u8],
        body: &[u8],
    ) -> Result<PropertyReply, MidiCiError> {
        let header = PropertySubscriptionHeader::parse(header)?;
        match header.command {
            SubscriptionCommand::Start => return Ok(self.start_subscriber(muid, &header)),
            SubscriptionCommand::End => {
                // Either side can end a subscription, and older devices do not say which one
                // they mean.
                let by_owner = header.extended.get("endedBy") == Some(&"responder".into());
                let serial = self.subscriber(muid, &header.subscribe_id);
                if let (Some(serial), false) = (serial, by_owner) {
                    self.lose_subscriber(serial);
                    return Ok(PropertyReply::with_status(status::OK));
                }
            }
            _ => {}
        }
        self.subscription_told(muid, &header, body)
    }

    fn start_subscriber(
        &mut self,
        muid: Muid,
        header: &PropertySubscriptionHeader,
    ) -> PropertyReply {
        if header.resource.is_empty() {
            return PropertyReply::with_status(status::BAD_REQUEST);
        }
        if !self.known.contains_key(&muid) {
            // It could never get an update. After a discovery it may be about to answer.
            return PropertyReply::with_status(match self.discoveries.is_empty() {
                true => status::FORBIDDEN,
                false => status::UNAVAILABLE,
            });
        }
        let theirs = &self.subscriptions.theirs;
        let same = theirs.values().filter(|t| t.about.muid == muid).count();
        if theirs.len() >= MAX_SUBSCRIBERS || same >= MAX_SUBSCRIBERS_EACH {
            return PropertyReply::with_status(status::TOO_MANY_REQUESTS);
        }
        let delegate = &mut self.properties.delegate;
        if !delegate.subscription_requested(muid, header) {
            return PropertyReply::with_status(status::NOT_ALLOWED);
        }
        let serial = self.subscriptions.next();
        // At most 8 characters. 16^7 subscriptions later the first one is long gone.
        let subscribe_id = format!("s{:x}", serial % (1 << 28));
        delegate.subscription_started(muid, &subscribe_id, header);
        let mut reply = PropertyReplyHeader::default();
        let id = subscribe_id.as_str().into();
        reply.extended.insert("subscribeId".into(), id);
        let theirs = Theirs {
            about: Subscriber {
                muid,
                subscribe_id,
                resource: header.resource.clone(),
                res_id: header.res_id.clone(),
            },
            waiting: VecDeque::new(),
            sent: false,
            ending: false,
            attempts: 0,
            retry_at: self.now,
        };
        self.subscriptions.theirs.insert(serial, theirs);
        PropertyReply {
            header: reply,
            body: Vec::new(),
        }
    }

    /// Forgets a subscriber and tells the delegate, unless this device ended it.
    fn lose_subscriber(&mut self, serial: u64) {
        if let Some(theirs) = self.subscriptions.theirs.remove(&serial)
            && !theirs.ending
        {
            let about = &theirs.about;
            let delegate = &mut self.properties.delegate;
            delegate.subscription_ended(about.muid, &about.subscribe_id);
        }
    }

    /// Handles the reply to an update or an end.
    fn theirs_answered(&mut self, serial: u64, result: &PropertyExchangeResult) {
        let now = self.now;
        let Some(theirs) = self.subscriptions.theirs.get_mut(&serial) else {
            return;
        };
        theirs.sent = false;
        if matches!(result, Ok(reply) if reply.header.is_success()) {
            theirs.waiting.pop_front();
            theirs.attempts = 0;
            if theirs.ending && theirs.waiting.is_empty() {
                self.lose_subscriber(serial);
            }
            return;
        }
        theirs.attempts += 1;
        match retry_time(result) {
            Some(time) if theirs.attempts < MAX_ATTEMPTS => theirs.retry_at = now + time,
            _ => self.lose_subscriber(serial),
        }
    }
}

/// Both directions.
impl Device {
    /// Sends whatever waits and can be sent now.
    pub(super) fn send_subscriptions(&mut self) {
        if self.discoveries.is_empty() {
            // A device that did not answer the last discovery is gone.
            let ours = self.subscriptions.ours.keys().map(|key| key.muid);
            let theirs = self.subscriptions.theirs.values().map(|t| t.about.muid);
            let gone = ours.chain(theirs).filter(|m| !self.known.contains_key(m));
            for muid in gone.collect::<Vec<_>>() {
                self.lose_subscriptions(Some(muid));
            }
        }
        let now = self.now;
        let ours = self.subscriptions.ours.iter();
        let ready = ours.filter(|(_, o)| o.state == State::ToSend && o.retry_at <= now);
        for key in ready.map(|(&key, _)| key).collect::<Vec<_>>() {
            if self.send_ours(key).is_err() {
                // It was sent before, so only a device with a new limit can cause this.
                self.ours_answered(key, Err(Error::Damaged));
            }
        }
        let theirs = self.subscriptions.theirs.iter();
        let ready = theirs.filter(|(_, theirs)| !theirs.sent && theirs.retry_at <= now);
        for serial in ready.map(|(&serial, _)| serial).collect::<Vec<_>>() {
            let Some(theirs) = self.subscriptions.theirs.get_mut(&serial) else {
                continue;
            };
            let Some((header, body)) = theirs.waiting.pop_front() else {
                continue;
            };
            let muid = theirs.about.muid;
            let done = Done::Subscription(Purpose::Theirs(serial));
            let sent = self.request(muid, Kind::Subscribe, &header, &body, done);
            if let Some(theirs) = self.subscriptions.theirs.get_mut(&serial) {
                // It stays until the other device confirms it.
                theirs.waiting.push_front((header, body));
                theirs.sent = sent.is_ok();
            }
            if matches!(sent, Err(MidiCiError::MessageTooLarge)) {
                self.lose_subscriber(serial);
            }
        }
    }

    /// Handles the result of a request that [`send_subscriptions`](Self::send_subscriptions)
    /// made.
    pub(super) fn subscription_answered(
        &mut self,
        purpose: Purpose,
        result: PropertyExchangeResult,
    ) {
        match purpose {
            Purpose::Ours(key) => self.ours_answered(key, result),
            Purpose::Theirs(serial) => self.theirs_answered(serial, &result),
        }
    }

    /// Ends all subscriptions with a device whose MUID is no longer valid, or with `None` all
    /// there are, because this device's is not. No message is sent (M2-103-UM §11.5).
    pub(super) fn lose_subscriptions(&mut self, muid: Option<Muid>) {
        let lost = |other: Muid| muid.is_none_or(|muid| muid == other);
        let ours = self.subscriptions.ours.keys().copied();
        for key in ours.filter(|key| lost(key.muid)).collect::<Vec<_>>() {
            let ours = self.subscriptions.ours.remove(&key);
            if ours.is_some_and(|ours| !ours.ending) {
                self.notify(|l| l.subscription_changed(key, None));
            }
        }
        let theirs = self.subscriptions.theirs.iter();
        let theirs = theirs.filter(|(_, theirs)| lost(theirs.about.muid));
        for serial in theirs.map(|(&serial, _)| serial).collect::<Vec<_>>() {
            self.lose_subscriber(serial);
        }
    }
}

impl Subscriptions {
    fn next(&mut self) -> u64 {
        self.serial += 1;
        self.serial - 1
    }
}

impl Ours {
    /// Prepares the end message.
    fn send_end(&mut self, now: Duration) {
        self.state = State::ToSend;
        self.attempts = 0;
        self.retry_at = now;
    }
}

fn end_message(subscribe_id: &str, ended_by: &str) -> String {
    let mut header = PropertySubscriptionHeader::new(SubscriptionCommand::End);
    header.subscribe_id = subscribe_id.into();
    let ended_by = ended_by.into();
    header.extended.insert("endedBy".into(), ended_by);
    header.to_json()
}

/// When to send a message again after this result, if that can help: the statuses 300 to 399,
/// and the NAK statuses from `0x40`, ask for it.
fn retry_time(result: &PropertyExchangeResult) -> Option<Duration> {
    match result {
        Ok(reply) if (300..400).contains(&reply.header.status) => Some(RETRY_AFTER),
        Err(Error::TooManyRequests | Error::Timeout) => Some(RETRY_AFTER),
        Err(Error::Refused(nak)) if nak.status == 0x43 => {
            Some(Duration::from_millis(100 * u64::from(nak.status_data)))
        }
        Err(Error::Refused(nak)) if nak.status >= 0x40 => Some(RETRY_AFTER),
        _ => None,
    }
}
