// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! [`Device`]: discovery, MUID collisions and refusals.

mod listener;
mod options;
mod profiles;
mod properties;
mod subscriptions;

use std::collections::BTreeMap;
use std::fmt;
use std::sync::Arc;
use std::time::Duration;

use syrp_maths::Random;

pub use listener::{DeviceListener, Output};
pub use options::DeviceOptions;
use options::{MIN_INITIATOR_SYSEX_SIZE, MIN_SYSEX_SIZE};
use properties::Properties;
use subscriptions::Subscriptions;

use crate::message::split;
use crate::profile::{ProfileHost, ProfileStates};
use crate::{
    Acknowledgement, ChannelAddress, ChannelInGroup, DeviceInfo, Header, Message, MidiCiError,
    Muid, PropertyCapabilities,
};

/// How long to wait for replies to a discovery (M2-101-UM §5.5.5).
const DISCOVERY_TIMEOUT: Duration = Duration::from_secs(3);
/// How many times in a row a lost MUID leads to a new discovery (Syrp's choice).
const MAX_REDISCOVERIES: u32 = 4;
/// How many other devices are remembered (Syrp's choice), so that a faulty or hostile sender
/// cannot use up the memory.
const MAX_DEVICES: usize = 1024;
/// The bytes `0xF0` and `0xF7`, which count towards the size of a SysEx message.
const FRAMING: usize = 2;

/// NAK status codes (M2-101-UM §5.11.2).
mod nak {
    pub const REFUSED: u8 = 0x00;
    pub const NOT_SUPPORTED: u8 = 0x01;
    pub const VERSION_NOT_SUPPORTED: u8 = 0x02;
    pub const PROFILE_NOT_SUPPORTED: u8 = 0x04;
    pub const TERMINATED: u8 = 0x20;
    pub const OUT_OF_ORDER: u8 = 0x21;
    pub const MALFORMED: u8 = 0x41;
    pub const TIMEOUT: u8 = 0x42;
}

/// Another MIDI-CI device, as it declared itself.
/// ```
/// use syrp_midi_ci::DiscoveredDevice;
/// fn describe(device: &DiscoveredDevice) -> String {
///     format!("{:?} made by {:?}", device.muid, device.info.identity.manufacturer)
/// }
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct DiscoveredDevice {
    /// Its MUID.
    pub muid: Muid,
    /// Its identity, features and SysEx size.
    pub info: DeviceInfo,
    /// The message format version it uses: 1 for MIDI-CI 1.1, 2 for 1.2.
    pub version: u8,
    /// The UMP group its last discovery message came from.
    pub group: u8,
    /// The function block it stands for, if it named one. Only a reply to a discovery does.
    pub function_block: Option<u8>,
}

/// A remembered device and how often it answered the discovery that found it.
struct Known {
    device: DiscoveredDevice,
    replies: u32,
    profiles: ProfileStates,
    /// Its property exchange limits, and whether this device has asked for them.
    properties: Option<PropertyCapabilities>,
    properties_asked: bool,
}

/// A MIDI-CI device: it finds other devices, answers their inquiries and keeps its MUID
/// unique.
///
/// It does no I/O. Pass every received MIDI-CI payload to
/// [`process_message`](Self::process_message), and connect an [`Output`]. Times are
/// [`Duration`]s since any fixed moment, on a clock that never goes back. Dropping the device
/// tells the others that its MUID is no longer valid.
/// ```
/// use std::{sync::mpsc, time::Duration};
/// use syrp_midi_ci::{Device, DeviceOptions};
/// let now = Duration::ZERO;
/// let (to_b, from_a) = mpsc::channel();
/// let (to_a, from_b) = mpsc::channel();
/// let send_to = |tx: mpsc::Sender<Vec<u8>>| move |_: u8, p: &[u8]| { let _ = tx.send(p.to_vec()); };
/// let mut a = Device::new(DeviceOptions::default(), send_to(to_b))?;
/// let mut b = Device::new(DeviceOptions::default(), send_to(to_a))?;
///
/// a.send_discovery(now);
/// b.process_message(now, 0, &from_a.recv().unwrap())?;
/// a.process_message(now, 0, &from_b.recv().unwrap())?;
/// assert_eq!(a.devices().map(|d| d.muid).collect::<Vec<_>>(), [b.muid()]);
/// assert_eq!(b.devices().map(|d| d.muid).collect::<Vec<_>>(), [a.muid()]);
/// # Ok::<(), syrp_midi_ci::MidiCiError>(())
/// ```
#[doc(alias = "midi_ci::Device")]
pub struct Device {
    options: DeviceOptions,
    output: Box<dyn Output>,
    listeners: Vec<Arc<dyn DeviceListener>>,
    random: Random,
    muid: Muid,
    now: Duration,
    known: BTreeMap<Muid, Known>,
    profiles: ProfileHost,
    properties: Properties,
    subscriptions: Subscriptions,
    /// When the discoveries that may still be answered were sent.
    discoveries: Vec<Duration>,
    /// How many answers one device may send: one to each of `discoveries` at the last one.
    expected_replies: u32,
    /// MUIDs lost in a row, and when the last one was.
    lost_muids: (u32, Duration),
    /// Where outgoing messages are built.
    scratch: Vec<u8>,
}

