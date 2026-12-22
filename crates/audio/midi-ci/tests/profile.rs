// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! B5: profiles.

mod common;

use std::time::Duration;

use common::{Station, options, pump};
use syrp_midi_ci::profile::{
    EnablementRequest, ProfileAtAddress, ProfileDelegate, SupportedAndActive,
};
use syrp_midi_ci::{
    ChannelAddress, ChannelInGroup, DeviceFeatures, Header, Message, MidiCiError, Muid, Profile,
};

const NOW: Duration = Duration::ZERO;
const PIANO: Profile = Profile([1, 0, 0, 0, 0]);
const ORGAN: Profile = Profile([2, 0, 0, 0, 0]);

fn channel(number: u8) -> ChannelAddress {
    ChannelAddress::new(0, ChannelInGroup::channel(number).unwrap()).unwrap()
}

fn at(profile: Profile, address: ChannelAddress) -> ProfileAtAddress {
    ProfileAtAddress { profile, address }
}

fn state(supported: u16, active: u16) -> SupportedAndActive {
    SupportedAndActive { supported, active }
}

/// An initiator and a responder that know each other. The responder supports profiles.
fn pair() -> (Station, Station) {
    let mut a = Station::new(options(1), 1);
    let mut with_profiles = options(2);
    with_profiles.features = DeviceFeatures::PROFILES;
    let mut b = Station::new(with_profiles, 2);
    a.device.send_discovery(NOW);
    pump(NOW, &mut [&mut a, &mut b]);
    a.events.take();
    b.events.take();
    (a, b)
}

/// Sends what is waiting and returns the messages.
fn exchange(a: &mut Station, b: &mut Station) -> Vec<Message> {
    let log = pump(NOW, &mut [a, b]);
    log.into_iter().map(|parsed| parsed.message).collect()
}

#[test]
fn b5_an_inquiry_lists_the_profiles_of_one_address() {
    let (mut a, mut b) = pair();
    let block = ChannelAddress::BLOCK;
    b.device.add_profile(at(PIANO, channel(1)), 4).unwrap();
    b.device.add_profile(at(ORGAN, channel(1)), 1).unwrap();
    b.device.add_profile(at(ORGAN, block), 1).unwrap();
    let on = at(PIANO, channel(1));
    b.device.set_profile_enablement(on, 3).unwrap();
    exchange(&mut a, &mut b);
    a.events.take();

    let id = b.muid();
    for address in [channel(1), channel(2), block] {
        a.device.send_profile_inquiry(id, address).unwrap();
    }
    let log = exchange(&mut a, &mut b);
    let reply = |enabled: &[Profile], disabled: &[Profile]| Message::ProfileInquiryReply {
        enabled: enabled.to_vec(),
        disabled: disabled.to_vec(),
    };
    // An address without profiles gets an empty list, not a NAK.
    let replies = [
        reply(&[PIANO], &[ORGAN]),
        reply(&[], &[]),
        reply(&[], &[ORGAN]),
    ];
    assert_eq!(log[3..], replies);
    let id = id.get();
    let heard = [0, 1, 0x7F].map(|place| format!("profiles {id} {place:#x}"));
    assert_eq!(a.events.take(), heard);

    let seen = a.device.remote_profiles(b.muid()).unwrap();
    assert_eq!(seen.at(channel(1)).active().collect::<Vec<_>>(), [PIANO]);
    assert_eq!(seen.at(channel(1)).inactive().collect::<Vec<_>>(), [ORGAN]);
    // The report said 3 channels before, and the reply has no number.
    assert_eq!(seen.at(channel(1)).get(PIANO), state(3, 3));
    let places: Vec<_> = seen.iter().map(|(address, _)| address).collect();
    assert_eq!(places, [channel(1), block]);
}

#[test]
fn b5_a_device_turns_a_profile_on_and_off() {
    let (mut a, mut b) = pair();
    let id = b.muid();
    let piano = at(PIANO, channel(3));
    b.device.add_profile(piano, 4).unwrap();
    for (asked, given) in [(2, 2), (9, 4)] {
        a.device.request_profile_on(id, piano, asked).unwrap();
        let log = exchange(&mut a, &mut b);
        let enabled = Message::ProfileEnabled {
            profile: PIANO,
            channels: given,
        };
        assert_eq!(log[1], enabled);
        assert_eq!(b.device.profile_host().state(piano), state(4, given));
        let seen = a.device.remote_profiles(id).unwrap().at(channel(3));
        assert_eq!(seen.get(PIANO).active, given);
    }
    a.device.request_profile_off(id, piano).unwrap();
    let log = exchange(&mut a, &mut b);
    let disabled = Message::ProfileDisabled {
        profile: PIANO,
        channels: 4,
    };
    assert_eq!(log[1], disabled);
    assert!(!b.device.profile_host().state(piano).is_active());
    let heard = ["profile 1 on 2", "profile 1 on 4", "profile 1 on 0"];
    assert_eq!(a.events.take(), heard);
}

