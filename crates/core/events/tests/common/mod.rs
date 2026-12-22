// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! The driver trait every generic suite runs on: `ManualLoop` (virtual time, exact counts) and
//! `EventLoop` (real time, loose bounds). Shared by `conformance.rs` and `timers.rs`.
#![allow(dead_code)] // each test binary uses a different part

use std::time::Duration;

use syrp_events::EventLoop;
use syrp_loop_api::{ManualLoop, MessageLoop, MessageThread};

pub fn ms(n: u64) -> Duration {
    Duration::from_millis(n)
}

/// What a suite needs from a loop beyond the contract.
pub trait Driver: MessageLoop + Sized + 'static {
    /// Whether time is virtual, so counts can be asserted exactly.
    const EXACT: bool;
    fn create() -> Self;
    /// Loop time on the clock its timers use.
    fn clock(&self) -> Duration;
    /// Runs posted tasks, and the tasks they post, until none are left.
    fn settle(&self);
    /// Lets `d` pass, firing timers and running tasks.
    fn pass_time(&self, d: Duration);
    /// Runs `f` with a message-thread token.
    fn token<R>(&self, f: impl FnOnce(&MessageThread<'_>) -> R) -> R;
}

impl Driver for ManualLoop {
    const EXACT: bool = true;
    fn create() -> Self {
        ManualLoop::new()
    }
    fn clock(&self) -> Duration {
        self.now()
    }
    fn settle(&self) {
        self.run_until_idle().unwrap();
    }
    fn pass_time(&self, d: Duration) {
        self.advance(d);
        self.settle();
    }
    fn token<R>(&self, f: impl FnOnce(&MessageThread<'_>) -> R) -> R {
        self.with_token(f)
    }
}

impl Driver for EventLoop {
    const EXACT: bool = false;
    fn create() -> Self {
        EventLoop::new().unwrap()
    }
    fn clock(&self) -> Duration {
        self.now()
    }
    fn settle(&self) {
        while self.dispatch_pending() > 0 {}
    }
    fn pass_time(&self, d: Duration) {
        self.run_for(d);
    }
    fn token<R>(&self, f: impl FnOnce(&MessageThread<'_>) -> R) -> R {
        self.with_token(f)
    }
}

/// Checks the firings of a timer with `period` while `elapsed` loop time passed: exactly
/// `elapsed / period` on virtual time; on real time at least one and at most one per period
/// (late timers fire once and keep their phase), measured on the loop's own clock.
pub fn assert_count<D: Driver>(got: usize, period: Duration, elapsed: Duration) {
    let periods = (elapsed.as_nanos() / period.as_nanos()) as usize;
    if D::EXACT {
        assert_eq!(got, periods);
    } else {
        assert!(
            (1..=periods + 1).contains(&got),
            "{got} firings in {elapsed:?}"
        );
    }
}
