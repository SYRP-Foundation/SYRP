// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! Real-time scheduling for a thread that already exists.

use std::fmt;
use std::marker::PhantomData;
use std::time::Duration;

use syrp_thread::{RealtimeOptions, ThreadError};

use crate::{AudioWorkgroup, WorkgroupError, WorkgroupToken, os};

/// What an audio thread asks of the scheduler: priority, period and work time, plus the
/// workgroup to join, if any.
///
/// ```
/// use syrp_audio_workgroup::RealtimeRequest;
/// use syrp_thread::RealtimeOptions;
/// let request = RealtimeRequest::new(RealtimeOptions::new().with_priority(8));
/// assert_eq!(request.options().priority(), 8);
/// assert!(!request.workgroup().is_valid());
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RealtimeRequest {
    options: RealtimeOptions,
    workgroup: AudioWorkgroup,
}

impl RealtimeRequest {
    /// A request with these scheduling options and no workgroup.
    ///
    /// ```
    /// # use syrp_audio_workgroup::RealtimeRequest;
    /// # use syrp_thread::RealtimeOptions;
    /// let request = RealtimeRequest::new(RealtimeOptions::default());
    /// # drop(request);
    /// ```
    #[must_use]
    pub fn new(options: RealtimeOptions) -> Self {
        Self {
            options,
            workgroup: AudioWorkgroup::default(),
        }
    }

    /// A request for a thread that processes `block_size` frames at `sample_rate` Hz each time
    /// it wakes. The period is one block, `block_size / sample_rate`; the expected work time is
    /// half of it, which leaves the scheduler room to meet the deadline; the priority is
    /// [`RealtimeOptions`]' default.
    ///
    /// Fails with `SYRP-THREAD-0103` when the rate is not a positive finite number, the block
    /// is empty, or the period does not fit a [`Duration`] of at least 2 ns.
    ///
    /// ```
    /// # use std::time::Duration;
    /// # use syrp_audio_workgroup::RealtimeRequest;
    /// let request = RealtimeRequest::for_audio(48_000.0, 480)?;
    /// assert_eq!(request.options().processing_period(), Some(Duration::from_millis(10)));
    /// assert_eq!(request.options().expected_work_time(), Some(Duration::from_millis(5)));
    /// # Ok::<(), syrp_audio_workgroup::WorkgroupError>(())
    /// ```
    #[doc(alias = "withApproximateAudioProcessingTime")]
    pub fn for_audio(sample_rate: f64, block_size: usize) -> Result<Self, WorkgroupError> {
        let bad = |reason| WorkgroupError::InvalidRequest { reason };
        if !(sample_rate.is_finite() && sample_rate > 0.0) {
            return Err(bad("the sample rate is not a positive finite number"));
        }
        if block_size == 0 {
            return Err(bad("the block size is zero"));
        }
        let period = Duration::try_from_secs_f64(block_size as f64 / sample_rate)
            .ok()
            .filter(|p| !(*p / 2).is_zero())
            .ok_or(bad("the block's duration is out of range"))?;
        Ok(Self::new(
            RealtimeOptions::new()
                .with_processing_period(period)
                .with_expected_work_time(period / 2),
        ))
    }

    /// Also joins `workgroup` once the thread is scheduled. An empty workgroup is ignored, so
    /// this needs no platform branch.
    ///
    /// ```
    /// # use syrp_audio_workgroup::{AudioWorkgroup, RealtimeRequest};
    /// # use syrp_thread::RealtimeOptions;
    /// let r = RealtimeRequest::new(RealtimeOptions::new()).with_workgroup(AudioWorkgroup::default());
    /// assert_eq!(*r.workgroup(), AudioWorkgroup::default());
    /// ```
    #[must_use]
    pub fn with_workgroup(mut self, workgroup: AudioWorkgroup) -> Self {
        self.workgroup = workgroup;
        self
    }

    /// The scheduling options.
    ///
    /// ```
    /// # use syrp_audio_workgroup::RealtimeRequest;
    /// # use syrp_thread::RealtimeOptions;
    /// assert_eq!(RealtimeRequest::new(RealtimeOptions::new()).options().priority(), 5);
    /// ```
    #[must_use]
    pub fn options(&self) -> RealtimeOptions {
        self.options
    }