impl fmt::Debug for Device {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Device")
            .field("muid", &self.muid)
            .field("options", &self.options)
            .field("devices", &self.known.len())
            .finish_non_exhaustive()
    }
}

impl Device {
    /// A device with a random MUID. It sends nothing yet.
    ///
    /// [`MidiCiError::ValueOutOfRange`] when an option has a value it does not allow.
    /// ```
    /// use syrp_midi_ci::{Device, DeviceOptions};
    /// let options = DeviceOptions { max_sysex_size: 100, ..Default::default() };
    /// assert!(Device::new(options, |_: u8, _: &[u8]| {}).is_err());
    /// ```
    pub fn new(options: DeviceOptions, output: impl Output + 'static) -> Result<Self, MidiCiError> {
        Self::with_random(options, output, Random::with_entropy())
    }

    /// Like [`new`](Self::new), with MUIDs from `random`, so that a test can repeat them.
    /// ```
    /// use syrp_maths::Random;
    /// use syrp_midi_ci::{Device, DeviceOptions, Muid};
    /// let null = |_: u8, _: &[u8]| {};
    /// let device = Device::with_random(DeviceOptions::default(), null, Random::new(1))?;
    /// assert_eq!(device.muid(), Muid::generate(&mut Random::new(1)));
    /// # Ok::<(), syrp_midi_ci::MidiCiError>(())
    /// ```
    pub fn with_random(
        options: DeviceOptions,
        output: impl Output + 'static,
        mut random: Random,
    ) -> Result<Self, MidiCiError> {
        options.check()?;
        Ok(Device {
            options,
            output: Box::new(output),
            listeners: Vec::new(),
            muid: Muid::generate(&mut random),
            random,
            now: Duration::ZERO,
            known: BTreeMap::new(),
            profiles: ProfileHost::new(),
            properties: Properties::new(),
            subscriptions: Subscriptions::default(),
            discoveries: Vec::new(),
            expected_replies: 1,
            lost_muids: (0, Duration::ZERO),
            scratch: Vec::new(),
        })
    }

    /// This device's MUID. It changes when another device turns out to use the same one.
    /// ```
    /// use syrp_midi_ci::{Device, DeviceOptions, Muid};
    /// let device = Device::new(DeviceOptions::default(), |_: u8, _: &[u8]| {})?;
    /// assert_ne!(device.muid(), Muid::BROADCAST);
    /// # Ok::<(), syrp_midi_ci::MidiCiError>(())
    /// ```
    #[must_use]
    pub fn muid(&self) -> Muid {
        self.muid
    }

    /// The options the device was made with.
    /// ```
    /// use syrp_midi_ci::{Device, DeviceOptions};
    /// let device = Device::new(DeviceOptions::default(), |_: u8, _: &[u8]| {})?;
    /// assert_eq!(device.options(), &DeviceOptions::default());
    /// # Ok::<(), syrp_midi_ci::MidiCiError>(())
    /// ```
    #[must_use]
    pub fn options(&self) -> &DeviceOptions {
        &self.options
    }

