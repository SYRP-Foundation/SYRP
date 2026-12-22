// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! Linux and Android: `SCHED_FIFO` for the calling thread.
//!
//! `syrp_thread::promote_current_thread` is not used here: it clears `SCHED_RESET_ON_FORK`,
//! which the kernel refuses without a privilege, and it lowers a higher real-time priority.
//!
//! The scheduler calls go through `syscall`: thread id 0 is the calling thread, the kernel's
//! `sched_param` is one `int`, and musl's `sched_*` wrappers always fail with `ENOSYS`.

use std::ffi::c_int;

use syrp_thread::RealtimeOptions;

use super::last_error;
use crate::SchedulingGrant;

/// A thread's policy, without flags, and static priority.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Scheduling {
    policy: c_int,
    /// `SCHED_RESET_ON_FORK` or 0. Clearing it needs a privilege, so it is always carried over.
    flags: c_int,
    priority: c_int,
}

impl Scheduling {
    fn current() -> Result<Self, Option<i32>> {
        // SAFETY: sched_getscheduler takes one integer; 0 names the calling thread.
        let raw = unsafe { libc::syscall(libc::SYS_sched_getscheduler, 0) };
        if raw < 0 {
            return Err(last_error());
        }
        let raw = raw as c_int;
        let mut priority: c_int = 0;
        // SAFETY: `priority` is a valid, aligned, writable int, which is the whole of the
        // kernel's `struct sched_param`, and it outlives the call.
        let r = unsafe { libc::syscall(libc::SYS_sched_getparam, 0, &raw mut priority) };
        if r < 0 {
            return Err(last_error());
        }
        Ok(Self {
            policy: raw & !libc::SCHED_RESET_ON_FORK,
            flags: raw & libc::SCHED_RESET_ON_FORK,
            priority,
        })
    }

    fn apply(self) -> Result<(), Option<i32>> {
        let policy = self.policy | self.flags;
        let priority = self.priority;
        // SAFETY: as in `current`; the kernel only reads `priority`.
        let r =
            unsafe { libc::syscall(libc::SYS_sched_setscheduler, 0, policy, &raw const priority) };
        if r < 0 { Err(last_error()) } else { Ok(()) }
    }

    /// The grant this scheduling amounts to, if it is a real-time one.
    fn grant(self) -> Option<SchedulingGrant> {
        let priority = self.priority;
        match self.policy {
            libc::SCHED_FIFO => Some(SchedulingGrant::Fifo { priority }),
            libc::SCHED_RR => Some(SchedulingGrant::RoundRobin { priority }),
            _ => None,
        }
    }
}

/// Puts the calling thread's previous scheduling back on drop.
#[derive(Debug)]
pub(crate) struct Restore(Scheduling);

impl Drop for Restore {
    fn drop(&mut self) {
        let flags = Scheduling::current().map_or(self.0.flags, |now| now.flags);
        let previous = Scheduling { flags, ..self.0 };
        if previous.apply().is_err() {
            // The previous policy may need a privilege the process has since lost; the
            // ordinary one never does. If even this fails there is nothing left to try.
            let _ = Scheduling {
                policy: libc::SCHED_OTHER,
                flags,
                priority: 0,
            }
            .apply();
        }
    }
}

/// `SCHED_FIFO` priority for a request, by the mapping `syrp_thread::priority` documents.
fn fifo_priority(options: &RealtimeOptions) -> Result<c_int, Option<i32>> {
    // SAFETY: both calls take an integer policy and have no other preconditions.
    let (min, max) = unsafe {
        (
            libc::sched_get_priority_min(libc::SCHED_FIFO),
            libc::sched_get_priority_max(libc::SCHED_FIFO),
        )
    };
    if min < 0 || max < min {
        return Err(last_error());
    }
    let top = min + (max - min) * 4 / 5;
    let steps = c_int::from(syrp_thread::MAX_REALTIME_PRIORITY);
    Ok(min + (top - min) * c_int::from(options.priority()) / steps)
}

