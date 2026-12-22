// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! Devices on one shared connection, with scripted time.
#![allow(dead_code, reason = "each test file uses only a part")]

pub mod property;

use std::sync::{Arc, Mutex};
use std::time::Duration;

use syrp_maths::Random;
use syrp_midi_ci::profile::ProfileAtAddress;
use syrp_midi_ci::property::PropertySubscriptionHeader;
use syrp_midi_ci::subscription::SubscriptionKey;
use syrp_midi_ci::{
    Acknowledgement, ChannelAddress, Device, DeviceIdentity, DeviceListener, DeviceOptions,
    DiscoveredDevice, Message, Muid, Parsed,
};

/// What a device sent: the group and the payload.
type Wire = Arc<Mutex<Vec<(u8, Vec<u8>)>>>;

/// Remembers what a device reported, as text that is easy to compare.
#[derive(Default)]
pub struct Events(Mutex<Vec<String>>);

impl Events {
    fn push(&self, event: String) {
        self.0.lock().unwrap().push(event);
    }

    pub fn take(&self) -> Vec<String> {
        std::mem::take(&mut self.0.lock().unwrap())
    }
}

impl DeviceListener for Events {
    fn device_added(&self, device: &DiscoveredDevice) {
        self.push(format!("added {}", device.muid.get()));
    }
    fn device_removed(&self, muid: Muid) {
        self.push(format!("removed {}", muid.get()));
    }
    fn device_changed(&self, device: &DiscoveredDevice) {
        self.push(format!("changed {}", device.muid.get()));
    }
    fn muid_changed(&self, _: Muid) {
        self.push("new muid".into());
    }
    fn endpoint_received(&self, muid: Muid, status: u8, data: &[u8]) {
        let text = String::from_utf8_lossy(data);
        self.push(format!("endpoint {} {status} {text}", muid.get()));
    }
    fn profiles_received(&self, muid: Muid, address: ChannelAddress) {
        let place = address.channel().device_id();
        self.push(format!("profiles {} {place:#x}", muid.get()));
    }
    fn profile_presence_changed(&self, _: Muid, at: ProfileAtAddress, exists: bool) {
        self.push(format!("profile {} exists {exists}", at.profile.0[0]));
    }
    fn profile_enablement_changed(&self, _: Muid, at: ProfileAtAddress, channels: u16) {
        self.push(format!("profile {} on {channels}", at.profile.0[0]));
    }
    fn profile_details_received(&self, _: Muid, at: ProfileAtAddress, target: u8, data: &[u8]) {
        self.push(format!(
            "profile {} detail {target} {data:?}",
            at.profile.0[0]
        ));
    }
    fn profile_data_received(&self, _: Muid, at: ProfileAtAddress, data: &[u8]) {
        self.push(format!("profile {} data {data:?}", at.profile.0[0]));
    }
    fn subscription_changed(&self, _: SubscriptionKey, id: Option<&str>) {
        self.push(format!("subscription {}", id.unwrap_or("ended")));
    }
    fn subscription_data_received(
        &self,
        _: SubscriptionKey,
        header: &PropertySubscriptionHeader,
        data: &[u8],
    ) {
        let text = String::from_utf8_lossy(data);
        self.push(format!("{} {text}", header.command.name()));
    }
    fn nak_received(&self, muid: Muid, nak: &Acknowledgement) {
        let (about, status) = (nak.original_sub_id, nak.status);
        self.push(format!("nak {} {about:#x} {status:#x}", muid.get()));
    }
}

/// A device, what it sent and what it reported.
pub struct Station {
    pub device: Device,
    wire: Wire,
    pub events: Arc<Events>,
}

impl Station {
    /// A device whose MUIDs come from `seed`: the same seed gives the same MUIDs.
    pub fn new(options: DeviceOptions, seed: u64) -> Self {
        let wire = Wire::default();
        let output = {
            let wire = wire.clone();
            move |group: u8, payload: &[u8]| {
                wire.lock().unwrap().push((group, payload.to_vec()));
            }
        };
        let mut device = Device::with_random(options, output, Random::new(seed)).unwrap();
        let events = Arc::new(Events::default());
        device.add_listener(events.clone());
        Station {
            device,
            wire,
            events,
        }
    }

    pub fn muid(&self) -> Muid {
        self.device.muid()
    }

    /// The wire itself, which outlives the device.
    pub fn wire(&self) -> Wire {
        self.wire.clone()
    }

    /// Takes the raw messages sent since the last call.
    pub fn sent(&self) -> Vec<(u8, Vec<u8>)> {
        std::mem::take(&mut self.wire.lock().unwrap())
    }

    /// The same, parsed.
    pub fn messages(&self) -> Vec<Parsed> {
        let sent = self.sent();
        (sent.iter().map(|(_, bytes)| Message::parse(bytes).unwrap())).collect()
    }
}

/// Options with a test identity whose model number is `model`.
pub fn options(model: u8) -> DeviceOptions {
    DeviceOptions {
        identity: DeviceIdentity {
            manufacturer: [0x7D, 0, 0],
            model: [model, 0],
            ..Default::default()
        },
        ..Default::default()
    }
}

/// Delivers everything that any station sends to all the others, until nobody sends. Returns
/// the messages in order.
pub fn pump(now: Duration, stations: &mut [&mut Station]) -> Vec<Parsed> {
    let mut log = Vec::new();
    loop {
        let sent: Vec<_> = (stations.iter().enumerate())
            .flat_map(|(from, s)| s.sent().into_iter().map(move |m| (from, m)))
            .collect();
        if sent.is_empty() {
            return log;
        }
        for (from, (group, bytes)) in sent {
            log.push(Message::parse(&bytes).unwrap());
            assert!(log.len() < 10_000, "the devices never stop talking");
            for (to, station) in stations.iter_mut().enumerate() {
                if to != from {
                    station.device.process_message(now, group, &bytes).unwrap();
                }
            }
        }
    }
}
