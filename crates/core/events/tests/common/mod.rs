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

/// Checks a firing count: exactly `exact` on virtual time, within `loose` on real time.
pub fn assert_count<D: Driver>(got: usize, exact: usize, loose: std::ops::RangeInclusive<usize>) {
    if D::EXACT {
        assert_eq!(got, exact);
    } else {
        assert!(loose.contains(&got), "{got} firings, expected {loose:?}");
    }
}
