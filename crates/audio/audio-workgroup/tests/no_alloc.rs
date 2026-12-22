// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! WP-2.3-11 B7: nothing allocates after creation. In debug builds the guard aborts the
//! process on an allocation or a free inside `no_alloc`.

use syrp_audio_workgroup::{
    AudioWorkgroup, AudioWorkgroupContext, RealtimeRequest, promote_current_thread,
};
use syrp_rt::no_alloc;

#[global_allocator]
static ALLOC: syrp_rt::GuardedAllocator = syrp_rt::GuardedAllocator;

#[test]
fn b7_workgroup_clones_and_tokens_do_not_allocate() {
    let workgroup = AudioWorkgroup::default();
    let token = workgroup.join().unwrap();
    no_alloc(|| {
        let copy = workgroup.clone();
        assert!(copy == workgroup && !copy.is_valid());
        assert!(!token.is_attached());
        drop(token);
    });
}

#[test]
fn b7_a_promotion_does_not_allocate_until_and_when_it_is_undone() {
    std::thread::spawn(|| {
        let request = RealtimeRequest::for_audio(48_000.0, 480).unwrap();
        let promotion = promote_current_thread(&request).unwrap();
        no_alloc(|| {
            let _ = promotion.grant().is_realtime();
            assert!(!promotion.in_workgroup());
            drop(promotion);
        });
    })
    .join()
    .unwrap();
}

#[test]
fn b7_an_unchanged_membership_does_not_allocate() {
    let context = AudioWorkgroupContext::new(AudioWorkgroup::default());
    let mut membership = context.subscribe().membership();
    membership.refresh().unwrap();
    no_alloc(|| assert!(!membership.refresh().unwrap()));
}

/// The same with a real workgroup.
#[cfg(target_os = "macos")]
#[test]
fn b7_a_joined_token_does_not_allocate() {
    use std::ffi::{c_char, c_void};

    // SAFETY: matches <AudioToolbox/AudioWorkInterval.h>; `os_clockid_t` is a 32-bit enum.
    #[link(name = "AudioToolbox", kind = "framework")]
    unsafe extern "C" {
        fn AudioWorkIntervalCreate(n: *const c_char, clock: u32, a: *mut c_void) -> *mut c_void;
    }

    std::thread::spawn(|| {
        // SAFETY: a null name and null attributes are documented as allowed; 32 is
        // OS_CLOCK_MACH_ABSOLUTE_TIME. The test keeps the creation reference for good.
        let raw = unsafe { AudioWorkIntervalCreate(std::ptr::null(), 32, std::ptr::null_mut()) };
        // SAFETY: `raw` is null or the live object just created.
        let workgroup = unsafe { AudioWorkgroup::from_raw(raw) };
        assert!(workgroup.is_valid());
        let request = RealtimeRequest::for_audio(48_000.0, 480).unwrap();
        let promotion = promote_current_thread(&request).unwrap();
        let token = workgroup.join().unwrap();
        no_alloc(|| {
            let copy = workgroup.clone();
            assert!(token.is_attached());
            drop(token);
            drop(copy);
        });
        drop(promotion);
    })
    .join()
    .unwrap();
}
