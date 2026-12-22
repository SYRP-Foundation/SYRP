//! `PipeWireDevice`: one node of ours, linked port by port to a sink, a source or both.

use std::fmt;
use std::sync::Arc;
use std::time::{Duration, Instant};

use syrp_device_api::{
    AudioCallback, AudioDevice, AudioDeviceSetup, ChannelMask, DeviceError, DeviceInfo,
};

use crate::PipeWireError;
use crate::device_type::{Backend, Connected};
use crate::engine::Engine;
use crate::graph::{Graph, Port};
use crate::seam::{Link, NodeEvents, NodeSpec, PwNode};

/// How long each step of `open` may take. The daemon normally needs a few milliseconds.
/// The mock daemon answers at once, so its tests of missing answers need not wait as long.
const STEP_LIMIT: Duration = Duration::from_millis(if cfg!(test) { 300 } else { 5000 });
/// How many cycles the graph gets to adopt the requested rate and quantum.
const SETTLE_CYCLES: u32 = 32;

struct Open {
    node: Box<dyn PwNode>,
    engine: Arc<Engine>,
    setup: AudioDeviceSetup,
}

/// The device's ports, in channel order.
#[derive(Default)]
struct DevicePorts {
    /// Ports that send audio: the device's input channels.
    sources: Vec<Port>,
    /// Ports that receive audio: the device's output channels.
    sinks: Vec<Port>,
}

/// A PipeWire sink, source or pair of them as an audio device. Create it with
/// [`PipeWireDeviceType::create_pipewire`](crate::PipeWireDeviceType::create_pipewire),
/// [`create_duplex`](crate::PipeWireDeviceType::create_duplex) or
/// [`AudioDeviceType::create`](syrp_device_api::AudioDeviceType::create).
///
/// While open it is a node with one port per active channel, linked to the device's ports. It
/// plays silence until a callback is started. PipeWire decides the quantum for the whole graph:
/// `open` asks for the setup's buffer size, and
/// [`current_setup`](AudioDevice::current_setup) reports the size the graph granted. If the
/// quantum grows later, the callback gets several blocks per cycle. When the node or the daemon
/// goes away, or the graph's rate changes, the callback gets `stopped`, the device closes, and
/// later calls fail with [`DeviceError::Disconnected`] until `open` works again.
/// ```no_run
/// use syrp_audio_pipewire::PipeWireDeviceType;
/// use syrp_device_api::{AudioDevice, AudioDeviceSetup, AudioDeviceType, ChannelMask};
/// let pipewire = PipeWireDeviceType::new();
/// let id = pipewire.default_device().expect("a sink");
/// let mut dev = pipewire.create_pipewire(&id)?;
/// dev.open_pipewire(&AudioDeviceSetup::new(48e3, 256).with_outputs(ChannelMask::first(2)))?;
/// println!("running with {:?}", dev.current_setup());
/// # Ok::<(), syrp_audio_pipewire::PipeWireError>(())
/// ```
pub struct PipeWireDevice {
    backend: Arc<Backend>,
    info: DeviceInfo,
    /// The node to record from when it is not the one in `info`.
    input: Option<String>,
    open: Option<Open>,
}

impl PipeWireDevice {
    pub(crate) fn new(backend: Arc<Backend>, info: DeviceInfo, input: Option<String>) -> Self {
        PipeWireDevice {
            backend,
            info,
            input,
            open: None,
        }
    }

    /// The device's ports now, or `None` if one of its nodes has gone.
    fn ports(&self, graph: &Graph) -> Option<DevicePorts> {
        let output = graph.node(self.info.id().as_str())?;
        let sources = match &self.input {
            Some(name) => graph.capture_ports(graph.node(name)?),
            // A sink alone has no inputs; its monitor is opened only on request.
            None if output.class == crate::graph::Class::Sink => Vec::new(),
            None => graph.capture_ports(output),
        };
        let mut ports = DevicePorts {
            sources,
            sinks: graph.playback_ports(output),
        };
        let max = ChannelMask::MAX_CHANNELS as usize;
        ports.sources.truncate(max);
        ports.sinks.truncate(max);
        Some(ports)
    }

