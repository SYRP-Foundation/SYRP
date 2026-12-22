// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! B3: the COM objects that the service calls, called here through their interfaces.

use std::ptr::null;
use std::sync::mpsc::channel;

use super::*;

#[test]
fn b3_the_receiver_passes_packets_on_and_contains_panics() {
    let (tx, rx) = channel();
    let receiver: IMidiEndpointConnectionMessagesReceivedCallback = Receiver {
        sink: Arc::new(move |words, seconds| {
            tx.send((words.to_vec(), seconds)).unwrap();
            assert!(words.len() > 1, "a panic in the sink");
        }),
        ticks_per_second: 10.0,
    }
    .into();
    let id = GUID::zeroed();
    let packet = [0x4090_3C00, 0x8000_0000];
    // SAFETY: `packet` has as many words as each call says.
    unsafe {
        assert!(
            receiver
                .MessagesReceived(id, id, 25, 2, packet.as_ptr())
                .is_ok()
        );
        assert!(
            receiver
                .MessagesReceived(id, id, 30, 1, packet.as_ptr())
                .is_ok()
        );
        assert_eq!(receiver.MessagesReceived(id, id, 0, 1, null()), E_POINTER);
    }
    let got: Vec<_> = rx.try_iter().collect();
    assert_eq!(got, [(packet.to_vec(), 2.5), (vec![packet[0]], 3.0)]);
}

#[test]
fn b3_every_watcher_event_signals_until_the_signal_is_taken() {
    let (tx, rx) = channel();
    let signal: ChangeSignal = Box::new(move || tx.send(()).unwrap());
    let signal = Arc::new(Mutex::new(Some(signal)));
    let added: IAddedHandler = Changed(Arc::clone(&signal)).into();
    let removed: IRemovedHandler = query(&added).unwrap();
    let updated: IUpdatedHandler = query(&added).unwrap();
    assert!(Agile::new(added.clone()).is_ok(), "any thread may call it");
    let fire = || {
        // SAFETY: the handler ignores its arguments.
        unsafe {
            assert!(added.Invoke(null_mut(), null_mut()).is_ok());
            assert!(removed.Invoke(null_mut(), null_mut()).is_ok());
            assert!(updated.Invoke(null_mut(), null_mut()).is_ok());
        }
    };
    fire();
    assert_eq!(rx.try_iter().count(), 3);
    *lock(&signal) = None;
    fire();
    assert!(rx.recv().is_err(), "the sender is gone");
}
