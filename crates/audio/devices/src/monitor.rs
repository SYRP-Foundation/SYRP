// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! What the audio thread reports about its blocks (CPU use, overruns, levels), and the test
//! sound it can be asked for.

use std::f64::consts::TAU;
use std::fmt;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::time::Duration;

use syrp_audio_api::{AudioBlock, AudioBlockMut};
use syrp_rt::{AtomicF32, AtomicF64};

/// How fast CPU use follows a change, and how fast a level falls: seconds to go about two
/// thirds of the way.
const SMOOTHING: f64 = 0.3;

/// The test sound: a sine with short linear fades.
const TEST_FREQUENCY: f64 = 440.0;
const TEST_SECONDS: f64 = 0.5;
const TEST_FADE_SECONDS: f64 = 0.01;
const TEST_AMPLITUDE: f64 = 0.25;

/// Reads the level of the device's input or output, from
/// [`input_level`](crate::AudioDeviceManager::input_level) or
/// [`output_level`](crate::AudioDeviceManager::output_level).
///
/// The level is the highest absolute sample value over all channels. It rises at once and falls
/// smoothly, by about two thirds in 0.3 seconds, and is 0 while no device runs. The audio
/// thread only measures it while a meter for it exists, so drop meters that are not shown. Any
/// thread can read one.
/// ```
/// # use syrp_devices::AudioDeviceManager;
/// # use syrp_loop_api::{ManualLoop, MessageLoop};
/// # let lp = ManualLoop::new();
/// # lp.with_token(|mt| {
/// # let manager = AudioDeviceManager::new(mt, lp.task_sender());
/// let meter = manager.output_level(mt);
/// assert_eq!(meter.current_level(), 0.0);
/// # });
/// ```
#[derive(Clone)]
pub struct LevelMeter {
    level: Arc<AtomicF32>,
}

impl LevelMeter {
    /// The level now; 1 is full scale.
    /// ```
    /// # use syrp_devices::AudioDeviceManager;
    /// # use syrp_loop_api::{ManualLoop, MessageLoop};
    /// # let lp = ManualLoop::new();
    /// # lp.with_token(|mt| {
    /// # let manager = AudioDeviceManager::new(mt, lp.task_sender());
    /// assert_eq!(manager.input_level(mt).current_level(), 0.0);
    /// # });
    /// ```
    #[doc(alias = "getCurrentLevel")]
    #[must_use]
    pub fn current_level(&self) -> f32 {
        self.level.load(Ordering::Relaxed)
    }
}

impl fmt::Debug for LevelMeter {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let level = self.current_level();
        f.debug_struct("LevelMeter").field("level", &level).finish()
    }
}

/// Shared by the audio thread, which writes, and the manager, which reads. The values do not
/// depend on each other, so all accesses are relaxed.
#[derive(Default)]
pub(crate) struct Monitor {
    usage: AtomicF64,
    overruns: AtomicU64,
    input: Arc<AtomicF32>,
    output: Arc<AtomicF32>,
    /// How many test sounds have been asked for.
    test_sounds: AtomicU32,
}

impl Monitor {
    pub(crate) fn reset(&self) {
        self.usage.store(0.0, Ordering::Relaxed);
        self.overruns.store(0, Ordering::Relaxed);
        self.input.store(0.0, Ordering::Relaxed);
        self.output.store(0.0, Ordering::Relaxed);
    }

    pub(crate) fn cpu_usage(&self) -> f64 {
        self.usage.load(Ordering::Relaxed).clamp(0.0, 1.0)
    }

    pub(crate) fn overruns(&self) -> u64 {
        self.overruns.load(Ordering::Relaxed)
    }

    pub(crate) fn input_level(&self) -> LevelMeter {
        let level = Arc::clone(&self.input);
        LevelMeter { level }
    }

    pub(crate) fn output_level(&self) -> LevelMeter {
        let level = Arc::clone(&self.output);
        LevelMeter { level }
    }

    pub(crate) fn request_test_sound(&self) {
        self.test_sounds.fetch_add(1, Ordering::Relaxed);
    }

    /// Records that a block of `seconds` of audio took `spent` to render. RT-safe.
    pub(crate) fn add_block(&self, spent: Duration, seconds: f64) {
        let load = spent.as_secs_f64() / seconds;
        if !load.is_finite() {
            return; // an empty block
        }
        let usage = self.usage.load(Ordering::Relaxed);
        self.usage
            .store(approach(usage, load, seconds), Ordering::Relaxed);
        if load > 1.0 {
            self.overruns.fetch_add(1, Ordering::Relaxed);
        }
    }