#[test]
fn b5_whole_blocks_and_version_1_have_no_channel_count() {
    let (mut a, mut b) = pair();
    let id = b.muid();
    let organ = at(ORGAN, ChannelAddress::BLOCK);
    b.device.add_profile(organ, 1).unwrap();
    a.device.request_profile_on(id, organ, 7).unwrap();
    let on = Message::ProfileOn {
        profile: ORGAN,
        channels: 0,
    };
    let enabled = Message::ProfileEnabled {
        profile: ORGAN,
        channels: 0,
    };
    assert_eq!(exchange(&mut a, &mut b), [on.clone(), enabled]);
    assert_eq!(b.device.profile_host().state(organ), state(1, 1));

    // A version 1 device cannot name a number, and gets one channel.
    let piano = at(PIANO, channel(1));
    b.device.add_profile(piano, 4).unwrap();
    let mut header = Header::new(channel(1).channel(), a.muid(), id);
    header.version = 1;
    let mut bytes = Vec::new();
    let on = Message::ProfileOn {
        profile: PIANO,
        channels: 0,
    };
    on.write(&header, &mut bytes).unwrap();
    b.device.process_message(NOW, 0, &bytes).unwrap();
    assert_eq!(b.device.profile_host().state(piano), state(4, 1));
}

/// Grants two channels at most, never turns the organ off, and knows one detail.
struct Picky;
impl ProfileDelegate for Picky {
    fn enablement_requested(&mut self, request: &EnablementRequest) -> u16 {
        match request.at.profile {
            ORGAN => request.state.active,
            _ => request.channels.min(2),
        }
    }
    fn details(&mut self, at: ProfileAtAddress, target: u8) -> Option<Vec<u8>> {
        (target == 0x40).then(|| vec![at.profile.0[0], 9])
    }
}

#[test]
fn b5_the_delegate_decides_and_the_result_is_reported() {
    let (mut a, mut b) = pair();
    let id = b.muid();
    let (piano, organ) = (at(PIANO, channel(1)), at(ORGAN, channel(1)));
    b.device.set_profile_delegate(Box::new(Picky));
    b.device.add_profile(piano, 8).unwrap();
    b.device.add_profile(organ, 1).unwrap();
    a.device.request_profile_on(id, piano, 5).unwrap();
    a.device.request_profile_on(id, organ, 1).unwrap(); // stays off
    exchange(&mut a, &mut b);
    b.device.set_profile_enablement(organ, 1).unwrap();
    a.device.request_profile_off(id, organ).unwrap(); // stays on
    exchange(&mut a, &mut b);
    let heard = [
        "profile 1 on 2",
        "profile 2 on 0",
        "profile 2 on 1",
        "profile 2 on 1",
    ];
    assert_eq!(a.events.take(), heard);

    a.device
        .send_profile_details_inquiry(id, piano, 0x40)
        .unwrap();
    a.device
        .send_profile_details_inquiry(id, piano, 0x41)
        .unwrap();
    a.device
        .send_profile_specific_data(id, piano, &[5])
        .unwrap();
    let peer = a.muid();
    b.device
        .send_profile_specific_data(peer, piano, &[6])
        .unwrap();
    exchange(&mut a, &mut b);
    let refused = format!("nak {} 0x28 0x0", id.get());
    let mut heard = a.events.take();
    heard.sort();
    assert_eq!(
        heard,
        [&refused, "profile 1 data [6]", "profile 1 detail 64 [1, 9]"]
    );
    assert_eq!(b.events.take(), ["profile 1 data [5]"]);
}

#[test]
fn b5_profiles_that_are_not_there_get_a_nak() {
    let (mut a, mut b) = pair();
    let id = b.muid();
    b.device.add_profile(at(PIANO, channel(1)), 1).unwrap();
    let elsewhere = at(PIANO, channel(2));
    a.device.request_profile_on(id, elsewhere, 1).unwrap();
    a.device.request_profile_off(id, elsewhere).unwrap();
    a.device
        .send_profile_details_inquiry(id, elsewhere, 0)
        .unwrap();
    let log = exchange(&mut a, &mut b);
    for (message, sub_id) in log[3..].iter().zip([0x22, 0x23, 0x28]) {
        let Message::Nak(nak) = message else {
            panic!("{message:?}")
        };
        let facts = (nak.original_sub_id, nak.status, nak.details);
        assert_eq!(facts, (sub_id, 0x04, PIANO.0));
    }
    // A device without the feature does not know the message at all.
    let peer = a.muid();
    b.device
        .send_profile_inquiry(peer, ChannelAddress::BLOCK)
        .unwrap();
    exchange(&mut a, &mut b);
    assert_eq!(b.events.take(), [format!("nak {} 0x20 0x1", peer.get())]);
}

