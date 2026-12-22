// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! WP-2.3-11 B7 on real machines, where real-time scheduling is expected to work. Run with
//! `cargo test -p syrp-audio-workgroup --test device_lab -- --ignored`.

use syrp_audio_workgroup::{
    RealtimeRequest, SchedulingGrant, promote_current_thread, spawn_audio_worker,
};

fn assert_granted(grant: SchedulingGrant) {
    println!("grant: {grant}");
    assert!(grant.is_realtime(), "{grant}");
    let expected = match grant {
        SchedulingGrant::Fifo { .. } | SchedulingGrant::RtKit { .. } => cfg!(target_os = "linux"),
        SchedulingGrant::TimeConstraint => cfg!(target_vendor = "apple"),
        SchedulingGrant::Mmcss { .. } => cfg!(windows),
        _ => false,
    };
    assert!(expected, "{grant} on this OS");
}

#[test]
#[ignore = "device-lab"]
fn b7_lab_this_machine_grants_realtime_scheduling() {
    let request = RealtimeRequest::for_audio(48_000.0, 128).unwrap();
    let for_worker = request.clone();
    std::thread::spawn(move || {
        assert_granted(promote_current_thread(&request).unwrap().grant());
    })
    .join()
    .unwrap();
    let (_worker, grant) = spawn_audio_worker("b7-lab", for_worker, |_| {}).unwrap();
    assert_granted(grant);
}

/// Joins the workgroup of the default output device's IO thread.
#[cfg(target_os = "macos")]
#[test]
#[ignore = "device-lab"]
fn b7_lab_a_real_devices_workgroup_can_be_joined() {
    use std::ffi::c_void;

    use syrp_audio_workgroup::AudioWorkgroup;

    /// `AudioObjectPropertyAddress`: selector, scope and element.
    #[repr(C)]
    struct Address(u32, u32, u32);

    // SAFETY: matches <CoreAudio/AudioHardware.h>; OSStatus is a 32-bit integer.
    #[link(name = "CoreAudio", kind = "framework")]
    unsafe extern "C" {
        fn AudioObjectGetPropertyData(
            object: u32,
            address: *const Address,
            qualifier_size: u32,
            qualifier: *const c_void,
            size: *mut u32,
            data: *mut c_void,
        ) -> i32;
    }

    /// # Safety
    /// The property's value is a plain `T`.
    unsafe fn property<T: Default>(object: u32, selector: &[u8; 4]) -> T {
        let address = Address(
            u32::from_be_bytes(*selector),
            u32::from_be_bytes(*b"glob"),
            0,
        );
        let mut value = T::default();
        let mut size = u32::try_from(size_of::<T>()).unwrap();
        // SAFETY: `address`, `size` and `value` outlive the call; `size` is `value`'s size.
        let status = unsafe {
            AudioObjectGetPropertyData(
                object,
                &address,
                0,
                std::ptr::null(),
                &mut size,
                (&raw mut value).cast(),
            )
        };
        assert_eq!(status, 0, "{}", String::from_utf8_lossy(selector));
        value
    }

    // SAFETY: the default output device ('dOut' of the system object, 1) is a 32-bit id.
    let device: u32 = unsafe { property(1, b"dOut") };
    assert_ne!(device, 0, "no output device");
    // SAFETY: the IO thread's workgroup ('oswg') is an object pointer, read as an integer.
    let raw: usize = unsafe { property(device, b"oswg") };
    // SAFETY: `raw` is null or a live workgroup that the call returned with a reference, which
    // the test keeps for good.
    let workgroup = unsafe { AudioWorkgroup::from_raw(raw as *mut c_void) };
    assert!(workgroup.is_valid());
    println!("recommended threads: {}", workgroup.max_parallel_threads());
    assert!(workgroup.max_parallel_threads() >= 1);
    let request = RealtimeRequest::for_audio(48_000.0, 128)
        .unwrap()
        .with_workgroup(workgroup);
    std::thread::spawn(move || {
        let promotion = promote_current_thread(&request).unwrap();
        assert_granted(promotion.grant());
        assert!(promotion.in_workgroup());
    })
    .join()
    .unwrap();
}