    /// The other devices found so far, in the order of their MUIDs.
    /// ```
    /// use syrp_midi_ci::{Device, DeviceOptions};
    /// let device = Device::new(DeviceOptions::default(), |_: u8, _: &[u8]| {})?;
    /// assert_eq!(device.devices().count(), 0);
    /// # Ok::<(), syrp_midi_ci::MidiCiError>(())
    /// ```
    #[doc(alias = "getDiscoveredMuids")]
    pub fn devices(&self) -> impl Iterator<Item = &DiscoveredDevice> {
        self.known.values().map(|known| &known.device)
    }

    /// What is known of the device with a MUID.
    /// ```
    /// use syrp_midi_ci::{Device, DeviceOptions, Muid};
    /// let device = Device::new(DeviceOptions::default(), |_: u8, _: &[u8]| {})?;
    /// assert_eq!(device.device(Muid::new(1)?), None);
    /// # Ok::<(), syrp_midi_ci::MidiCiError>(())
    /// ```
    #[doc(alias = "getDiscoveryInfoForMuid")]
    #[must_use]
    pub fn device(&self, muid: Muid) -> Option<&DiscoveredDevice> {
        self.known.get(&muid).map(|known| &known.device)
    }

    /// Adds a listener.
    /// ```
    /// use std::sync::Arc;
    /// use syrp_midi_ci::{Device, DeviceListener, DeviceOptions};
    /// struct Quiet;
    /// impl DeviceListener for Quiet {}
    /// let mut device = Device::new(DeviceOptions::default(), |_: u8, _: &[u8]| {})?;
    /// device.add_listener(Arc::new(Quiet));
    /// # Ok::<(), syrp_midi_ci::MidiCiError>(())
    /// ```
    pub fn add_listener(&mut self, listener: Arc<dyn DeviceListener>) {
        self.listeners.push(listener);
    }

    /// Removes a listener added earlier (compared by pointer). Returns whether it was found.
    /// ```
    /// use std::sync::Arc;
    /// use syrp_midi_ci::{Device, DeviceListener, DeviceOptions};
    /// struct Quiet;
    /// impl DeviceListener for Quiet {}
    /// let mut device = Device::new(DeviceOptions::default(), |_: u8, _: &[u8]| {})?;
    /// let listener: Arc<dyn DeviceListener> = Arc::new(Quiet);
    /// device.add_listener(listener.clone());
    /// assert!(device.remove_listener(&listener));
    /// assert!(!device.remove_listener(&listener));
    /// # Ok::<(), syrp_midi_ci::MidiCiError>(())
    /// ```
    pub fn remove_listener(&mut self, listener: &Arc<dyn DeviceListener>) -> bool {
        let before = self.listeners.len();
        self.listeners.retain(|l| !Arc::ptr_eq(l, listener));
        self.listeners.len() != before
    }

    /// Asks every device on the connection to introduce itself. This forgets the devices
    /// found before, and [`DeviceListener::device_added`] reports each one that answers.
    /// ```
    /// use std::time::Duration;
    /// use syrp_midi_ci::{Device, DeviceOptions, Message};
    /// let output = |_: u8, payload: &[u8]| {
    ///     let message = Message::parse(payload).unwrap().message;
    ///     assert!(matches!(message, Message::Discovery { .. } | Message::InvalidateMuid { .. }));
    /// };
    /// Device::new(DeviceOptions::default(), output)?.send_discovery(Duration::ZERO);
    /// # Ok::<(), syrp_midi_ci::MidiCiError>(())
    /// ```
    #[doc(alias = "sendDiscovery")]
    pub fn send_discovery(&mut self, now: Duration) {
        self.tick(now);
        for muid in std::mem::take(&mut self.known).into_keys() {
            self.notify(|l| l.device_removed(muid));
        }
        self.discoveries.push(self.now);
        self.expected_replies = u32::try_from(self.discoveries.len()).unwrap_or(u32::MAX);
        let message = Message::Discovery {
            info: self.options.info(),
            output_path_id: 0,
        };
        self.broadcast(self.options.group, ChannelInGroup::WHOLE_BLOCK, &message);
    }

