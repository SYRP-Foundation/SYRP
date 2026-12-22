// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! WP-2.3-11 B1, B2, B5 and B6 against real `os_workgroup` objects. They come from the public
//! `AudioWorkIntervalCreate`, so no audio device is needed.
#![cfg(target_os = "macos")]

use std::ffi::{c_char, c_void};
use std::time::Duration;

use syrp_audio_workgroup::{
    AudioWorkgroup, AudioWorkgroupContext, RealtimeRequest, WorkgroupError, WorkgroupToken,
    spawn_audio_worker,
};
use syrp_loop_api::ManualLoop;
use syrp_thread::{RealtimeOptions, promote_current_thread};

/// `OS_CLOCK_MACH_ABSOLUTE_TIME` from <os/clock.h>.
const MACH_ABSOLUTE_TIME: u32 = 32;

// SAFETY: matches <AudioToolbox/AudioWorkInterval.h>; `os_clockid_t` is a 32-bit enum.
#[link(name = "AudioToolbox", kind = "framework")]
unsafe extern "C" {
    fn AudioWorkIntervalCreate(name: *const c_char, clock: u32, attr: *mut c_void) -> *mut c_void;
}

// SAFETY: match <os/workgroup_object.h> and <os/object.h>.
unsafe extern "C" {
    fn os_workgroup_cancel(workgroup: *mut c_void);
    fn os_release(object: *mut c_void);
}

/// A new workgroup and its raw pointer, which stays valid while the handle lives.
fn new_workgroup() -> (AudioWorkgroup, *mut c_void) {
    // SAFETY: the name is NUL-terminated and null attributes are documented as allowed.
    let raw = unsafe {
        AudioWorkIntervalCreate(
            c"syrp-test".as_ptr(),
            MACH_ABSOLUTE_TIME,
            std::ptr::null_mut(),
        )
    };
    assert!(!raw.is_null());
    // SAFETY: `raw` is live: we hold the reference that creating it returned.
    let workgroup = unsafe { AudioWorkgroup::from_raw(raw) };
    // SAFETY: gives back the creation reference; `workgroup` holds its own.
    unsafe { os_release(raw) };
    (workgroup, raw)
}

/// Runs `f` on a new thread that has the time-constraint policy, as audio threads do.
fn on_a_realtime_thread(f: impl FnOnce() + Send + 'static) {
    std::thread::spawn(|| {
        let options = RealtimeOptions::new().with_processing_period(Duration::from_millis(10));
        let _guard = promote_current_thread(&options).unwrap();
        f();
    })
    .join()
    .unwrap();
}

#[test]
fn b1_handles_share_and_compare_by_object() {
    let (a, raw) = new_workgroup();
    let (b, _) = new_workgroup();
    // SAFETY: `a` keeps the object alive.
    let same = unsafe { AudioWorkgroup::from_raw(raw) };
    assert!(a.is_valid() && a == same && a == a.clone() && a != b);
    assert_ne!(a, AudioWorkgroup::default());
    drop(a);
    assert!(same.max_parallel_threads() >= 1);
}

#[test]
fn b1_null_is_an_empty_workgroup() {
    // SAFETY: null is allowed.
    let none = unsafe { AudioWorkgroup::from_raw(std::ptr::null_mut()) };
    assert_eq!(none, AudioWorkgroup::default());
}

#[test]
fn b2_join_and_leave_on_the_joining_thread() {
    on_a_realtime_thread(|| {
        let (workgroup, _) = new_workgroup();
        let token = workgroup.join().unwrap();
        assert!(token.is_attached());
        token.leave();
        // Leaving worked if the thread can join again, here through a moved token.
        let tokens: Vec<WorkgroupToken> = vec![workgroup.join().unwrap()];
        drop(tokens);
        drop(workgroup.join().unwrap());
    });
}

#[test]
fn b2_joining_twice_keeps_the_first_token() {
    on_a_realtime_thread(|| {
        let (workgroup, _) = new_workgroup();
        let (other, _) = new_workgroup();
        let token = workgroup.join().unwrap();
        assert_eq!(workgroup.join().unwrap_err(), WorkgroupError::AlreadyJoined);
        assert_eq!(other.join().unwrap_err(), WorkgroupError::AlreadyJoined);
        assert!(token.is_attached());
        drop(token);
        drop(other.join().unwrap());
    });
}

