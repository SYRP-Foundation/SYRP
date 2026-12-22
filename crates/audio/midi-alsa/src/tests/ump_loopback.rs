// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! B5: two virtual UMP endpoints on a real sequencer. Skips with a message where there is no
//! sequencer or no UMP support, unless `SYRP_REQUIRE_ALSA_UMP` is set.

use std::sync::mpsc::channel;
use std::time::Duration;

use syrp_device_api::MidiDeviceType;
use syrp_midi::{MidiMessage, SysExStatus, UmpPacket};

use super::ump::packets;
use crate::{
    AlsaMidiDeviceType, AlsaMidiError, UmpDeviceIdentity, UmpDirection, UmpEndpointDetails,
    UmpFunctionBlock,
};

const WAIT: Duration = Duration::from_secs(10);

#[test]
fn b5_virtual_ump_endpoints_exchange_packets_unchanged() {
    let details = UmpEndpointDetails::new()
        .with_product_instance_id("SN-1")
        .with_identity(UmpDeviceIdentity::new(
            [0x7D, 1, 2],
            0x1234,
            0x0567,
            [1, 2, 3, 4],
        ))
        .with_function_block(UmpFunctionBlock::new("Main", 0, 2))
        .with_function_block(UmpFunctionBlock::new("In", 3, 1).with_direction(UmpDirection::Input));
    let (tx, rx) = channel::<(UmpPacket, f64)>();
    let made = AlsaMidiDeviceType::new("Syrp UMP").and_then(|midi| {
        let a = midi.create_virtual_ump_endpoint("Syrp A", &details, Box::new(|_, _| {}))?;
        let callback = Box::new(move |p: &UmpPacket, t| {
            let _ = tx.send((*p, t));
        });
        let b = midi.create_virtual_ump_endpoint("Syrp B", &details, callback)?;
        Ok((midi, a, b))
    });
    let (midi, mut a, b) = match made {
        Err(error @ (AlsaMidiError::Open { .. } | AlsaMidiError::UmpUnsupported))
            if std::env::var_os("SYRP_REQUIRE_ALSA_UMP").is_none() =>
        {
            eprintln!("skipped: {error}");
            return;
        }
        made => made.unwrap(),
    };
    assert_eq!(a.info().id().as_str(), "alsa-ump:Syrp A/SN-1");
    assert_eq!(a.info().details(), Some(&details));

    // Through the whole endpoint: every packet, on a group with a port, one without, and none.
    b.connect_from(&a, 0);
    let mut sent = packets();
    sent.push(UmpPacket::midi2_note_on(1, 2, 3, 4, 0, 0).unwrap());
    sent.push(UmpPacket::midi2_note_on(9, 2, 3, 4, 0, 0).unwrap());
    let mut last = 0.0;
    for _ in 0..100 {
        sent.iter().for_each(|p| a.send(p).unwrap());
        for packet in &sent {
            let (got, time) = rx.recv_timeout(WAIT).unwrap();
            assert_eq!(got, *packet);
            assert!(time >= last && time > 0.0);
            last = time;
        }
    }
    // Through the port of group 2 as well: its packets now come twice, others once.
    b.connect_from(&a, 2);
    a.send(&sent[10]).unwrap();
    a.send(&sent[4]).unwrap();
    let got: Vec<_> = (0..3).map(|_| rx.recv_timeout(WAIT).unwrap().0).collect();
    assert_eq!(got, [sent[10], sent[10], sent[4]]);

    // Programs without UMP see a port for each group.
    let outputs = midi.outputs();
    let names: Vec<_> = outputs.iter().map(|d| d.id().as_str()).collect();
    println!("{names:?}");
    let group2 = outputs
        .iter()
        .filter(|d| d.id().as_str().contains("Syrp B/"))
        .nth(1)
        .unwrap();
    let mut output = midi.open_output(group2.id()).unwrap();
    output
        .send(&MidiMessage::note_on(3, 60, 100).unwrap())
        .unwrap();
    output
        .send(&MidiMessage::sysex(&[1, 2, 3, 4, 5, 6, 7]).unwrap())
        .unwrap();
    let got: Vec<_> = (0..3).map(|_| rx.recv_timeout(WAIT).unwrap().0).collect();
    assert_eq!(
        got,
        [
            UmpPacket::midi1_channel_voice(1, 0x92, 60, 100).unwrap(),
            UmpPacket::sysex7(1, SysExStatus::Start, &[1, 2, 3, 4, 5, 6]).unwrap(),
            UmpPacket::sysex7(1, SysExStatus::End, &[7]).unwrap(),
        ]
    );
    drop(a);
    assert!(rx.recv_timeout(Duration::from_millis(50)).is_err());
}
