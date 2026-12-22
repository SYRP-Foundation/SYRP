// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! WP-2.3-11 B1 and B2 on every OS: empty workgroups and codes.

use syrp_audio_workgroup::{AudioWorkgroup, Diagnostic, WorkgroupError};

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
    assert_eq!(ours, 3);
    for n in 100..103 {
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
