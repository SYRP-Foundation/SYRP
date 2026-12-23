// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! [`DeviceSetup`], and how its open fields are filled in for a real device.

use syrp_device_api::{AudioDevice, AudioDeviceSetup, ChannelMask, DeviceError, DeviceId};

/// The default sample rate is the lowest available one from this up.
const PREFERRED_RATE: f64 = 44_100.0;
/// The default buffer size is the smallest available one from this up: about 10 ms.
const PREFERRED_BUFFER: u32 = 480;

/// Which device the manager opens, and how.
///
/// It is the contract's [`AudioDeviceSetup`] plus the device, and every field can be left open:
/// a sample rate or buffer size of 0 and channels of `None` mean the device's default.
///
/// ```
/// use syrp_device_api::{ChannelMask, DeviceId};
/// use syrp_devices::DeviceSetup;
/// let setup = DeviceSetup::new(DeviceId::new("alsa:hw:USB"))
///     .with_sample_rate(48_000.0)
///     .with_outputs(ChannelMask::first(2));
/// assert_eq!(setup.buffer_size(), 0); // the default
/// ```
#[doc(alias = "AudioDeviceSetup")]
#[derive(Debug, Clone, PartialEq, Default)]
pub struct DeviceSetup {
    device: Option<DeviceId>,
    sample_rate: f64,
    buffer_size: u32,
    inputs: Option<ChannelMask>,
    outputs: Option<ChannelMask>,
}

impl DeviceSetup {
    /// Opens `device` with its defaults. [`DeviceSetup::default`] names no device.
    /// ```
    /// use syrp_device_api::DeviceId;
    /// let setup = syrp_devices::DeviceSetup::new(DeviceId::new("a"));
    /// assert_eq!(setup.device(), Some(&DeviceId::new("a")));
    /// assert_eq!(syrp_devices::DeviceSetup::default().device(), None);
    /// ```
    #[must_use]
    pub fn new(device: DeviceId) -> Self {
        DeviceSetup {
            device: Some(device),
            ..Self::default()
        }
    }

    /// The setup with another device, or with none.
    /// ```
    /// use syrp_device_api::DeviceId;
    /// let setup = syrp_devices::DeviceSetup::new(DeviceId::new("a")).with_device(None);
    /// assert_eq!(setup, syrp_devices::DeviceSetup::default());
    /// ```
    #[must_use]
    pub fn with_device(mut self, device: Option<DeviceId>) -> Self {
        self.device = device;
        self
    }

    /// The setup with this sample rate in Hz; 0 for the default.
    /// ```
    /// let setup = syrp_devices::DeviceSetup::default().with_sample_rate(96_000.0);
    /// assert_eq!(setup.sample_rate(), 96_000.0);
    /// ```
    #[must_use]
    pub fn with_sample_rate(mut self, sample_rate: f64) -> Self {
        self.sample_rate = sample_rate;
        self
    }

    /// The setup with this buffer size in frames; 0 for the default.
    /// ```
    /// let setup = syrp_devices::DeviceSetup::default().with_buffer_size(128);
    /// assert_eq!(setup.buffer_size(), 128);
    /// ```
    #[must_use]
    pub fn with_buffer_size(mut self, buffer_size: u32) -> Self {
        self.buffer_size = buffer_size;
        self
    }

    /// The setup with exactly these input channels.
    /// ```
    /// use syrp_device_api::ChannelMask;
    /// let setup = syrp_devices::DeviceSetup::default().with_inputs(ChannelMask::first(1));
    /// assert_eq!(setup.inputs(), Some(ChannelMask::first(1)));
    /// ```
    #[must_use]
    pub fn with_inputs(mut self, inputs: ChannelMask) -> Self {
        self.inputs = Some(inputs);
        self
    }

    /// The setup with exactly these output channels.
    /// ```
    /// use syrp_device_api::ChannelMask;
    /// let setup = syrp_devices::DeviceSetup::default().with_outputs(ChannelMask::first(1));
    /// assert_eq!(setup.outputs(), Some(ChannelMask::first(1)));
    /// ```
    #[must_use]
    pub fn with_outputs(mut self, outputs: ChannelMask) -> Self {
        self.outputs = Some(outputs);
        self
    }

    /// The setup with the device's default channels: as many of its first channels as
    /// [`initialise`](crate::AudioDeviceManager::initialise) asked for.
    /// ```
    /// use syrp_device_api::ChannelMask;
    /// let setup = syrp_devices::DeviceSetup::default().with_inputs(ChannelMask::first(1));
    /// assert_eq!(setup.with_default_channels().inputs(), None);
    /// ```
    #[doc(alias = "useDefaultInputChannels")]
    #[doc(alias = "useDefaultOutputChannels")]
    #[must_use]
    pub fn with_default_channels(mut self) -> Self {
        (self.inputs, self.outputs) = (None, None);
        self
    }

