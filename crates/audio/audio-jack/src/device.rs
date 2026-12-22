//! `JackDevice`: one client of ours, wired to the ports of another client.

use std::fmt;
use std::sync::Arc;

use syrp_device_api::{AudioCallback, AudioDevice, AudioDeviceSetup, DeviceError, DeviceInfo};

use crate::device_type::{Backend, DevicePorts, Signal, client_of};
use crate::engine::Engine;
use crate::server::{ClientEvents, JackClient, PortIo};
use crate::{JackError, PortDirection};

struct DeviceEvents {
    engine: Arc<Engine>,
    signal: Arc<Signal>,
}

impl ClientEvents for DeviceEvents {
    fn process(&self, frames: usize, io: &mut dyn PortIo) {
        self.engine.process(frames, io);
    }

    fn xrun(&self) {
        self.engine.add_xrun();
    }

    fn shutdown(&self) {
        self.engine.set_lost();
        self.signal.raise(Signal::LOST);
    }
}

struct Open {
    client: Box<dyn JackClient>,
    engine: Arc<Engine>,
    setup: AudioDeviceSetup,
}

/// A JACK client seen as an audio device. Create it with
/// [`JackDeviceType::create_jack`](crate::JackDeviceType::create_jack) or through
/// [`AudioDeviceType::create`](syrp_device_api::AudioDeviceType::create).
///
/// While open it is a JACK client with one port per active channel: `in_<n>` and `out_<n>`,
/// where `<n>` is the device channel plus one. It plays silence until a callback is started.
/// When the server stops, or the client this device stands for quits, the callback gets
/// `stopped`, the device closes, and later calls fail with [`DeviceError::Disconnected`];
/// `open` works again once it is back.
/// ```no_run
/// use syrp_audio_jack::JackDeviceType;
/// use syrp_device_api::{AudioDevice, AudioDeviceSetup, AudioDeviceType, ChannelMask};
/// let jack = JackDeviceType::new();
/// let mut dev = jack.create_jack(&jack.default_device().expect("a JACK server"))?;
/// let (rate, size) = (dev.available_sample_rates()[0], dev.available_buffer_sizes()[0]);
/// dev.open_jack(&AudioDeviceSetup::new(rate, size).with_outputs(ChannelMask::first(2)))?;
/// println!("running as {:?}", dev.client_name());
/// # Ok::<(), syrp_audio_jack::JackError>(())
/// ```
pub struct JackDevice {
    shared: Arc<Backend>,
    info: DeviceInfo,
    ports: DevicePorts,
    open: Option<Open>,
}

impl JackDevice {
    pub(crate) fn new(shared: Arc<Backend>, info: DeviceInfo, ports: DevicePorts) -> Self {
        JackDevice {
            shared,
            info,
            ports,
            open: None,
        }
    }

    /// The open device, unless its server has gone.
    fn live(&self) -> Option<&Open> {
        self.open.as_ref().filter(|o| !o.engine.is_lost())
    }

    /// The name of this device's own JACK client while it is open. Its ports are
    /// `<name>:in_<n>` and `<name>:out_<n>`.
    /// ```no_run
    /// # let jack = syrp_audio_jack::JackDeviceType::new();
    /// # use syrp_device_api::AudioDeviceType;
    /// let dev = jack.create_jack(&jack.default_device().unwrap())?;
    /// assert_eq!(dev.client_name(), None);
    /// # Ok::<(), syrp_audio_jack::JackError>(())
    /// ```
    #[must_use]
    pub fn client_name(&self) -> Option<&str> {
        self.live().map(|o| o.client.name())
    }

    /// Opens the device, like [`AudioDevice::open`], but returns the full error.
    ///
    /// # Errors
    /// [`DeviceError::UnsupportedSetup`] (wrapped) for a rate or size other than the server's
    /// or a channel the device lacks, [`DeviceError::Disconnected`] (wrapped) if the client
    /// this device stands for has gone, or the JACK failure itself.
    /// ```no_run
    /// # let jack = syrp_audio_jack::JackDeviceType::new();
    /// # use syrp_device_api::{AudioDeviceSetup, AudioDeviceType};
    /// let mut dev = jack.create_jack(&jack.default_device().unwrap())?;
    /// assert!(dev.open_jack(&AudioDeviceSetup::new(1.0, 1)).is_err());
    /// # Ok::<(), syrp_audio_jack::JackError>(())
    /// ```
    pub fn open_jack(&mut self, setup: &AudioDeviceSetup) -> Result<(), JackError> {
        self.close();
        self.ports = self
            .shared
            .device_ports(self.info.name())?
            .ok_or(DeviceError::Disconnected)?;
        let engine = Arc::new(Engine::new());
        self.shared.watch(&engine, self.info.name());
        let events = Arc::new(DeviceEvents {
            engine: Arc::clone(&engine),
            signal: Arc::clone(&self.shared.signal),
        });
        let mut client = self.shared.open_client(events)?;
        match self.wire(&mut *client, setup) {
            Ok(()) => {
                let setup = *setup;
                self.open = Some(Open {
                    client,
                    engine,
                    setup,
                });
                Ok(())
            }
            Err(e) => {
                self.shared.close_client(client);
                Err(e)
            }
        }
    }

