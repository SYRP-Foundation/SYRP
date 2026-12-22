// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! WP-2.3-11 B6 on every OS: worker threads and following a workgroup. `apple_workgroup.rs`
//! has the tests with real workgroups.

use std::sync::mpsc;
use std::time::Duration;

use syrp_audio_workgroup::{
    AudioWorkgroup, AudioWorkgroupContext, Diagnostic, RealtimeRequest, spawn_audio_worker,
};
use syrp_loop_api::ManualLoop;
use syrp_thread::{RealtimeOptions, Stopped, current_thread_id, current_thread_name};

const LONG: Duration = Duration::from_secs(10);

#[test]
fn b6_worker_runs_named_and_reports_its_grant() {
    let (tx, rx) = mpsc::channel();
    let request = RealtimeRequest::for_audio(48_000.0, 480).unwrap();
    let (worker, grant) = spawn_audio_worker("b6-worker", request, move |ctx| {
        tx.send((current_thread_id(), current_thread_name()))
            .unwrap();
        while !ctx.thread_should_exit() {
            ctx.wait(None);
        }
    })
    .unwrap();
    println!("grant: {grant}");
    let (id, name) = rx.recv_timeout(LONG).unwrap();
    assert_eq!(id, worker.id());
    assert_eq!(name.as_deref(), Some("b6-worker"));
    assert_eq!(worker.stop(LONG), Ok(Stopped::Finished));
}

#[test]
fn b6_a_bad_request_never_runs_the_body() {
    let (tx, rx) = mpsc::channel::<()>();
    let options = RealtimeOptions::new().with_processing_period(Duration::ZERO);
    let request = RealtimeRequest::new(options);
    let e = spawn_audio_worker("b6-bad", request, move |_| tx.send(()).unwrap()).unwrap_err();
    assert_eq!(e.code().as_str(), "SYRP-THREAD-0103");
    // The body's sender is gone without a message.
    assert_eq!(
        rx.recv_timeout(LONG),
        Err(mpsc::RecvTimeoutError::Disconnected)
    );
}

#[test]
fn b6_setting_an_equal_workgroup_is_not_a_change() {
    let context = AudioWorkgroupContext::new(AudioWorkgroup::default());
    let mut membership = context.subscribe().membership();
    assert!(membership.refresh().unwrap());
    ManualLoop::new().with_token(|mt| {
        assert!(!context.set_workgroup(mt, AudioWorkgroup::default()));
        assert_eq!(context.workgroup(mt), AudioWorkgroup::default());
    });
    assert!(!membership.refresh().unwrap());
}

#[test]
fn b6_a_membership_outlives_its_context() {
    let context = AudioWorkgroupContext::new(AudioWorkgroup::default());
    let subscription = context.subscribe();
    drop(context);
    let mut membership = subscription.membership();
    assert!(membership.refresh().unwrap());
    assert!(!membership.is_attached());
}