    /// Asks a device about its UMP endpoint. `status` 0 asks for the product instance id, and
    /// the other values are reserved. [`DeviceListener::endpoint_received`] gets the answer.
    ///
    /// [`MidiCiError::UnknownDevice`] when no such device was found.
    /// ```
    /// use syrp_midi_ci::{Device, DeviceOptions, MidiCiError, Muid, PropertyCapabilities};
    /// let mut device = Device::new(DeviceOptions::default(), |_: u8, _: &[u8]| {})?;
    /// let result = device.send_endpoint_inquiry(Muid::new(1)?, 0);
    /// assert_eq!(result, Err(MidiCiError::UnknownDevice));
    /// # Ok::<(), MidiCiError>(())
    /// ```
    #[doc(alias = "sendEndpointInquiry")]
    pub fn send_endpoint_inquiry(&mut self, muid: Muid, status: u8) -> Result<(), MidiCiError> {
        let group = self.device(muid).ok_or(MidiCiError::UnknownDevice)?.group;
        let message = Message::EndpointInquiry { status };
        self.send(group, ChannelInGroup::WHOLE_BLOCK, muid, &message)
    }

    /// Moves time forward. Call it several times a second, also when nothing arrives. A time
    /// before the last one counts as the last one.
    /// ```
    /// use std::time::Duration;
    /// use syrp_midi_ci::{Device, DeviceOptions};
    /// let mut device = Device::new(DeviceOptions::default(), |_: u8, _: &[u8]| {})?;
    /// device.tick(Duration::from_millis(100));
    /// # Ok::<(), syrp_midi_ci::MidiCiError>(())
    /// ```
    pub fn tick(&mut self, now: Duration) {
        self.now = self.now.max(now);
        let now = self.now;
        self.discoveries
            .retain(|&sent| now - sent < DISCOVERY_TIMEOUT);
        self.tick_properties();
    }

    /// Handles one received SysEx payload, with or without its `0xF0` and `0xF7`, that
    /// arrived on a UMP group (0 to 15; 0 for a MIDI 1.0 connection).
    ///
    /// Messages for other devices are ignored. A message that this device cannot read or does
    /// not support is answered with a NAK. An error says why a payload could not be read; it
    /// needs no action. [`MidiCiError::NotMidiCi`] means that the payload is for someone else.
    /// ```
    /// use std::time::Duration;
    /// use syrp_midi_ci::{Device, DeviceOptions, MidiCiError};
    /// let mut device = Device::new(DeviceOptions::default(), |_: u8, _: &[u8]| {})?;
    /// let result = device.process_message(Duration::ZERO, 0, &[0x43, 1, 2]);
    /// assert_eq!(result, Err(MidiCiError::NotMidiCi));
    /// # Ok::<(), MidiCiError>(())
    /// ```
    #[doc(alias = "processMessage")]
    pub fn process_message(
        &mut self,
        now: Duration,
        group: u8,
        bytes: &[u8],
    ) -> Result<(), MidiCiError> {
        self.tick(now);
        if group >= 16 {
            return Err(MidiCiError::ValueOutOfRange);
        }
        let (header, sub_id, body) = split(bytes)?;
        let broadcast = header.destination == Muid::BROADCAST;
        if header.destination != self.muid && !broadcast {
            return Ok(());
        }
        let parsed = Message::parse(bytes);
        // A device that shares this one's MUID sends these with that MUID as the source, so
        // they come before the check for this device's own messages coming back.
        match parsed.as_ref().map(|parsed| &parsed.message) {
            Ok(&Message::InvalidateMuid { target }) => {
                self.muid_invalidated(target);
                return Ok(());
            }
            Ok(Message::Discovery { .. }) if header.source == self.muid => {
                self.collided();
                return Ok(());
            }
            _ => {}
        }
        if header.source == self.muid || header.source == Muid::BROADCAST {
            return Ok(());
        }
        let from = Sender {
            group,
            header,
            sub_id,
            body,
        };
        match parsed {
            Ok(parsed) => self.handle(&from, parsed.message),
            Err(error) => {
                // Only a discovery is an inquiry to everyone.
                if !broadcast || sub_id == 0x70 {
                    self.send_nak(
                        &from,
                        match error {
                            MidiCiError::UnsupportedVersion => nak::VERSION_NOT_SUPPORTED,
                            _ => nak::MALFORMED,
                        },
                    );
                }
                return Err(error);
            }
        }
        Ok(())
    }

