// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! B4: the parts of virtual devices that need no service.

use std::ptr::null_mut;
use std::sync::mpsc::channel;

use super::super::details::{bytes, from_septets};
use super::*;

/// The arguments of an event, as Windows passes them.
#[implement(IMidiMessageReceivedEventArgs)]
struct Args([u32; 4], u8);

impl IWinRt_Impl for Args_Impl {
    unsafe fn GetIids(&self) -> HRESULT {
        E_FAIL
    }
    unsafe fn GetRuntimeClassName(&self) -> HRESULT {
        E_FAIL
    }
    unsafe fn GetTrustLevel(&self) -> HRESULT {
        E_FAIL
    }
}

impl IMidiMessageReceivedEventArgs_Impl for Args_Impl {
    unsafe fn get_Timestamp(&self, ticks: *mut u64) -> HRESULT {
        // SAFETY: the caller passes a writable pointer.
        unsafe { *ticks = 25 };
        HRESULT(0)
    }
    unsafe fn get_PacketType(&self) -> HRESULT {
        E_FAIL
    }
    unsafe fn get_MessageType(&self) -> HRESULT {
        E_FAIL
    }
    unsafe fn PeekFirstWord(&self) -> HRESULT {
        E_FAIL
    }
    unsafe fn GetMessagePacket(&self) -> HRESULT {
        E_FAIL
    }
    unsafe fn FillWords(
        &self,
        w0: *mut u32,
        w1: *mut u32,
        w2: *mut u32,
        w3: *mut u32,
        count: *mut u8,
    ) -> HRESULT {
        // SAFETY: the caller passes writable pointers.
        unsafe {
            [*w0, *w1, *w2, *w3] = self.0;
            *count = self.1;
        }
        HRESULT(0)
    }
}

#[test]
fn b4_a_virtual_device_receives_each_packet_with_its_length() {
    let (tx, rx) = channel();
    let received: IMessageReceivedHandler = Received {
        sink: Arc::new(move |words, seconds| tx.send((words.to_vec(), seconds)).unwrap()),
        ticks_per_second: 10.0,
    }
    .into();
    for count in [1, 2, 4] {
        let args: IMidiMessageReceivedEventArgs = Args([1, 2, 3, 4], count).into();
        // SAFETY: `args` lives through the call.
        assert!(unsafe { received.Invoke(null_mut(), args.as_raw()) }.is_ok());
    }
    let want = [(vec![1], 2.5), (vec![1, 2], 2.5), (vec![1, 2, 3, 4], 2.5)];
    assert_eq!(rx.try_iter().collect::<Vec<_>>(), want);
    // SAFETY: the handler checks for null.
    let refused = unsafe { received.Invoke(null_mut(), null_mut()) };
    assert_eq!(refused, E_POINTER);
}

#[test]
fn b4_a_configuration_request_is_answered_with_the_endpoints_protocol() {
    let words = |protocol| configuration_notice(protocol).unwrap().words().to_vec();
    assert_eq!(words(UmpProtocol::Midi1), [0xF006_0100, 0, 0, 0]);
    assert_eq!(words(UmpProtocol::Midi2), [0xF006_0200, 0, 0, 0]);
}

#[test]
fn b4_identity_numbers_split_into_seven_bit_halves() {
    for value in [0, 1, 0x7F, 0x80, 0x3FFF] {
        let [lsb, msb] = septets(value);
        assert!(lsb < 0x80 && msb < 0x80);
        assert_eq!(from_septets(lsb, msb), value);
    }
    assert_eq!(septets(0x81), [1, 1]);
}

#[test]
fn b4_returned_byte_arrays_may_be_short_or_absent() {
    use windows_sys::Win32::System::Com::CoTaskMemAlloc;
    let array = |source: &'static [u8]| {
        bytes::<3>("test", move |len, data| {
            // SAFETY: both pointers are writable, and the memory is as long as `source`.
            unsafe {
                let memory = CoTaskMemAlloc(source.len()).cast::<u8>();
                assert!(!memory.is_null());
                memory.copy_from_nonoverlapping(source.as_ptr(), source.len());
                *len = u32::try_from(source.len()).unwrap();
                *data = memory;
            }
            HRESULT(0)
        })
    };
    assert_eq!(array(&[1, 2, 3, 4]), Ok([1, 2, 3]));
    assert_eq!(array(&[1]), Ok([1, 0, 0]));
    assert_eq!(bytes("test", |_, _| HRESULT(0)), Ok([0; 2]));
    assert!(bytes::<1>("test", |_, _| E_FAIL).is_err());
}
