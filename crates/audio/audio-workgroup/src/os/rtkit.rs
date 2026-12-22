// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! Asking rtkit for real-time scheduling: the decisions, apart from D-Bus, so that they are
//! tested on every OS. `rtkit_bus` has the real client.

use crate::RtKitFailure;

/// The nice level to ask for when real-time scheduling is refused: the level of
/// `syrp_thread::Priority::Highest`.
const HIGH_PRIORITY_NICE: i32 = -10;

/// What rtkit offers, and the one process limit it checks.
pub(super) trait RtKitBus {
    /// The `MaxRealtimePriority` property.
    fn max_realtime_priority(&mut self) -> Result<i32, RtKitFailure>;
    /// The `RTTimeUSecMax` property, in µs.
    fn rttime_usec_max(&mut self) -> Result<i64, RtKitFailure>;
    /// The `MinNiceLevel` property.
    fn min_nice_level(&mut self) -> Result<i32, RtKitFailure>;
    /// Lowers this process's `RLIMIT_RTTIME` to at most `usec`. A lower limit stays.
    fn limit_rttime(&mut self, usec: u64) -> Result<(), RtKitFailure>;
    fn make_thread_realtime(&mut self, tid: u64, priority: u32) -> Result<(), RtKitFailure>;
    fn make_thread_high_priority(&mut self, tid: u64, nice: i32) -> Result<(), RtKitFailure>;
}

/// What rtkit did for a thread.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Outcome {
    Realtime { priority: i32 },
    HighPriority { nice: i32, why: RtKitFailure },
    Refused(RtKitFailure),
}

/// Asks for real-time scheduling for thread `tid` at `priority` or rtkit's maximum if lower;
/// failing that, for a raised nice level.
pub(super) fn request(bus: &mut impl RtKitBus, tid: u64, priority: i32) -> Outcome {
    let why = match realtime(bus, tid, priority) {
        Ok(priority) => return Outcome::Realtime { priority },
        // Nobody is there to ask for the nice level either, or nobody who answers.
        Err(why @ (RtKitFailure::Unavailable | RtKitFailure::NoAnswer)) => {
            return Outcome::Refused(why);
        }
        Err(why) => why,
    };
    let nice = bus
        .min_nice_level()
        .map_or(HIGH_PRIORITY_NICE, |min| min.max(HIGH_PRIORITY_NICE));
    match bus.make_thread_high_priority(tid, nice) {
        Ok(()) => Outcome::HighPriority { nice, why },
        Err(_) => Outcome::Refused(why),
    }
}

fn realtime(bus: &mut impl RtKitBus, tid: u64, priority: i32) -> Result<i32, RtKitFailure> {
    let max = bus.max_realtime_priority()?;
    let priority = priority.min(max);
    let wire_priority = u32::try_from(priority)
        .ok()
        .filter(|p| *p > 0)
        .ok_or(RtKitFailure::Failed)?;
    let usec = u64::try_from(bus.rttime_usec_max()?).map_err(|_| RtKitFailure::Failed)?;
    // Before the request: rtkit turns down a process without this limit.
    bus.limit_rttime(usec)?;
    bus.make_thread_realtime(tid, wire_priority)?;
    Ok(priority)
}

#[cfg(test)]
mod tests {
    use super::*;

    const TID: u64 = 4242;

    /// A scripted rtkit that records the calls that change something.
    struct Mock {
        max_priority: Result<i32, RtKitFailure>,
        rttime: Result<i64, RtKitFailure>,
        min_nice: Result<i32, RtKitFailure>,
        limit: Result<(), RtKitFailure>,
        realtime: Result<(), RtKitFailure>,
        high: Result<(), RtKitFailure>,
        calls: Vec<String>,
    }

    /// The defaults of a stock rtkit that grants everything.
    fn stock() -> Mock {
        Mock {
            max_priority: Ok(20),
            rttime: Ok(200_000),
            min_nice: Ok(-15),
            limit: Ok(()),
            realtime: Ok(()),
            high: Ok(()),
            calls: Vec::new(),
        }
    }

