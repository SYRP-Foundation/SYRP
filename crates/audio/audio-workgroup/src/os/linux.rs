// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! Linux and Android: `SCHED_FIFO` for the calling thread, then rtkit on Linux if the process
//! lacks the privilege.
//!
//! `syrp_thread::promote_current_thread` is not used here: it clears `SCHED_RESET_ON_FORK`,
//! which the kernel refuses without a privilege, and it lowers a higher real-time priority.
//!
//! The scheduler calls go through `syscall`: thread id 0 is the calling thread, the kernel's
//! `sched_param` is one `int`, and musl's `sched_*` wrappers always fail with `ENOSYS`.

use std::ffi::c_int;

use syrp_thread::RealtimeOptions;

use super::last_error;
use crate::{Refusal, SchedulingGrant};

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

/// The calling thread's kernel id.
fn thread_id() -> libc::pid_t {
    // SAFETY: gettid takes no arguments, has no preconditions and cannot fail.
    unsafe { libc::gettid() }
}

/// The calling thread's nice level.
fn nice() -> Option<c_int> {
    // SAFETY: getpriority takes two integers; id 0 names the calling thread.
    let raw = unsafe { libc::syscall(libc::SYS_getpriority, libc::PRIO_PROCESS, 0) };
    // The system call returns 20 minus the level, so that a level is never negative.
    (raw > 0).then_some(20 - raw as c_int)
}

/// Puts the calling thread's previous scheduling and nice level back on drop.
#[derive(Debug)]
pub(crate) struct Restore {
    scheduling: Scheduling,
    nice: Option<c_int>,
}

impl Drop for Restore {
    fn drop(&mut self) {
        let flags = Scheduling::current().map_or(self.scheduling.flags, |now| now.flags);
        let previous = Scheduling {
            flags,
            ..self.scheduling
        };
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
        if let Some(level) = self.nice
            && nice() != Some(level)
        {
            // SAFETY: setpriority takes three integers; id 0 names the calling thread. Going
            // back to a higher (weaker) level is always allowed.
            unsafe { libc::syscall(libc::SYS_setpriority, libc::PRIO_PROCESS, 0, level) };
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
) -> Result<(SchedulingGrant, Option<Restore>), Refusal> {
    let previous = Scheduling::current().map_err(Refusal::new)?;
    let wanted = Scheduling {
        policy: libc::SCHED_FIFO,
        flags: previous.flags,
        priority: fifo_priority(options).map_err(Refusal::new)?,
    };
    // A thread its host already made real-time keeps the higher priority.
    let had = previous.grant();
    if let Some(grant) = had
        && previous.priority >= wanted.priority
    {
        return Ok((grant, None));
    }
    let restore = Restore {
        scheduling: previous,
        nice: nice(),
    };
    match (wanted.apply(), had) {
        (Ok(()), _) => {
            let priority = wanted.priority;
            Ok((SchedulingGrant::Fifo { priority }, Some(restore)))
        }
        (Err(_), Some(grant)) => Ok((grant, None)),
        (Err(Some(libc::EPERM)), None) => ask_rtkit(wanted.priority, restore),
        (Err(os_error), None) => Err(Refusal::new(os_error)),
    }
}

#[cfg(target_os = "linux")]
fn ask_rtkit(
    priority: c_int,
    restore: Restore,
) -> Result<(SchedulingGrant, Option<Restore>), Refusal> {
    use super::rtkit::Outcome;

    let refused = |why| Refusal::new(Some(libc::EPERM)).with_rtkit(why);
    let grant = match super::rtkit_bus::promote(thread_id().unsigned_abs().into(), priority) {
        Outcome::Realtime { priority } => SchedulingGrant::RtKit { priority },
        Outcome::HighPriority { nice, why } => SchedulingGrant::HighPriority {
            nice,
            why: refused(why),
        },
        Outcome::Refused(why) => {
            // After a timeout rtkit may still act; `restore` drops here and undoes what it did.
            return Err(refused(why));
        }
    };
    Ok((grant, Some(restore)))
}

/// Android has no rtkit.
#[cfg(not(target_os = "linux"))]
fn ask_rtkit(_: c_int, _: Restore) -> Result<(SchedulingGrant, Option<Restore>), Refusal> {
    Err(Refusal::new(Some(libc::EPERM)))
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
            drop(Restore {
                scheduling: Scheduling {
                    policy: libc::SCHED_FIFO,
                    flags: 0,
                    priority: 1_000,
                },
                nice: nice(),
            });
            assert_eq!(Scheduling::current().unwrap(), PLAIN);
        });
    }

    /// Needs a system bus with rtkit, and skips with a message without one.
    #[cfg(target_os = "linux")]
    #[test]
    fn b4_a_real_rtkit_promotes_and_restore_undoes_it() {
        std::thread::spawn(|| {
            let before = (Scheduling::current().unwrap(), nice());
            let restore = Restore {
                scheduling: before.0,
                nice: before.1,
            };
            let (grant, restore) = match ask_rtkit(40, restore) {
                Ok(granted) => granted,
                Err(why) => {
                    eprintln!("skipped: {why}");
                    return;
                }
            };
            let now = Scheduling::current().unwrap();
            match grant {
                SchedulingGrant::RtKit { priority } => {
                    assert_eq!((now.policy, now.priority), (libc::SCHED_RR, priority));
                }
                SchedulingGrant::HighPriority { nice: level, .. } => {
                    assert_eq!(nice(), Some(level));
                }
                other => panic!("unexpected grant {other}"),
            }
            println!("rtkit: {grant}");
            drop(restore);
            let after = Scheduling::current().unwrap();
            // rtkit sets SCHED_RESET_ON_FORK, which an ordinary process cannot clear.
            assert_eq!((after.policy, after.priority), (before.0.policy, 0));
            assert_eq!(nice(), before.1);
        })
        .join()
        .unwrap();
    }
}
