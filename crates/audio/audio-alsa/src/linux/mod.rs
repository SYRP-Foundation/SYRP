// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! The Linux backend and the public device types built on it.

mod cards;
pub(crate) mod inotify;
mod pcm;

use std::path::Path;
use std::sync::Arc;

use syrp_device_api::{
    AudioCallback, AudioDevice, AudioDeviceSetup, AudioDeviceType, DeviceChangeNotifier,
    DeviceError, DeviceId, DeviceInfo,
};
use syrp_thread::SchedulingStatus;

use crate::AlsaError;
use crate::device::Device;
use crate::device_type::DeviceType;
use crate::pcm::{Backend, CardPcm, Direction, Errno, Hint, PcmSource};
use crate::watch::CardWatch;

/// The system's alsa-lib.
pub(crate) struct Alsa;

impl Backend for Alsa {
    type Pcm = pcm::AlsaPcm;

    fn cards(&self) -> Result<Vec<CardPcm>, AlsaError> {
        cards::cards()
    }

    fn hints(&self) -> Result<Vec<Hint>, AlsaError> {
        cards::hints()
    }

    fn open(&self, source: &PcmSource, direction: Direction) -> Result<Self::Pcm, Errno> {
        pcm::AlsaPcm::open(source, direction)
    }

    fn watch(&self) -> Result<Box<dyn CardWatch>, Errno> {
        Ok(Box::new(inotify::DirWatch::new(Path::new("/dev"))?))
    }
}

/// The ALSA backend: lists devices, creates [`AlsaDevice`]s and reports hot-plug changes.
///
/// The list holds every PCM device of every sound card (`hw:CARD=<id>,DEV=<n>`, which opens
/// the hardware directly), then the system-wide PCMs the alsa-lib configuration advertises,
/// such as `default` or `pipewire`. Ids use the card's id, not its number, so they survive
/// reboots and re-plugging.
/// ```
/// use syrp_audio_alsa::AlsaDeviceType;
/// use syrp_device_api::AudioDeviceType;
/// let alsa = AlsaDeviceType::new();
/// assert_eq!(alsa.name(), "ALSA");
/// for device in alsa.devices() {
///     println!("{}: {}", device.id(), device.name());
/// }
/// ```
#[doc(alias = "createAudioIODeviceType_ALSA")]
pub struct AlsaDeviceType {
    inner: DeviceType<Alsa>,
}

impl AlsaDeviceType {
    /// The backend. Nothing is opened or listed yet.
    /// ```
    /// let _alsa = syrp_audio_alsa::AlsaDeviceType::new();
    /// ```
    #[must_use]
    pub fn new() -> Self {
        AlsaDeviceType {
            inner: DeviceType::new(Alsa),
        }
    }

    /// [`devices`](AudioDeviceType::devices), or why the list could not be read.
    ///
    /// # Errors
    /// [`AlsaError::ListFailed`].
    /// ```
    /// let alsa = syrp_audio_alsa::AlsaDeviceType::new();
    /// println!("{:?}", alsa.try_devices());
    /// ```
    pub fn try_devices(&self) -> Result<Vec<DeviceInfo>, AlsaError> {
        self.inner.devices()
    }

    /// [`create`](AudioDeviceType::create), keeping the concrete type and the full error.
    ///
    /// # Errors
    /// `SYRP-DEVICE-0001` if no device has `id`; [`AlsaError::ListFailed`].
    /// ```
    /// use syrp_device_api::{DeviceError, DeviceId};
    /// let alsa = syrp_audio_alsa::AlsaDeviceType::new();
    /// let missing = alsa.try_create(&DeviceId::new("hw:CARD=Nope,DEV=0"));
    /// assert_eq!(missing.err(), Some(DeviceError::NotFound.into()));
    /// ```
    pub fn try_create(&self, id: &DeviceId) -> Result<AlsaDevice, AlsaError> {
        self.inner.create(id).map(|inner| AlsaDevice { inner })
    }