    fn channel_names(&self, pick: impl FnOnce(DevicePorts) -> Vec<Port>) -> Vec<String> {
        let ports = self.backend.read(|g| self.ports(g)).ok().flatten();
        let ports = pick(ports.unwrap_or_default());
        ports.into_iter().map(|p| p.label).collect()
    }

    /// The open device, unless its node has gone.
    fn live(&self) -> Option<&Open> {
        self.open.as_ref().filter(|o| !o.engine.is_lost())
    }

    /// Opens the device, like [`AudioDevice::open`], but returns the full error.
    ///
    /// # Errors
    /// [`DeviceError::UnsupportedSetup`] (wrapped) for a rate or size the daemon does not
    /// offer, a rate the running graph refuses, or a channel the device lacks;
    /// [`DeviceError::Disconnected`] (wrapped) if a node has gone; or the PipeWire failure.
    /// ```no_run
    /// # let pipewire = syrp_audio_pipewire::PipeWireDeviceType::new();
    /// # use syrp_device_api::{AudioDeviceSetup, AudioDeviceType};
    /// let mut dev = pipewire.create_pipewire(&pipewire.default_device().unwrap())?;
    /// assert!(dev.open_pipewire(&AudioDeviceSetup::new(1.0, 1)).is_err());
    /// # Ok::<(), syrp_audio_pipewire::PipeWireError>(())
    /// ```
    pub fn open_pipewire(&mut self, setup: &AudioDeviceSetup) -> Result<(), PipeWireError> {
        self.close();
        let connected = self.backend.connect()?;
        let (ports, rates, sizes) = connected
            .feed
            .read(|g| (self.ports(g), g.rates(), g.sizes()));
        let ports = ports.ok_or(DeviceError::Disconnected)?;
        let rate = rates.iter().find(|r| f64::from(**r) == setup.sample_rate());
        let supported = sizes.contains(&setup.buffer_size())
            && setup.inputs().span() as usize <= ports.sources.len()
            && setup.outputs().span() as usize <= ports.sinks.len();
        let rate = *rate
            .filter(|_| supported)
            .ok_or(DeviceError::UnsupportedSetup)?;

        let engine = Arc::new(Engine::new());
        let mut nodes = vec![self.info.id().as_str().to_owned()];
        nodes.extend(self.input.clone());
        self.backend.watch(&engine, nodes);
        let name = |prefix: &str, c: u32| format!("{prefix}_{}", c + 1);
        let spec = NodeSpec {
            name: self.backend.options.node_name().to_owned(),
            rate,
            frames: setup.buffer_size(),
            inputs: setup.inputs().iter().map(|c| name("in", c)).collect(),
            outputs: setup.outputs().iter().map(|c| name("out", c)).collect(),
        };
        let events = NodeEvents {
            engine: Arc::clone(&engine),
            signal: Arc::clone(&self.backend.signal),
        };
        let mut node = Arc::clone(&connected.connection).open_node(&spec, events)?;
        wire(&connected, &mut *node, &spec, setup, &ports)?;
        let frames = settle(&engine, rate, setup.buffer_size())?;
        let setup = AudioDeviceSetup::new(setup.sample_rate(), frames)
            .with_inputs(setup.inputs())
            .with_outputs(setup.outputs());
        self.open = Some(Open {
            node,
            engine,
            setup,
        });
        Ok(())
    }

    fn latency(&self, active: impl FnOnce(&AudioDeviceSetup) -> ChannelMask) -> u32 {
        self.live()
            .filter(|o| active(&o.setup).count() > 0)
            .map_or(0, |o| {
                o.setup.buffer_size().saturating_add(o.engine.delay())
            })
    }
}