#[test]
fn b2_a_token_outlives_its_handle() {
    on_a_realtime_thread(|| {
        let (workgroup, _) = new_workgroup();
        let token = workgroup.join().unwrap();
        drop(workgroup);
        drop(token);
    });
}

#[test]
fn b2_a_cancelled_workgroup_refuses_new_threads() {
    on_a_realtime_thread(|| {
        let (workgroup, raw) = new_workgroup();
        let token = workgroup.join().unwrap();
        // SAFETY: `workgroup` keeps the object alive.
        unsafe { os_workgroup_cancel(raw) };
        drop(token); // leaving is still allowed
        assert_eq!(workgroup.join().unwrap_err(), WorkgroupError::Cancelled);
    });
}

#[test]
fn b5_promotion_joins_the_workgroup_and_drop_leaves_it() {
    std::thread::spawn(|| {
        let (workgroup, _) = new_workgroup();
        let request = RealtimeRequest::for_audio(48_000.0, 480)
            .unwrap()
            .with_workgroup(workgroup.clone());
        let promotion = syrp_audio_workgroup::promote_current_thread(&request).unwrap();
        assert!(promotion.in_workgroup());
        assert_eq!(
            syrp_audio_workgroup::promote_current_thread(&request).unwrap_err(),
            WorkgroupError::AlreadyJoined
        );
        assert!(promotion.in_workgroup());
        drop(promotion);
        let again = syrp_audio_workgroup::promote_current_thread(&request).unwrap();
        assert!(again.in_workgroup());
    })
    .join()
    .unwrap();
}

#[test]
fn b6_a_worker_joins_its_requests_workgroup() {
    let (workgroup, raw) = new_workgroup();
    let request = RealtimeRequest::for_audio(48_000.0, 480)
        .unwrap()
        .with_workgroup(workgroup.clone());
    let (tx, rx) = std::sync::mpsc::channel();
    let again = workgroup.clone();
    let (worker, grant) = spawn_audio_worker("b6-join", request.clone(), move |_| {
        tx.send(again.join().map(drop)).unwrap();
    })
    .unwrap();
    assert!(grant.is_realtime());
    assert_eq!(rx.recv().unwrap(), Err(WorkgroupError::AlreadyJoined));
    drop(worker);
    // SAFETY: `workgroup` keeps the object alive.
    unsafe { os_workgroup_cancel(raw) };
    let e = spawn_audio_worker("b6-cancelled", request, |_| panic!("must not run")).unwrap_err();
    assert_eq!(e, WorkgroupError::Cancelled);
}

#[test]
fn b6_a_membership_follows_the_current_workgroup() {
    on_a_realtime_thread(|| {
        let (first, raw) = new_workgroup();
        let (second, _) = new_workgroup();
        let context = AudioWorkgroupContext::new(first.clone());
        let set =
            |w: AudioWorkgroup| ManualLoop::new().with_token(|mt| context.set_workgroup(mt, w));
        let mut membership = context.subscribe().membership();
        assert!(membership.refresh().unwrap() && membership.is_attached());
        assert!(set(second.clone()));
        assert!(
            membership.is_attached(),
            "it stays in the old one until it refreshes"
        );
        assert!(membership.refresh().unwrap() && membership.is_attached());
        assert_eq!(first.join().unwrap_err(), WorkgroupError::AlreadyJoined);
        // An empty workgroup means leaving.
        assert!(set(AudioWorkgroup::default()));
        assert!(membership.refresh().unwrap() && !membership.is_attached());
        drop(first.join().unwrap());
        // A cancelled one is reported once, and the next change is followed again.
        // SAFETY: `first` keeps the object alive.
        unsafe { os_workgroup_cancel(raw) };
        assert!(set(first));
        assert_eq!(membership.refresh(), Err(WorkgroupError::Cancelled));
        assert_eq!(membership.refresh(), Ok(false));
        assert!(set(second));
        assert!(membership.refresh().unwrap() && membership.is_attached());
    });
}