    /// The device, if one is named.
    /// ```
    /// assert!(syrp_devices::DeviceSetup::default().device().is_none());
    /// ```
    #[doc(alias = "outputDeviceName")]
    #[doc(alias = "inputDeviceName")]
    #[must_use]
    pub fn device(&self) -> Option<&DeviceId> {
        self.device.as_ref()
    }

    /// The sample rate in Hz, or 0 for the default.
    /// ```
    /// assert_eq!(syrp_devices::DeviceSetup::default().sample_rate(), 0.0);
    /// ```
    #[must_use]
    pub fn sample_rate(&self) -> f64 {
        self.sample_rate
    }

    /// The buffer size in frames, or 0 for the default.
    /// ```
    /// assert_eq!(syrp_devices::DeviceSetup::default().buffer_size(), 0);
    /// ```
    #[must_use]
    pub fn buffer_size(&self) -> u32 {
        self.buffer_size
    }

    /// The active input channels, or `None` for the default ones.
    /// ```
    /// assert_eq!(syrp_devices::DeviceSetup::default().inputs(), None);
    /// ```
    #[must_use]
    pub fn inputs(&self) -> Option<ChannelMask> {
        self.inputs
    }

    /// The active output channels, or `None` for the default ones.
    /// ```
    /// assert_eq!(syrp_devices::DeviceSetup::default().outputs(), None);
    /// ```
    #[must_use]
    pub fn outputs(&self) -> Option<ChannelMask> {
        self.outputs
    }

    /// What `device` is open with, or a setup without a device when it is closed.
    pub(crate) fn of(device: &dyn AudioDevice) -> Self {
        let Some(open) = device.current_setup() else {
            return Self::default();
        };
        DeviceSetup::new(device.info().id().clone())
            .with_sample_rate(open.sample_rate())
            .with_buffer_size(open.buffer_size())
            .with_inputs(open.inputs())
            .with_outputs(open.outputs())
    }

    /// This setup with every field left open that `device` does not offer.
    pub(crate) fn adapted_to(&self, device: &dyn AudioDevice) -> DeviceSetup {
        let mut setup = self.clone();
        if !device.available_sample_rates().contains(&setup.sample_rate) {
            setup.sample_rate = 0.0;
        }
        if !device.available_buffer_sizes().contains(&setup.buffer_size) {
            setup.buffer_size = 0;
        }
        let fits = |names: Vec<String>| {
            move |mask: &ChannelMask| usize::try_from(mask.span()).is_ok_and(|n| n <= names.len())
        };
        setup.inputs = setup.inputs.filter(fits(device.input_channel_names()));
        setup.outputs = setup.outputs.filter(fits(device.output_channel_names()));
        setup
    }

    /// Fills in the open fields from what `device` offers and checks the others, so that a
    /// setup that cannot work is refused before anything is closed. `needed` is how many input
    /// and output channels the defaults may have.
    pub(crate) fn resolve(
        &self,
        device: &dyn AudioDevice,
        needed: (u32, u32),
    ) -> Result<AudioDeviceSetup, DeviceError> {
        let rate = pick(
            &device.available_sample_rates(),
            self.sample_rate,
            0.0,
            PREFERRED_RATE,
        )?;
        let size = pick(
            &device.available_buffer_sizes(),
            self.buffer_size,
            0,
            PREFERRED_BUFFER,
        )?;
        let mask = |wanted: Option<ChannelMask>, needed: u32, names: Vec<String>| {
            let available = u32::try_from(names.len()).unwrap_or(u32::MAX);
            let mask = wanted.unwrap_or(ChannelMask::first(needed.min(available)));
            let fits = mask.span() <= available;
            fits.then_some(mask).ok_or(DeviceError::UnsupportedSetup)
        };
        Ok(AudioDeviceSetup::new(rate, size)
            .with_inputs(mask(self.inputs, needed.0, device.input_channel_names())?)
            .with_outputs(mask(self.outputs, needed.1, device.output_channel_names())?))
    }
}

/// `wanted` if it is on offer. If it is `open`: the first offer from `preferred` up, or else
/// the highest. `offers` ascend.
fn pick<T: Copy + PartialOrd>(
    offers: &[T],
    wanted: T,
    open: T,
    preferred: T,
) -> Result<T, DeviceError> {
    let found = if wanted == open {
        let enough = offers.iter().find(|&&v| v >= preferred);
        enough.or(offers.last())
    } else {
        offers.iter().find(|&&v| v == wanted)
    };
    found.copied().ok_or(DeviceError::UnsupportedSetup)
}