    /// The workgroup to join; empty when none was given.
    ///
    /// ```
    /// # use syrp_audio_workgroup::RealtimeRequest;
    /// # use syrp_thread::RealtimeOptions;
    /// assert!(!RealtimeRequest::new(RealtimeOptions::new()).workgroup().is_valid());
    /// ```
    #[must_use]
    pub fn workgroup(&self) -> &AudioWorkgroup {
        &self.workgroup
    }

    fn check(&self) -> Result<(), WorkgroupError> {
        self.options.check().map_err(|e| {
            let reason = match e {
                ThreadError::InvalidRealtimeOptions { reason, .. } => reason,
                _ => "syrp-thread rejected the options",
            };
            WorkgroupError::InvalidRequest { reason }
        })
    }
}

/// How the OS schedules a promoted thread.
///
/// ```
/// use syrp_audio_workgroup::{RealtimeRequest, SchedulingGrant, promote_current_thread};
/// let promotion = promote_current_thread(&RealtimeRequest::for_audio(48_000.0, 256)?)?;
/// match promotion.grant() {
///     SchedulingGrant::Refused(why) => println!("running at normal priority: {why}"),
///     granted => assert!(granted.is_realtime()),
/// }
/// # Ok::<(), syrp_audio_workgroup::WorkgroupError>(())
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum SchedulingGrant {
    /// Linux `SCHED_FIFO`.
    #[non_exhaustive]
    Fifo {
        /// The thread's static priority, 1 to 99.
        priority: i32,
    },
    /// Linux `SCHED_RR`. The thread already had it, at least as high as requested or with no
    /// permission to change it, and was left as it was.
    #[non_exhaustive]
    RoundRobin {
        /// The thread's static priority, 1 to 99.
        priority: i32,
    },
    /// The Mach time-constraint policy, on macOS and iOS.
    TimeConstraint,
    /// The Windows multimedia class scheduler's "Pro Audio" task.
    #[non_exhaustive]
    Mmcss {
        /// The index MMCSS gave this task.
        task_index: u32,
    },
    /// Nothing changed: the thread keeps its ordinary scheduling.
    Refused(Refusal),
}

impl SchedulingGrant {
    /// Whether the thread has real-time scheduling.
    ///
    /// ```
    /// # use syrp_audio_workgroup::{RealtimeRequest, SchedulingGrant, promote_current_thread};
    /// # let promotion = promote_current_thread(&RealtimeRequest::for_audio(48_000.0, 256)?)?;
    /// let refused = matches!(promotion.grant(), SchedulingGrant::Refused(_));
    /// assert_eq!(promotion.grant().is_realtime(), !refused);
    /// # Ok::<(), syrp_audio_workgroup::WorkgroupError>(())
    /// ```
    #[must_use]
    pub fn is_realtime(&self) -> bool {
        !matches!(self, Self::Refused(_))
    }
}

impl fmt::Display for SchedulingGrant {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Fifo { priority } => write!(f, "SCHED_FIFO at priority {priority}"),
            Self::RoundRobin { priority } => write!(f, "SCHED_RR at priority {priority}"),
            Self::TimeConstraint => f.write_str("Mach time-constraint policy"),
            Self::Mmcss { task_index } => write!(f, "MMCSS Pro Audio, task {task_index}"),
            Self::Refused(why) => write!(f, "refused ({why})"),
        }
    }
}

/// Why the OS refused real-time scheduling.
///
/// ```
/// # use syrp_audio_workgroup::{RealtimeRequest, SchedulingGrant, promote_current_thread};
/// # let promotion = promote_current_thread(&RealtimeRequest::for_audio(48_000.0, 256)?)?;
/// if let SchedulingGrant::Refused(why) = promotion.grant() {
///     println!("{why}: {:?}", why.os_error());
/// }
/// # Ok::<(), syrp_audio_workgroup::WorkgroupError>(())
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Refusal {
    os_error: Option<i32>,
}

impl Refusal {
    pub(crate) fn new(os_error: Option<i32>) -> Self {
        Self { os_error }
    }

    /// The OS error code, when the OS reported one: an `errno` value on Linux, a
    /// `kern_return_t` on macOS and iOS, a Win32 error on Windows.
    ///
    /// ```
    /// # use syrp_audio_workgroup::Refusal;
    /// fn log(why: Refusal) {
    ///     eprintln!("no real-time scheduling, code {:?}", why.os_error());
    /// }
    /// # let _ = log;
    /// ```
    #[must_use]
    pub fn os_error(&self) -> Option<i32> {
        self.os_error
    }
}

impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.os_error {
            Some(code) => write!(f, "OS error {code}"),
            None => f.write_str("not available on this system"),
        }
    }
}