    /// Measures `block` if anyone looks at the input meter. RT-safe.
    pub(crate) fn measure_input(&self, block: AudioBlock<'_, f32>, seconds: f64) {
        measure(&self.input, block, seconds);
    }

    /// Measures `block` if anyone looks at the output meter. RT-safe.
    pub(crate) fn measure_output(&self, block: AudioBlock<'_, f32>, seconds: f64) {
        measure(&self.output, block, seconds);
    }
}

fn measure(meter: &Arc<AtomicF32>, block: AudioBlock<'_, f32>, seconds: f64) {
    if Arc::strong_count(meter) == 1 {
        meter.store(0.0, Ordering::Relaxed); // for whoever looks next
        return;
    }
    let samples = block.iter().flatten();
    let peak = samples.fold(0.0_f32, |peak, x| peak.max(x.abs()));
    let falling = approach(f64::from(meter.load(Ordering::Relaxed)), 0.0, seconds);
    meter.store(peak.max(falling as f32), Ordering::Relaxed);
}

/// One step of a one-pole filter from `from` towards `to`, for a block of `seconds`. The step
/// grows with the block, so the speed does not depend on the buffer size.
fn approach(from: f64, to: f64, seconds: f64) -> f64 {
    from + (to - from) * seconds / (seconds + SMOOTHING)
}

/// The audio thread's side of the test sound.
pub(crate) struct TestSound {
    /// The value of `Monitor::test_sounds` that has been dealt with.
    seen: u32,
    /// The next frame of the sound, or `None` when it is not playing.
    frame: Option<u32>,
}

impl TestSound {
    /// Sounds asked for before this are not played.
    pub(crate) fn new(monitor: &Monitor) -> Self {
        TestSound {
            seen: monitor.test_sounds.load(Ordering::Relaxed),
            frame: None,
        }
    }

    /// Adds the sound to every channel of `output`, if it is playing or has been asked for.
    /// Asking again starts it anew. RT-safe.
    pub(crate) fn mix(&mut self, monitor: &Monitor, mut output: AudioBlockMut<'_, f32>, rate: f64) {
        let asked = monitor.test_sounds.load(Ordering::Relaxed);
        if asked != self.seen {
            (self.seen, self.frame) = (asked, Some(0));
        }
        let Some(first) = self.frame else { return };
        let length = (TEST_SECONDS * rate) as u32;
        let frames = output.frames().min(length.saturating_sub(first) as usize);
        for channel in 0..output.channels() {
            for (y, frame) in output.channel_mut(channel)[..frames]
                .iter_mut()
                .zip(first..)
            {
                *y += test_sample(frame, length, rate);
            }
        }
        let next = first + frames as u32;
        self.frame = (next < length).then_some(next);
    }
}

fn test_sample(frame: u32, length: u32, rate: f64) -> f32 {
    let time = f64::from(frame) / rate;
    let left = f64::from(length - frame) / rate;
    let fade = (time.min(left) / TEST_FADE_SECONDS).min(1.0);
    (TEST_AMPLITUDE * fade * (TAU * TEST_FREQUENCY * time).sin()) as f32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn b2_cpu_usage_is_smoothed_alike_for_every_buffer_size() {
        // Half a second at 50% load, in blocks of 10 ms and of 1 ms.
        let usage = [10, 1].map(|ms| {
            let monitor = Monitor::default();
            for _ in 0..500 / ms {
                monitor.add_block(Duration::from_micros(500 * ms), ms as f64 / 1000.0);
            }
            assert_eq!(monitor.overruns(), 0);
            monitor.cpu_usage()
        });
        assert!((usage[0] - usage[1]).abs() < 0.01, "{usage:?}");
        // 1 - exp(-0.5 / 0.3) of the way there.
        assert!((usage[1] - 0.5 * 0.811).abs() < 0.01, "{usage:?}");
    }

    #[test]
    fn b2_blocks_that_take_too_long_are_overruns_and_usage_stops_at_one() {
        let monitor = Monitor::default();
        for _ in 0..100 {
            monitor.add_block(Duration::from_millis(30), 0.01);
        }
        assert_eq!((monitor.overruns(), monitor.cpu_usage()), (100, 1.0));
        monitor.add_block(Duration::from_millis(1), 0.0); // an empty block says nothing
        assert_eq!((monitor.overruns(), monitor.cpu_usage()), (100, 1.0));
        monitor.reset();
        assert_eq!((monitor.overruns(), monitor.cpu_usage()), (0, 0.0));
    }
}
