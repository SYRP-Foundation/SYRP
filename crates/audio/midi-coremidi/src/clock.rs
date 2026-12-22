// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! Host time to seconds and back.

/// Converts between the host clock's ticks and seconds.
///
/// CoreMIDI stamps events with the machine's monotonic tick counter; the ratio `numer / denom`
/// is the length of one tick in nanoseconds. Message timestamps are seconds on this clock.
/// ```
/// use syrp_midi_coremidi::HostClock;
/// // Apple silicon: 24 million ticks per second.
/// let clock = HostClock::new(125, 3).unwrap();
/// assert_eq!(clock.seconds(48_000_000), 2.0);
/// assert_eq!(clock.ticks(2.0), 48_000_000);
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HostClock {
    numer: u32,
    denom: u32,
}

impl HostClock {
    /// A clock whose ticks last `numer / denom` nanoseconds. `None` if either is zero.
    /// ```
    /// assert!(syrp_midi_coremidi::HostClock::new(1, 0).is_none());
    /// ```
    #[must_use]
    pub const fn new(numer: u32, denom: u32) -> Option<Self> {
        if numer == 0 || denom == 0 {
            return None;
        }
        Some(HostClock { numer, denom })
    }

    /// The time in seconds of a tick count.
    /// ```
    /// let clock = syrp_midi_coremidi::HostClock::new(1, 1).unwrap();
    /// assert_eq!(clock.seconds(1_500_000_000), 1.5);
    /// ```
    #[must_use]
    pub fn seconds(self, ticks: u64) -> f64 {
        let nanos = u128::from(ticks) * u128::from(self.numer) / u128::from(self.denom);
        nanos as f64 / 1e9
    }

    /// The tick count nearest below a time in seconds. Negative and NaN times give 0; times
    /// past the counter's range give its maximum.
    /// ```
    /// let clock = syrp_midi_coremidi::HostClock::new(1, 1).unwrap();
    /// assert_eq!((clock.ticks(-1.0), clock.ticks(1e30)), (0, u64::MAX));
    /// ```
    #[must_use]
    pub fn ticks(self, seconds: f64) -> u64 {
        // The float to integer cast saturates and sends NaN to 0.
        let nanos = (seconds * 1e9) as u64;
        let ticks = u128::from(nanos) * u128::from(self.denom) / u128::from(self.numer);
        u64::try_from(ticks).unwrap_or(u64::MAX)
    }
}
