//! Putting a device into a requested setup, and waiting until the HAL says it is there.

use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::{Duration, Instant};

use syrp_device_api::AudioDeviceSetup;

use crate::CoreAudioError;
use crate::caps::{self, Sides};
use crate::hal::{Direction, Event, Hal, HalResult, ObjectId};

/// How long a device may take to confirm one setting. Syrp's choice: hardware that has to
/// relock its clock can need more than a second.
pub(crate) const CONFIRM_TIMEOUT: Duration = Duration::from_secs(3);

/// Checks `setup` against what the devices offer.
pub(crate) fn check(
    hal: &dyn Hal,
    sides: Sides,
    setup: &AudioDeviceSetup,
) -> Result<(), CoreAudioError> {
    for (side, mask) in [
        (Direction::Input, setup.inputs()),
        (Direction::Output, setup.outputs()),
    ] {
        let (needed, available) = (mask.span(), caps::channel_count(hal, sides.of(side), side)?);
        if needed > available {
            return Err(CoreAudioError::ChannelsMissing { needed, available });
        }
    }
    let (rate, frames) = (setup.sample_rate(), setup.buffer_size());
    if !sides.rates(hal)?.contains(&rate) {
        return Err(CoreAudioError::RateNotOffered { rate });
    }
    if !sides.buffer_sizes(hal)?.contains(&frames) {
        return Err(CoreAudioError::BufferSizeNotOffered { frames });
    }
    Ok(())
}

pub(crate) fn set_rate(
    hal: &dyn Hal,
    device: ObjectId,
    rate: f64,
    timeout: Duration,
) -> Result<(), CoreAudioError> {
    confirm(
        hal,
        (device, Event::NominalRate, "sample rate"),
        timeout,
        || Ok(hal.nominal_rate(device)? == rate),
        || hal.set_nominal_rate(device, rate),
    )
}

pub(crate) fn set_buffer_size(
    hal: &dyn Hal,
    device: ObjectId,
    frames: u32,
    timeout: Duration,
) -> Result<(), CoreAudioError> {
    confirm(
        hal,
        (device, Event::BufferSize, "buffer size"),
        timeout,
        || Ok(hal.buffer_size(device)? == frames),
        || hal.set_buffer_size(device, frames),
    )
}

/// Runs `set`, then waits for the property's listener until `done` holds.
///
/// The listener is registered first, so a change between `set` and the wait is not missed.
/// Nothing is set when `done` already holds.
pub(crate) fn confirm(
    hal: &dyn Hal,
    (device, event, setting): (ObjectId, Event, &'static str),
    timeout: Duration,
    done: impl Fn() -> HalResult<bool>,
    set: impl FnOnce() -> HalResult<()>,
) -> Result<(), CoreAudioError> {
    if done()? {
        return Ok(());
    }
    let signal = Arc::new((Mutex::new(false), Condvar::new()));
    let raise = Arc::clone(&signal);
    let _listening = hal.listen(
        device,
        event,
        Arc::new(move || {
            *raise.0.lock().unwrap_or_else(PoisonError::into_inner) = true;
            raise.1.notify_one();
        }),
    )?;
    set()?;
    let deadline = Instant::now() + timeout;
    while !done()? {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(CoreAudioError::NotConfirmed { setting });
        }
        let changed = signal.0.lock().unwrap_or_else(PoisonError::into_inner);
        let (mut changed, _) = signal
            .1
            .wait_timeout_while(changed, left, |changed| !*changed)
            .unwrap_or_else(PoisonError::into_inner);
        *changed = false;
    }
    Ok(())
}