pub(crate) fn enter_realtime(
    options: &RealtimeOptions,
) -> Result<(SchedulingGrant, Option<Restore>), Option<i32>> {
    let previous = Scheduling::current()?;
    let wanted = Scheduling {
        policy: libc::SCHED_FIFO,
        flags: previous.flags,
        priority: fifo_priority(options)?,
    };
    // A thread its host already made real-time keeps the higher priority.
    let had = previous.grant();
    if let Some(grant) = had
        && previous.priority >= wanted.priority
    {
        return Ok((grant, None));
    }
    match (wanted.apply(), had) {
        (Ok(()), _) => {
            let priority = wanted.priority;
            let grant = SchedulingGrant::Fifo { priority };
            Ok((grant, Some(Restore(previous))))
        }
        (Err(_), Some(grant)) => Ok((grant, None)),
        (Err(os_error), None) => Err(os_error),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{RealtimeRequest, promote_current_thread};

    const PLAIN: Scheduling = Scheduling {
        policy: libc::SCHED_OTHER,
        flags: 0,
        priority: 0,
    };

    fn request(priority: u8) -> RealtimeRequest {
        RealtimeRequest::new(RealtimeOptions::new().with_priority(priority))
    }

    /// Runs `f` on its own thread, starting from `start`. Skips, with a message, when the
    /// machine does not let this process use `start` or `SCHED_FIFO`.
    fn with_scheduling(start: Scheduling, f: impl FnOnce() + Send) {
        std::thread::scope(|s| {
            s.spawn(|| {
                let fifo = Scheduling {
                    policy: libc::SCHED_FIFO,
                    flags: 0,
                    priority: 90,
                };
                if fifo.apply().is_err() || start.apply().is_err() {
                    eprintln!("skipped: no permission for real-time scheduling");
                    return;
                }
                f();
            });
        });
    }

    #[test]
    fn b3_priority_mapping_matches_syrp_thread() {
        let p = |n| fifo_priority(&RealtimeOptions::new().with_priority(n)).unwrap();
        assert_eq!((p(0), p(5), p(10)), (1, 40, 79));
    }

    #[test]
    fn b3_fifo_is_applied_and_undone() {
        with_scheduling(PLAIN, || {
            let promotion = promote_current_thread(&request(5)).unwrap();
            assert_eq!(promotion.grant(), SchedulingGrant::Fifo { priority: 40 });
            let now = Scheduling::current().unwrap();
            assert_eq!((now.policy, now.priority), (libc::SCHED_FIFO, 40));
            drop(promotion);
            assert_eq!(Scheduling::current().unwrap(), PLAIN);
        });
    }

    #[test]
    fn b3_nested_promotions_unwind_in_order() {
        with_scheduling(PLAIN, || {
            let outer = promote_current_thread(&request(2)).unwrap();
            let inner = promote_current_thread(&request(8)).unwrap();
            assert_eq!(inner.grant(), SchedulingGrant::Fifo { priority: 63 });
            drop(inner);
            assert_eq!(Scheduling::current().unwrap().priority, 16);
            drop(outer);
            assert_eq!(Scheduling::current().unwrap(), PLAIN);
        });
    }

    #[test]
    fn b3_a_higher_realtime_priority_is_kept() {
        let host = Scheduling {
            policy: libc::SCHED_RR,
            flags: libc::SCHED_RESET_ON_FORK,
            priority: 70,
        };
        with_scheduling(host, move || {
            let promotion = promote_current_thread(&request(5)).unwrap();
            assert_eq!(
                promotion.grant(),
                SchedulingGrant::RoundRobin { priority: 70 }
            );
            drop(promotion);
            assert_eq!(Scheduling::current().unwrap(), host);
        });
    }

    #[test]
    fn b3_reset_on_fork_survives_promotion_and_restore() {
        let start = Scheduling {
            flags: libc::SCHED_RESET_ON_FORK,
            ..PLAIN
        };
        with_scheduling(start, move || {
            let promotion = promote_current_thread(&request(5)).unwrap();
            let now = Scheduling::current().unwrap();
            assert_eq!(now.flags, libc::SCHED_RESET_ON_FORK);
            drop(promotion);
            assert_eq!(Scheduling::current().unwrap(), start);
        });
    }

    #[test]
    fn b3_an_unrestorable_policy_falls_back_to_ordinary_scheduling() {
        with_scheduling(PLAIN, || {
            let promotion = promote_current_thread(&request(5)).unwrap();
            drop(promotion);
            // An out-of-range priority stands in for a policy the OS no longer allows.
            drop(Restore(Scheduling {
                policy: libc::SCHED_FIFO,
                flags: 0,
                priority: 1_000,
            }));
            assert_eq!(Scheduling::current().unwrap(), PLAIN);
        });
    }
}
