// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! B4: hot-plug, from a change in the device list to the notifier.

use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use syrp_device_api::{DeviceChange, DeviceChangeNotifier, DeviceId};
use syrp_loop_api::{ManualLoop, MessageLoop as _};

use super::mock::{Mock, card, hint};
use crate::AlsaError;
use crate::device_type::DeviceType;
use crate::pcm::CardPcm;

struct Rig {
    mock: Mock,
    ty: DeviceType<Mock>,
    signal: Sender<()>,
    message_loop: ManualLoop,
    seen: Arc<Mutex<Vec<DeviceChange>>>,
}

impl Rig {
    fn new(cards: Vec<CardPcm>) -> Self {
        let mock = Mock::default();
        let (signal, watch) = channel();
        mock.world().cards = cards;
        mock.world().watch = Some(watch);
        let (message_loop, seen) = (ManualLoop::new(), Arc::new(Mutex::new(Vec::new())));
        let sink = Arc::clone(&seen);
        let notifier = DeviceChangeNotifier::new(message_loop.task_sender(), move |_, change| {
            sink.lock().unwrap().push(change.clone());
        });
        let ty = DeviceType::new(mock.clone());
        ty.set_change_notifier(Some(notifier)).unwrap();
        Rig {
            mock,
            ty,
            signal,
            message_loop,
            seen,
        }
    }

    /// Changes the cards, signals, and returns the first `count` changes reported.
    fn change(&self, cards: Vec<CardPcm>, count: usize) -> Vec<DeviceChange> {
        self.mock.world().cards = cards;
        // One card makes several files.
        for _ in 0..3 {
            self.signal.send(()).unwrap();
        }
        let end = Instant::now() + Duration::from_secs(10);
        loop {
            self.message_loop.run_until_idle().unwrap();
            let mut seen = self.seen.lock().unwrap();
            if seen.len() >= count {
                return std::mem::take(&mut *seen);
            }
            drop(seen);
            assert!(Instant::now() < end, "no change arrived");
            thread::sleep(Duration::from_millis(5));
        }
    }
}

fn id(text: &str) -> DeviceId {
    DeviceId::new(text)
}

#[test]
fn b4_cards_that_come_and_go_reach_the_notifier() {
    let rig = Rig::new(vec![card("PCH", 0, true)]);
    let both = vec![card("PCH", 0, true), card("USB", 0, true)];
    let added = DeviceChange::Added(id("hw:CARD=USB,DEV=0"));
    assert_eq!(rig.change(both, 1), [added]);
    // Losing the first card also changes the default, reported last.
    let removed = DeviceChange::Removed(id("hw:CARD=PCH,DEV=0"));
    let left = vec![card("USB", 0, true)];
    assert_eq!(rig.change(left, 2), [removed, DeviceChange::DefaultChanged]);
}

#[test]
fn b4_signals_without_a_list_change_are_silent() {
    let rig = Rig::new(vec![card("PCH", 0, true)]);
    rig.mock.world().hints = vec![hint("null", "")];
    let same = rig.change(vec![card("PCH", 0, true)], 0);
    assert!(same.is_empty());
    let more = rig.change(vec![card("PCH", 0, true), card("PCH", 1, true)], 1);
    assert_eq!(more, [DeviceChange::Added(id("hw:CARD=PCH,DEV=1"))]);
}

#[test]
fn b4_removing_the_notifier_stops_the_watch() {
    let rig = Rig::new(Vec::new());
    rig.ty.set_change_notifier(None).unwrap();
    assert!(rig.signal.send(()).is_err(), "the watch is gone");
    // The mock has only one watch to give.
    let notifier = DeviceChangeNotifier::new(rig.message_loop.task_sender(), |_, _| {});
    let failed = rig.ty.set_change_notifier(Some(notifier));
    assert_eq!(failed, Err(AlsaError::ListFailed { errno: -22 }));
}