    /// Handles a message from another device to this one or to everyone.
    fn handle(&mut self, from: &Sender<'_>, message: Message) {
        let muid = from.header.source;
        let Some(message) = self.handle_profile_report(from, message) else {
            return;
        };
        match message {
            Message::Discovery {
                info,
                output_path_id,
            } => {
                self.found(from, info, None, false);
                let reply = Message::DiscoveryReply {
                    info: self.options.info(),
                    output_path_id,
                    function_block: self.options.function_block,
                };
                self.reply(from, &reply);
            }
            // The rest of this match is only for messages sent to this device alone.
            _ if from.header.destination == Muid::BROADCAST => {}
            Message::DiscoveryReply {
                info,
                function_block,
                ..
            } => {
                let block = (function_block != 0x7F).then_some(function_block);
                self.found(from, info, block, true);
            }
            Message::EndpointInquiry { status: 0 }
                if !self.options.product_instance_id.is_empty() =>
            {
                let data = self.options.product_instance_id.clone().into_bytes();
                self.reply(from, &Message::EndpointReply { status: 0, data });
            }
            Message::EndpointInquiry { .. } => self.send_nak(from, nak::REFUSED),
            Message::EndpointReply { status, data } => {
                self.notify(|l| l.endpoint_received(muid, status, &data));
            }
            Message::Nak(ref nak) => {
                self.notify(|l| l.nak_received(muid, nak));
                self.property_acknowledged(from, &message);
            }
            Message::Ack(_) => self.property_acknowledged(from, &message),
            message => {
                let left = self.handle_profile_message(from, message);
                let left = left.and_then(|message| self.handle_property_message(from, message));
                if left.is_some() {
                    self.send_nak(from, nak::NOT_SUPPORTED);
                }
            }
        }
    }

    /// Remembers a device that sent a discovery or, if `reply`, answered one.
    fn found(&mut self, from: &Sender<'_>, info: DeviceInfo, block: Option<u8>, reply: bool) {
        let muid = from.header.source;
        let mut device = DiscoveredDevice {
            muid,
            info,
            version: from.header.version,
            group: from.group,
            function_block: block,
        };
        let Some(known) = self.known.get_mut(&muid) else {
            if self.known.len() < MAX_DEVICES {
                let replies = u32::from(reply);
                self.known.insert(
                    muid,
                    Known {
                        device,
                        replies,
                        profiles: ProfileStates::default(),
                        properties: None,
                        properties_asked: false,
                    },
                );
                self.notify(|l| l.device_added(&device));
            }
            return;
        };
        known.replies += u32::from(reply);
        if known.device.info.identity != info.identity || known.replies > self.expected_replies {
            // Two devices use this MUID. Both must choose a new one (M2-101-UM §5.9.2).
            let message = Message::InvalidateMuid { target: muid };
            self.broadcast(self.options.group, ChannelInGroup::WHOLE_BLOCK, &message);
            self.forget(muid);
            return;
        }
        if !reply {
            device.function_block = known.device.function_block;
        }
        let mut before = std::mem::replace(&mut known.device, device);
        // Learning the function block completes what is known. It is not a change.
        before.function_block = before.function_block.or(device.function_block);
        if before != device {
            self.notify(|l| l.device_changed(&device));
        }
    }

    fn forget(&mut self, muid: Muid) {
        self.lose_properties(Some(muid));
        if self.known.remove(&muid).is_some() {
            self.notify(|l| l.device_removed(muid));
        }
    }

    fn muid_invalidated(&mut self, target: Muid) {
        if target == self.muid {
            self.change_muid();
        } else {
            self.forget(target);
        }
    }

    /// Another device uses this device's MUID (M2-101-UM §5.9.1, option B).
    fn collided(&mut self) {
        let message = Message::InvalidateMuid { target: self.muid };
        self.broadcast(self.options.group, ChannelInGroup::WHOLE_BLOCK, &message);
        self.change_muid();
    }