    impl RtKitBus for Mock {
        fn max_realtime_priority(&mut self) -> Result<i32, RtKitFailure> {
            self.max_priority
        }
        fn rttime_usec_max(&mut self) -> Result<i64, RtKitFailure> {
            self.rttime
        }
        fn min_nice_level(&mut self) -> Result<i32, RtKitFailure> {
            self.min_nice
        }
        fn limit_rttime(&mut self, usec: u64) -> Result<(), RtKitFailure> {
            self.calls.push(format!("limit {usec}"));
            self.limit
        }
        fn make_thread_realtime(&mut self, tid: u64, p: u32) -> Result<(), RtKitFailure> {
            self.calls.push(format!("realtime {tid} {p}"));
            self.realtime
        }
        fn make_thread_high_priority(&mut self, tid: u64, n: i32) -> Result<(), RtKitFailure> {
            self.calls.push(format!("high {tid} {n}"));
            self.high
        }
    }

    #[test]
    fn b4_the_limit_is_set_before_a_clamped_request() {
        let mut bus = stock();
        let outcome = request(&mut bus, TID, 40);
        assert_eq!(outcome, Outcome::Realtime { priority: 20 });
        assert_eq!(bus.calls, ["limit 200000", "realtime 4242 20"]);
    }

    #[test]
    fn b4_a_priority_below_the_maximum_is_kept() {
        let mut bus = stock();
        let outcome = request(&mut bus, TID, 8);
        assert_eq!(outcome, Outcome::Realtime { priority: 8 });
    }

    #[test]
    fn b4_a_refusal_falls_back_to_high_priority() {
        let mut bus = stock();
        bus.realtime = Err(RtKitFailure::Denied);
        let why = RtKitFailure::Denied;
        let outcome = request(&mut bus, TID, 40);
        assert_eq!(outcome, Outcome::HighPriority { nice: -10, why });
        assert_eq!(bus.calls.last().unwrap(), "high 4242 -10");
    }

    #[test]
    fn b4_the_nice_level_respects_rtkits_minimum() {
        let why = RtKitFailure::Denied;
        for (min_nice, nice) in [(Ok(-5), -5), (Err(RtKitFailure::Failed), -10)] {
            let mut bus = stock();
            (bus.realtime, bus.min_nice) = (Err(why), min_nice);
            let outcome = request(&mut bus, TID, 40);
            assert_eq!(outcome, Outcome::HighPriority { nice, why });
        }
    }

    #[test]
    fn b4_both_refused_reports_the_realtime_reason() {
        let mut bus = stock();
        bus.realtime = Err(RtKitFailure::Denied);
        bus.high = Err(RtKitFailure::Failed);
        let outcome = request(&mut bus, TID, 40);
        assert_eq!(outcome, Outcome::Refused(RtKitFailure::Denied));
    }

    #[test]
    fn b4_an_absent_or_hung_rtkit_is_asked_nothing_more() {
        for why in [RtKitFailure::Unavailable, RtKitFailure::NoAnswer] {
            let mut bus = stock();
            bus.max_priority = Err(why);
            assert_eq!(request(&mut bus, TID, 40), Outcome::Refused(why));
            assert!(bus.calls.is_empty());
        }
    }

    #[test]
    fn b4_without_the_limit_no_realtime_request_is_made() {
        let mut bus = stock();
        bus.limit = Err(RtKitFailure::LimitRefused);
        let why = RtKitFailure::LimitRefused;
        let outcome = request(&mut bus, TID, 40);
        assert_eq!(outcome, Outcome::HighPriority { nice: -10, why });
        assert_eq!(bus.calls, ["limit 200000", "high 4242 -10"]);
    }

    #[test]
    fn b4_nonsense_properties_are_a_failure() {
        let why = RtKitFailure::Failed;
        for (max_priority, rttime) in [(0, 200_000), (-3, 200_000), (20, -1)] {
            let mut bus = stock();
            (bus.max_priority, bus.rttime) = (Ok(max_priority), Ok(rttime));
            let outcome = request(&mut bus, TID, 40);
            assert_eq!(outcome, Outcome::HighPriority { nice: -10, why });
            assert_eq!(bus.calls, ["high 4242 -10"]);
        }
    }
}