#[test]
fn b5_changes_are_reported_in_the_order_of_the_specification() {
    let (mut a, mut b) = pair();
    let id = b.muid();
    let (piano, organ) = (at(PIANO, channel(1)), at(ORGAN, channel(1)));
    // Nobody has asked for the profiles yet, so nobody needs to know.
    b.device.add_profile(piano, 4).unwrap();
    assert!(b.device.remove_profile(piano));
    assert!(b.sent().is_empty());

    a.device.send_profile_inquiry(id, channel(1)).unwrap();
    exchange(&mut a, &mut b);
    a.events.take();
    b.device.add_profile(piano, 4).unwrap();
    b.device.add_profile(organ, 1).unwrap();
    b.device.set_profile_enablement(piano, 4).unwrap();
    b.device.set_profile_enablement(piano, 4).unwrap(); // no change, no report
    b.device.add_profile(piano, 3).unwrap(); // gives up a channel
    assert!(b.device.remove_profile(piano));
    assert!(!b.device.remove_profile(piano));
    let log = pump(NOW, &mut [&mut a, &mut b]);
    assert!(log.iter().all(|p| p.header.destination == Muid::BROADCAST));
    let heard = [
        "profile 1 exists true",
        "profile 2 exists true",
        "profile 1 on 4",
        "profile 1 on 3",
        "profile 1 on 0",
        "profile 1 exists false",
    ];
    assert_eq!(a.events.take(), heard);
    let seen = a.device.remote_profiles(id).unwrap().at(channel(1));
    assert_eq!(seen.iter().collect::<Vec<_>>(), [(ORGAN, state(1, 0))]);
}

#[test]
fn b5_bad_calls_are_coded_errors() {
    let (mut a, mut b) = pair();
    let last = ChannelInGroup::channel(16).unwrap();
    let end = at(PIANO, ChannelAddress::new(15, last).unwrap());
    let (first, block) = (at(PIANO, channel(1)), at(PIANO, ChannelAddress::BLOCK));
    let range = Err(MidiCiError::ValueOutOfRange);
    assert_eq!(b.device.add_profile(end, 2), range);
    assert_eq!(b.device.add_profile(first, 257), range);
    assert_eq!(b.device.add_profile(first, 0), range);
    assert_eq!(b.device.add_profile(block, 2), range);
    assert_eq!(
        b.device.add_profile(at(Profile([0x80; 5]), channel(1)), 1),
        range
    );
    assert_eq!(b.device.add_profile(end, 1), Ok(()));
    assert_eq!(b.device.add_profile(first, 256), Ok(()));
    let unknown = b.device.set_profile_enablement(block, 1);
    assert_eq!(unknown, Err(MidiCiError::UnknownProfile));
    let disabled = a.device.add_profile(first, 1);
    assert_eq!(disabled, Err(MidiCiError::FeatureDisabled));
    let large = a
        .device
        .send_profile_specific_data(b.muid(), first, &[0; 5000]);
    assert_eq!(large, Err(MidiCiError::MessageTooLarge));
}

/// 1024 for each device. More are not remembered.
#[test]
fn b5_reported_profiles_are_limited_syrp_choice() {
    let (mut a, mut b) = pair();
    for number in 0..1100u16 {
        let [low, high] = [number % 128, number / 128].map(|n| u8::try_from(n).unwrap());
        let profile = Profile([low, high, 0, 0, 0]);
        let header = Header::new(channel(1).channel(), b.muid(), Muid::BROADCAST);
        let mut bytes = Vec::new();
        Message::ProfileAdded { profile }
            .write(&header, &mut bytes)
            .unwrap();
        a.device.process_message(NOW, 0, &bytes).unwrap();
    }
    let seen = a.device.remote_profiles(b.muid()).unwrap();
    assert_eq!(seen.at(channel(1)).iter().count(), 1024);
    // They are gone with the device.
    let id = b.muid();
    b.device.send_discovery(NOW);
    a.device.send_discovery(NOW);
    exchange(&mut a, &mut b);
    assert_eq!(a.device.remote_profiles(id).unwrap().iter().count(), 0);
}