/// A promoted thread's scheduling and workgroup membership; dropping it undoes both.
///
/// It stays on its thread (it is not `Send`). Drop leaves the workgroup, then gives the thread
/// its previous policy and priority back. If promotions nest, drop the newest first.
///
/// ```compile_fail,E0277
/// use syrp_audio_workgroup::{RealtimeRequest, promote_current_thread};
/// let request = RealtimeRequest::for_audio(48_000.0, 256).unwrap();
/// let promotion = promote_current_thread(&request).unwrap();
/// std::thread::spawn(move || drop(promotion)); // promotions are not `Send`
/// ```
#[must_use = "dropping the promotion undoes it"]
#[derive(Debug)]
pub struct RtPromotion {
    grant: SchedulingGrant,
    // Fields drop in this order: leave the workgroup first, then restore the scheduling.
    token: WorkgroupToken,
    _restore: Option<os::Restore>,
    _this_thread: PhantomData<*const ()>,
}

impl RtPromotion {
    /// What the OS granted.
    ///
    /// ```
    /// # use syrp_audio_workgroup::{RealtimeRequest, promote_current_thread};
    /// let promotion = promote_current_thread(&RealtimeRequest::for_audio(48_000.0, 256)?)?;
    /// println!("{}", promotion.grant());
    /// # Ok::<(), syrp_audio_workgroup::WorkgroupError>(())
    /// ```
    #[must_use]
    pub fn grant(&self) -> SchedulingGrant {
        self.grant
    }

    /// Whether the thread also joined the request's workgroup. `false` when that was empty.
    ///
    /// ```
    /// # use syrp_audio_workgroup::{RealtimeRequest, promote_current_thread};
    /// let promotion = promote_current_thread(&RealtimeRequest::for_audio(48_000.0, 256)?)?;
    /// assert!(!promotion.in_workgroup());
    /// # Ok::<(), syrp_audio_workgroup::WorkgroupError>(())
    /// ```
    #[must_use]
    pub fn in_workgroup(&self) -> bool {
        self.token.is_attached()
    }
}

/// Asks the OS for real-time scheduling for the calling thread, then joins the request's
/// workgroup. Everything is undone when the returned [`RtPromotion`] drops.
///
/// A refusal is not an error: the thread runs on, and [`RtPromotion::grant`] says why. Each OS
/// maps the request as `syrp_thread::priority` documents:
///
/// | OS | Mechanism | Undone by |
/// |---|---|---|
/// | Linux | `SCHED_FIFO`; priority 0 to 10 spans the lower 80 % of the policy's range. A thread that already has a real-time policy is never lowered. | restoring the previous policy and priority, or `SCHED_OTHER` if the OS no longer allows that |
/// | macOS, iOS | Mach time-constraint policy from the period and work time | restoring the previous time constraint, or the standard policy |
/// | Windows | MMCSS "Pro Audio" and a priority within it | leaving MMCSS |
///
/// macOS stops applying a QoS class to a thread whose policy was set this way, and undoing the
/// promotion does not bring the class back.
///
/// Fails with `SYRP-THREAD-0103` for an inconsistent request, and with
/// [`AudioWorkgroup::join`]'s errors when the workgroup cannot be joined; either way the
/// thread's scheduling is as it was before the call.
///
/// Not RT-safe: call it as the thread starts, not from a callback.
///
/// ```
/// use syrp_audio_workgroup::{RealtimeRequest, promote_current_thread};
/// std::thread::spawn(|| {
///     let promotion = promote_current_thread(&RealtimeRequest::for_audio(44_100.0, 64)?)?;
///     // ... run the audio loop ...
///     drop(promotion); // back to ordinary scheduling
///     Ok::<(), syrp_audio_workgroup::WorkgroupError>(())
/// })
/// .join()
/// .unwrap()
/// .unwrap();
/// ```
pub fn promote_current_thread(request: &RealtimeRequest) -> Result<RtPromotion, WorkgroupError> {
    request.check()?;
    let (grant, restore) = match os::enter_realtime(&request.options) {
        Ok((grant, restore)) => (grant, restore),
        Err(os_error) => (SchedulingGrant::Refused(Refusal::new(os_error)), None),
    };
    // On failure `restore` drops here and undoes the scheduling.
    let token = request.workgroup.join()?;
    Ok(RtPromotion {
        grant,
        token,
        _restore: restore,
        _this_thread: PhantomData,
    })
}