    /// Takes a new MUID and introduces it with a discovery, unless that has just happened
    /// too often. On a connection that returns this device's own messages, every discovery
    /// looks like a collision, and this ends the loop.
    fn change_muid(&mut self) {
        self.lose_properties(None);
        let old = self.muid;
        while self.muid == old || self.known.contains_key(&self.muid) {
            self.muid = Muid::generate(&mut self.random);
        }
        let muid = self.muid;
        self.notify(|l| l.muid_changed(muid));
        let (lost, last) = self.lost_muids;
        let lost = if self.now - last < DISCOVERY_TIMEOUT {
            lost + 1
        } else {
            1
        };
        self.lost_muids = (lost, self.now);
        if lost <= MAX_REDISCOVERIES {
            self.send_discovery(self.now);
        }
    }

    fn notify(&self, event: impl Fn(&dyn DeviceListener)) {
        for listener in &self.listeners {
            event(&**listener);
        }
    }

    /// The largest SysEx message that may be sent to `muid`.
    fn send_limit(&self, muid: Muid) -> usize {
        // An unknown device that asks for profiles or properties must accept this much.
        let theirs = self
            .device(muid)
            .map_or(MIN_INITIATOR_SYSEX_SIZE, |device| {
                // Smaller values are not allowed, and no discovery could work with them.
                device.info.max_sysex_size.max(MIN_SYSEX_SIZE)
            });
        theirs.min(self.options.max_send_size) as usize
    }

    fn send(
        &mut self,
        group: u8,
        address: ChannelInGroup,
        destination: Muid,
        message: &Message,
    ) -> Result<(), MidiCiError> {
        let header = Header::new(address, self.muid, destination);
        self.scratch.clear();
        message.write(&header, &mut self.scratch)?;
        if self.scratch.len() + FRAMING > self.send_limit(destination) {
            return Err(MidiCiError::MessageTooLarge);
        }
        self.output.send(group, &self.scratch);
        Ok(())
    }

    /// Sends a small message of this device's own to everyone.
    fn broadcast(&mut self, group: u8, address: ChannelInGroup, message: &Message) {
        let sent = self.send(group, address, Muid::BROADCAST, message);
        debug_assert_eq!(sent, Ok(()), "the options were checked");
    }

    /// Answers a message, or refuses it if the answer is too large for the other device.
    fn reply(&mut self, from: &Sender<'_>, message: &Message) {
        let header = &from.header;
        if (self.send(from.group, header.address, header.source, message)).is_err() {
            self.send_nak(from, nak::REFUSED);
        }
    }

    /// Refuses a message, unless it is one that must not be answered.
    fn send_nak(&mut self, from: &Sender<'_>, status: u8) {
        if matches!(from.sub_id, 0x7D..=0x7F) {
            return;
        }
        let nak = Message::Nak(Acknowledgement {
            details: from.details(),
            ..Acknowledgement::new(from.sub_id, status, 0)
        });
        let header = &from.header;
        let sent = self.send(from.group, header.address, header.source, &nak);
        debug_assert_eq!(sent, Ok(()), "a NAK without text always fits");
    }
}

impl Drop for Device {
    fn drop(&mut self) {
        let message = Message::InvalidateMuid { target: self.muid };
        self.broadcast(self.options.group, ChannelInGroup::WHOLE_BLOCK, &message);
    }
}

/// A received message and where its answer goes.
struct Sender<'a> {
    group: u8,
    header: Header,
    sub_id: u8,
    body: &'a [u8],
}

impl Sender<'_> {
    /// What the message is about.
    fn address(&self) -> ChannelAddress {
        ChannelAddress::new(self.group, self.header.address).unwrap_or(ChannelAddress::BLOCK)
    }

    /// The details for a NAK about this message (M2-101-UM §5.11.3), as far as it has them.
    fn details(&self) -> [u8; 5] {
        let mut details = [0; 5];
        let len = match self.sub_id {
            0x22..=0x2F => 5, // the profile
            0x32..=0x3F => 1, // the request id
            _ => 0,
        };
        for (to, from) in details[..len].iter_mut().zip(self.body) {
            *to = *from;
        }
        details
    }
}