    /// One device that records from `input` and plays to `output`.
    ///
    /// On one card the two start together. On two cards the output's clock runs the callback,
    /// and input goes through a buffer that drops or repeats single frames when the clocks
    /// drift apart; this adds one buffer of input latency.
    ///
    /// # Errors
    /// `SYRP-DEVICE-0001` if either id is unknown; [`AlsaError::ListFailed`].
    /// ```
    /// use syrp_device_api::DeviceId;
    /// let alsa = syrp_audio_alsa::AlsaDeviceType::new();
    /// let (mic, speakers) = (DeviceId::new("hw:CARD=Mic,DEV=0"), DeviceId::new("default"));
    /// assert!(alsa.create_duplex(&mic, &speakers).is_err()); // no such microphone here
    /// ```
    pub fn create_duplex(
        &self,
        input: &DeviceId,
        output: &DeviceId,
    ) -> Result<AlsaDevice, AlsaError> {
        let device = self.inner.create_duplex(input, output);
        device.map(|inner| AlsaDevice { inner })
    }

    /// [`set_change_notifier`](AudioDeviceType::set_change_notifier), or why changes cannot be
    /// watched.
    ///
    /// # Errors
    /// [`AlsaError::ListFailed`] if the watch or the first list fails,
    /// [`AlsaError::ThreadFailed`] if its thread cannot start.
    /// ```
    /// let alsa = syrp_audio_alsa::AlsaDeviceType::new();
    /// assert_eq!(alsa.try_set_change_notifier(None), Ok(()));
    /// ```
    pub fn try_set_change_notifier(
        &self,
        notifier: Option<DeviceChangeNotifier>,
    ) -> Result<(), AlsaError> {
        self.inner.set_change_notifier(notifier)
    }
}

impl Default for AlsaDeviceType {
    fn default() -> Self {
        Self::new()
    }
}

impl AudioDeviceType for AlsaDeviceType {
    fn name(&self) -> &str {
        "ALSA"
    }

    fn devices(&self) -> Vec<DeviceInfo> {
        self.inner.devices().unwrap_or_default()
    }

    fn default_device(&self) -> Option<DeviceId> {
        self.inner.default_device().ok().flatten()
    }

    fn create(&self, id: &DeviceId) -> Result<Box<dyn AudioDevice>, DeviceError> {
        Ok(Box::new(self.try_create(id)?))
    }

    fn set_change_notifier(&self, notifier: Option<DeviceChangeNotifier>) {
        if let Err(e) = self.inner.set_change_notifier(notifier) {
            syrp_sys::write_to_log(&format!("warning: no ALSA hot-plug events: {e}"));
        }
    }
}

/// An ALSA audio device.
///
/// `start` runs the callback on a real-time thread, or, when the process may not have one, on
/// an ordinary thread after logging a warning. If the callback panics, the stream is closed
/// and [`last_error`](Self::last_error) says so.
/// ```
/// use syrp_audio_alsa::AlsaDevice;
/// use syrp_device_api::{AudioDevice, AudioDeviceSetup, ChannelMask};
/// // alsa-lib's `null` PCM accepts everything and needs no sound card.
/// let mut dev = AlsaDevice::from_config("pcm.out { type null }", None, Some("out"));
/// dev.open(&AudioDeviceSetup::new(48e3, 256).with_outputs(ChannelMask::first(2)))?;
/// assert_eq!(dev.output_latency(), 512);
/// # Ok::<(), syrp_device_api::DeviceError>(())
/// ```
pub struct AlsaDevice {
    inner: Device<Alsa>,
}

impl AlsaDevice {
    /// A device from PCMs defined in `config`, a text in alsa-lib's configuration syntax that
    /// replaces the system's: `input` and `output` name PCMs defined there.
    ///
    /// The device is not in any list. Its id holds only the PCM names, so two texts that use the
    /// same names give equal ids; do not store one. If `config` cannot be read, the device has no channels
    /// and [`last_error`](Self::last_error) says why.
    /// ```
    /// use syrp_device_api::AudioDevice;
    /// let dev = syrp_audio_alsa::AlsaDevice::from_config("pcm.in { type null }", Some("in"), None);
    /// assert_eq!((dev.input_channel_names().len(), dev.output_channel_names().len()), (2, 0));
    /// ```
    #[must_use]
    pub fn from_config(config: &str, input: Option<&str>, output: Option<&str>) -> Self {
        let source = |name: &str| PcmSource::Config {
            config: config.to_owned(),
            name: name.to_owned(),
        };
        let names: Vec<&str> = input.into_iter().chain(output).collect();
        let id = DeviceId::new(format!("config:{}", names.join("+")));
        let info = DeviceInfo::new(id, names.join(" + "));
        let (capture, playback) = (input.map(source), output.map(source));
        AlsaDevice {
            inner: Device::new(Arc::new(Alsa), info, capture, playback, false),
        }
    }