/// Links the ports of `node` to the device's and waits until every link exists.
fn wire(
    connected: &Connected,
    node: &mut dyn PwNode,
    spec: &NodeSpec,
    setup: &AudioDeviceSetup,
    ports: &DevicePorts,
) -> Result<(), PipeWireError> {
    let feed = &connected.feed;
    let deadline = Instant::now() + STEP_LIMIT;
    let id = loop {
        if let Some(id) = node.id() {
            break id;
        }
        if feed.read(|g| g.dead) {
            return Err(DeviceError::Disconnected.into());
        }
        if Instant::now() > deadline {
            return Err(PipeWireError::Timeout {
                step: "creating the node",
            });
        }
        std::thread::sleep(Duration::from_millis(1));
    };
    let own = |g: &Graph, names: &[String]| -> Option<Vec<u32>> {
        let found = names.iter().map(|n| g.port(id, n).map(|p| p.id));
        found.collect()
    };
    let (inputs, outputs) = feed
        .wait(STEP_LIMIT, |g| {
            Some((own(g, &spec.inputs)?, own(g, &spec.outputs)?))
        })
        .ok_or(PipeWireError::Timeout {
            step: "creating the ports",
        })?;
    let mut links: Vec<Link> = Vec::new();
    for (c, port) in setup.inputs().iter().zip(inputs) {
        let source = &ports.sources[c as usize];
        links.push(((source.node, source.id), (id, port)));
    }
    for (c, port) in setup.outputs().iter().zip(outputs) {
        let sink = &ports.sinks[c as usize];
        links.push(((id, port), (sink.node, sink.id)));
    }
    for link in &links {
        node.link(*link)?;
    }
    let all = |g: &Graph| links.iter().all(|(o, i)| g.is_linked(o.1, i.1));
    feed.wait(STEP_LIMIT, |g| all(g).then_some(()))
        .ok_or(PipeWireError::LinkFailed)
}

/// Waits for the graph to run at `rate` with `frames` per cycle, or to have had time to, and
/// returns the frames it runs with.
fn settle(engine: &Engine, rate: u32, frames: u32) -> Result<u32, PipeWireError> {
    let deadline = Instant::now() + STEP_LIMIT;
    loop {
        if engine.is_lost() {
            return Err(DeviceError::Disconnected.into());
        }
        match engine.granted() {
            Some((r, f, _)) if (r, f) == (rate, frames) => return Ok(frames),
            Some((r, f, cycles)) if cycles >= SETTLE_CYCLES => {
                let ok = r == rate && f > 0;
                return ok.then_some(f).ok_or(DeviceError::UnsupportedSetup.into());
            }
            _ if Instant::now() > deadline => {
                return Err(PipeWireError::Timeout {
                    step: "starting the graph",
                });
            }
            _ => std::thread::sleep(Duration::from_millis(1)),
        }
    }
}

impl fmt::Debug for PipeWireDevice {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PipeWireDevice")
            .field("info", &self.info)
            .field("input", &self.input)
            .field("setup", &self.current_setup())
            .finish_non_exhaustive()
    }
}

impl Drop for PipeWireDevice {
    fn drop(&mut self) {
        self.close();
    }
}

impl AudioDevice for PipeWireDevice {
    fn info(&self) -> &DeviceInfo {
        &self.info
    }

    fn input_channel_names(&self) -> Vec<String> {
        self.channel_names(|p| p.sources)
    }

    fn output_channel_names(&self) -> Vec<String> {
        self.channel_names(|p| p.sinks)
    }

    fn available_sample_rates(&self) -> Vec<f64> {
        let rates = self.backend.read(Graph::rates).unwrap_or_default();
        rates.into_iter().map(f64::from).collect()
    }

    fn available_buffer_sizes(&self) -> Vec<u32> {
        self.backend.read(Graph::sizes).unwrap_or_default()
    }

    fn open(&mut self, setup: &AudioDeviceSetup) -> Result<(), DeviceError> {
        Ok(self.open_pipewire(setup)?)
    }

    fn close(&mut self) {
        drop(self.stop());
        if let Some(open) = self.open.take() {
            // Ends the data thread's cycles.
            drop(open.node);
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
        self.latency(AudioDeviceSetup::inputs)
    }

    fn output_latency(&self) -> u32 {
        self.latency(AudioDeviceSetup::outputs)
    }

    fn xrun_count(&self) -> Option<u64> {
        Some(self.open.as_ref().map_or(0, |o| o.engine.xruns()))
    }
}