    /// Registers, activates and connects the ports for `setup`.
    fn wire(&self, client: &mut dyn JackClient, setup: &AudioDeviceSetup) -> Result<(), JackError> {
        let DevicePorts { sources, sinks } = &self.ports;
        let supported = setup.sample_rate() == f64::from(client.sample_rate())
            && setup.buffer_size() == client.buffer_size()
            && setup.inputs().span() as usize <= sources.len()
            && setup.outputs().span() as usize <= sinks.len();
        if !supported {
            return Err(DeviceError::UnsupportedSetup.into());
        }
        for c in setup.inputs().iter() {
            client.register(&format!("in_{}", c + 1), PortDirection::Input)?;
        }
        for c in setup.outputs().iter() {
            client.register(&format!("out_{}", c + 1), PortDirection::Output)?;
        }
        client.activate()?;
        if self.shared.options.auto_connect() {
            let name = client.name().to_owned();
            for c in setup.inputs().iter() {
                client.connect(&sources[c as usize], &format!("{name}:in_{}", c + 1))?;
            }
            for c in setup.outputs().iter() {
                client.connect(&format!("{name}:out_{}", c + 1), &sinks[c as usize])?;
            }
        }
        Ok(())
    }

    fn latency(&self, direction: PortDirection, active: u32) -> u32 {
        self.live().filter(|_| active > 0).map_or(0, |o| {
            o.client
                .latency(direction)
                .saturating_add(o.client.buffer_size())
        })
    }
}

/// Port names without their client prefix.
fn short_names(ports: &[String]) -> Vec<String> {
    let short = |p: &String| p[client_of(p).len()..].trim_start_matches(':').to_owned();
    ports.iter().map(short).collect()
}

impl fmt::Debug for JackDevice {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("JackDevice")
            .field("info", &self.info)
            .field("setup", &self.current_setup())
            .finish_non_exhaustive()
    }
}

impl Drop for JackDevice {
    fn drop(&mut self) {
        self.close();
    }
}

impl AudioDevice for JackDevice {
    fn info(&self) -> &DeviceInfo {
        &self.info
    }

    fn input_channel_names(&self) -> Vec<String> {
        short_names(&self.ports.sources)
    }

    fn output_channel_names(&self) -> Vec<String> {
        short_names(&self.ports.sinks)
    }

    fn available_sample_rates(&self) -> Vec<f64> {
        let rate = self.shared.with_control(|c| f64::from(c.sample_rate()));
        rate.into_iter().collect()
    }

    fn available_buffer_sizes(&self) -> Vec<u32> {
        let size = self.shared.with_control(|c| c.buffer_size());
        size.into_iter().collect()
    }

    fn open(&mut self, setup: &AudioDeviceSetup) -> Result<(), DeviceError> {
        Ok(self.open_jack(setup)?)
    }

    fn close(&mut self) {
        drop(self.stop());
        if let Some(open) = self.open.take() {
            self.shared.close_client(open.client);
        }
    }

    fn current_setup(&self) -> Option<AudioDeviceSetup> {
        self.live().map(|o| o.setup)
    }

    fn start(&mut self, callback: Box<dyn AudioCallback>) -> Result<(), DeviceError> {
        let open = self.open.as_ref().ok_or(DeviceError::NotOpen)?;
        open.engine.start(callback, &open.setup)
    }

    fn stop(&mut self) -> Option<Box<dyn AudioCallback>> {
        self.open.as_ref()?.engine.take()
    }

    fn is_running(&self) -> bool {
        self.open.as_ref().is_some_and(|o| o.engine.is_running())
    }

    fn input_latency(&self) -> u32 {
        let active = self.current_setup().map_or(0, |s| s.inputs().count());
        self.latency(PortDirection::Input, active)
    }

    fn output_latency(&self) -> u32 {
        let active = self.current_setup().map_or(0, |s| s.outputs().count());
        self.latency(PortDirection::Output, active)
    }

    fn xrun_count(&self) -> Option<u64> {
        Some(self.open.as_ref().map_or(0, |o| o.engine.xruns()))
    }
}