    /// [`open`](AudioDevice::open) with the full error.
    ///
    /// # Errors
    /// [`AlsaError::Busy`], [`AlsaError::Unsupported`], [`AlsaError::Gone`] or
    /// [`AlsaError::OpenFailed`].
    /// ```
    /// use syrp_audio_alsa::{AlsaDevice, AlsaError};
    /// use syrp_device_api::AudioDeviceSetup;
    /// let mut dev = AlsaDevice::from_config("pcm.out { type null }", None, Some("out"));
    /// let half_hertz = AudioDeviceSetup::new(48_000.5, 256);
    /// assert!(matches!(dev.try_open(&half_hertz), Err(AlsaError::Unsupported { .. })));
    /// ```
    pub fn try_open(&mut self, setup: &AudioDeviceSetup) -> Result<(), AlsaError> {
        self.inner.open(setup)
    }

    /// [`start`](AudioDevice::start) with the full error.
    ///
    /// # Errors
    /// The contract's errors with their own codes, [`AlsaError::StreamFailed`],
    /// [`AlsaError::Gone`] or [`AlsaError::ThreadFailed`].
    /// ```
    /// use syrp_audio_api::{AudioBlock, AudioBlockMut};
    /// use syrp_device_api::{DeviceError, DeviceRtCtx};
    /// let mut dev = syrp_audio_alsa::AlsaDevice::from_config("", None, None);
    /// let callback = |_: AudioBlock<'_, f32>, _: AudioBlockMut<'_, f32>, _: &mut DeviceRtCtx<'_>| {};
    /// assert_eq!(dev.try_start(Box::new(callback)), Err(DeviceError::NotOpen.into()));
    /// ```
    pub fn try_start(&mut self, callback: Box<dyn AudioCallback>) -> Result<(), AlsaError> {
        self.inner.start(callback)
    }

    /// Why the last call failed, or why the stream stopped by itself.
    /// ```
    /// let dev = syrp_audio_alsa::AlsaDevice::from_config("pcm.out { type null }", None, Some("out"));
    /// assert_eq!(dev.last_error(), None);
    /// ```
    #[doc(alias = "getLastError")]
    #[must_use]
    pub fn last_error(&self) -> Option<AlsaError> {
        self.inner.last_error()
    }

    /// Whether the running audio thread got real-time priority.
    /// ```
    /// use syrp_thread::SchedulingStatus;
    /// let dev = syrp_audio_alsa::AlsaDevice::from_config("", None, None);
    /// assert_eq!(dev.realtime_status(), SchedulingStatus::NotRequested); // not running
    /// ```
    #[must_use]
    pub fn realtime_status(&self) -> SchedulingStatus {
        self.inner.realtime_status()
    }
}

impl AudioDevice for AlsaDevice {
    fn info(&self) -> &DeviceInfo {
        self.inner.info()
    }

    fn input_channel_names(&self) -> Vec<String> {
        self.inner.input_channel_names()
    }

    fn output_channel_names(&self) -> Vec<String> {
        self.inner.output_channel_names()
    }

    fn available_sample_rates(&self) -> Vec<f64> {
        self.inner.available_sample_rates()
    }

    fn available_buffer_sizes(&self) -> Vec<u32> {
        self.inner.available_buffer_sizes()
    }

    fn open(&mut self, setup: &AudioDeviceSetup) -> Result<(), DeviceError> {
        self.inner.open(setup).map_err(DeviceError::from)
    }

    fn close(&mut self) {
        self.inner.close();
    }

    fn current_setup(&self) -> Option<AudioDeviceSetup> {
        self.inner.setup()
    }

    fn start(&mut self, callback: Box<dyn AudioCallback>) -> Result<(), DeviceError> {
        self.inner.start(callback).map_err(DeviceError::from)
    }

    fn stop(&mut self) -> Option<Box<dyn AudioCallback>> {
        self.inner.stop()
    }

    fn is_running(&self) -> bool {
        self.inner.is_running()
    }

    fn input_latency(&self) -> u32 {
        self.inner.latency().0
    }

    fn output_latency(&self) -> u32 {
        self.inner.latency().1
    }

    fn xrun_count(&self) -> Option<u64> {
        Some(self.inner.xruns())
    }
}
