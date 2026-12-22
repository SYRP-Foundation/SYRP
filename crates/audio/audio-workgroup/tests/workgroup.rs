// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! WP-2.3-11 B1 to B3 on every OS: empty workgroups, codes, requests and grants.

use std::time::Duration;

use syrp_audio_workgroup::{
    AudioWorkgroup, Diagnostic, RealtimeRequest, SchedulingGrant, WorkgroupError,
    promote_current_thread,
};
use syrp_thread::RealtimeOptions;

fn code(e: WorkgroupError) -> String {
    e.code().as_str().to_owned()
}

#[test]
fn b1_default_workgroup_is_empty() {
    fn is_shareable<T: Clone + Send + Sync>(_: &T) {}
    let empty = AudioWorkgroup::default();
    is_shareable(&empty);
    assert!(!empty.is_valid());
    assert_eq!(empty, empty.clone());
    assert_eq!(format!("{empty:?}"), "AudioWorkgroup(empty)");
}

#[test]
fn b1_empty_workgroup_recommends_zero_threads_syrp_choice() {
    assert_eq!(AudioWorkgroup::default().max_parallel_threads(), 0);
}

#[test]
fn b1_every_code_is_catalogued() {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../../errors/thread.toml");
    let catalogue = std::fs::read_to_string(path).unwrap();
    let ours = catalogue.matches("code = \"SYRP-THREAD-01").count();
    assert_eq!(ours, 4);
    for n in 100..104 {
        assert!(catalogue.contains(&format!("code = \"SYRP-THREAD-{n:04}\"")));
    }
    for e in [WorkgroupError::AlreadyJoined, WorkgroupError::Cancelled] {
        assert!(e.to_string().starts_with(e.code().as_str()));
        assert!(e.hint().is_some());
    }
}

#[test]
fn b2_joining_an_empty_workgroup_is_a_no_op() {
    let empty = AudioWorkgroup::default();
    let first = empty.join().unwrap();
    let second = empty.join().unwrap(); // nothing was joined, so this is not a double join
    assert!(!first.is_attached() && !second.is_attached());
    first.leave();
    drop(second);
}

#[test]
fn b3_for_audio_derives_period_and_work_time() {
    let request = RealtimeRequest::for_audio(44_100.0, 441).unwrap();
    let options = request.options();
    assert_eq!(options.processing_period(), Some(Duration::from_millis(10)));
    assert_eq!(options.expected_work_time(), Some(Duration::from_millis(5)));
    assert_eq!(options.priority(), RealtimeOptions::new().priority());
}

#[test]
fn b3_for_audio_rejects_impossible_streams() {
    for rate in [
        0.0,
        -48_000.0,
        f64::NAN,
        f64::INFINITY,
        f64::MIN_POSITIVE,
        1e12,
    ] {
        let e = RealtimeRequest::for_audio(rate, 1).unwrap_err();
        assert_eq!(code(e), "SYRP-THREAD-0103", "{rate}");
    }
    let e = RealtimeRequest::for_audio(48_000.0, 0).unwrap_err();
    assert_eq!(code(e), "SYRP-THREAD-0103");
}

#[test]
fn b3_inconsistent_options_are_refused_with_a_code() {
    let (zero, ms) = (Duration::ZERO, Duration::from_millis(1));
    let new = RealtimeOptions::new;
    for options in [
        new().with_processing_period(zero),
        new().with_expected_work_time(zero),
        new()
            .with_processing_period(ms)
            .with_expected_work_time(ms * 2),
    ] {
        let e = promote_current_thread(&RealtimeRequest::new(options)).unwrap_err();
        assert_eq!(code(e), "SYRP-THREAD-0103");
    }
}

/// CI runners usually refuse real-time scheduling, so this accepts a grant or a refusal that
/// says why; the platform modules' unit tests check what a grant changes.
#[test]
fn b3_a_running_thread_is_promoted_or_told_why_not() {
    std::thread::spawn(|| {
        let request = RealtimeRequest::for_audio(48_000.0, 480).unwrap();
        let promotion = promote_current_thread(&request).unwrap();
        assert!(!promotion.in_workgroup());
        match promotion.grant() {
            SchedulingGrant::Refused(why) => {
                assert!(!promotion.grant().is_realtime());
                assert!(why.os_error().is_some(), "{why}");
            }
            SchedulingGrant::HighPriority { .. } => assert!(!promotion.grant().is_realtime()),
            grant => assert!(grant.is_realtime()),
        }
        println!("grant: {}", promotion.grant());
    })
    .join()
    .unwrap();
}

#[test]
fn b5_an_empty_workgroup_in_a_request_is_ignored_syrp_choice() {
    let request = RealtimeRequest::for_audio(48_000.0, 480)
        .unwrap()
        .with_workgroup(AudioWorkgroup::default());
    let promotion = promote_current_thread(&request).unwrap();
    assert!(!promotion.in_workgroup());
}
