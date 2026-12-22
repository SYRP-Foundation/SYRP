// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! `MockPcm`: scripted PCMs on simulated clocks. A blocking wait moves time forward, so the
//! engine runs on any OS as fast as the CPU allows. Nothing after `set_hw` allocates.

use std::collections::VecDeque;
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use syrp_audio_basics::convert::SampleFormat;

use crate::AlsaError;
use crate::pcm::{
    Backend, CardPcm, Direction, Errno, FORMATS, Hint, HwActual, HwCaps, HwRequest, Pcm, PcmSource,
    RATES,
};
use crate::watch::CardWatch;

/// The calls a script can make fail.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Op {
    Avail,
    Read,
    Write,
    Resume,
    Prepare,
    Start,
    Link,
}

/// One simulated PCM.
#[derive(Debug, Clone)]
pub struct Sim {
    pub caps: HwCaps,
    /// Channel counts the hardware refuses although they are in range.
    pub refused_channels: Vec<u32>,
    /// Periods are rounded to a multiple of this.
    pub period_step: u32,
    pub max_periods: u32,
    pub min_periods: u32,
    /// How much faster than nominal the clock runs, in parts per million.
    pub ppm: f64,
    /// The hardware pointer moves in steps of this many frames.
    pub grain: u64,
    /// Extra frames `delay` reports.
    pub hidden_delay: i64,
    /// Errors to return, each once `after` calls of `op` have passed.
    pub script: VecDeque<(Op, u32, Errno)>,
    pub requests: Vec<HwRequest>,
    pub actual: Option<HwActual>,
    pub frame_bytes: usize,
    pub running_since: Option<f64>,
    /// Frames moved by the application since `prepare`.
    pub moved: u64,
    /// Everything written, or the bytes to be read.
    pub data: Vec<u8>,
    pub read_at: usize,
    pub prepares: u32,
    pub starts: u32,
    pub linked: bool,
    pub open: bool,
    /// Never becomes ready, as if the hardware clock had stopped.
    pub stalled: bool,
}

impl Default for Sim {
    fn default() -> Self {
        Sim {
            caps: HwCaps {
                channels: (1, 2),
                rates: RATES.to_vec(),
                rate: (8_000, 384_000),
                period: (16, 8_192),
                formats: FORMATS.to_vec(),
            },
            refused_channels: Vec::new(),
            period_step: 1,
            max_periods: 32,
            min_periods: 2,
            ppm: 0.0,
            grain: 1,
            hidden_delay: 0,
            script: VecDeque::new(),
            requests: Vec::new(),
            actual: None,
            frame_bytes: 0,
            running_since: None,
            moved: 0,
            data: Vec::with_capacity(1 << 22),
            read_at: 0,
            prepares: 0,
            starts: 0,
            linked: false,
            open: false,
            stalled: false,
        }
    }
}

impl Sim {
    fn scripted(&mut self, op: Op) -> Result<(), Errno> {
        match self.script.iter_mut().find(|(o, ..)| *o == op) {
            Some((_, 0, _)) => {
                let at = self.script.iter().position(|(o, ..)| *o == op).unwrap();
                Err(self.script.remove(at).unwrap().2)
            }
            Some((_, after, _)) => {
                *after -= 1;
                Ok(())
            }
            None => Ok(()),
        }
    }

    fn buffer(&self) -> u64 {
        self.actual.map_or(0, |a| a.buffer.into())
    }

    /// Frames the hardware has moved since `start`.
    fn hardware(&self, now: f64) -> u64 {
        let since = self.running_since.map_or(0.0, |t| now - t);
        (since * (1.0 + self.ppm * 1e-6)) as u64 / self.grain * self.grain
    }

    fn avail(&mut self, direction: Direction, now: f64) -> Result<u64, Errno> {
        let hardware = self.hardware(now);
        let avail = match direction {
            Direction::Capture => hardware as i64 - self.moved as i64,
            Direction::Playback => self.buffer() as i64 + hardware as i64 - self.moved as i64,
        };
        if self.running_since.is_some() && avail > self.buffer() as i64 {
            self.running_since = None;
            return Err(Errno::PIPE);
        }
        Ok(avail.max(0) as u64)
    }
}

/// The simulated system: time in nominal frames, one capture and one playback PCM, and lists.
#[derive(Default)]
pub struct World {
    pub now: f64,
    pub capture: Option<Sim>,
    pub playback: Option<Sim>,
    pub open_error: Option<Errno>,
    pub cards: Vec<CardPcm>,
    pub hints: Vec<Hint>,
    pub opened: Vec<String>,
    pub watch: Option<Receiver<()>>,
}

impl World {
    fn side(&mut self, direction: Direction) -> &mut Option<Sim> {
        match direction {
            Direction::Capture => &mut self.capture,
            Direction::Playback => &mut self.playback,
        }
    }
}

/// A shared [`World`]; both the backend and the test's window on it.
#[derive(Clone, Default)]
pub struct Mock(Arc<Mutex<World>>);

impl Mock {
    pub fn new(capture: Option<Sim>, playback: Option<Sim>) -> Self {
        let mock = Mock::default();
        mock.world().capture = capture;
        mock.world().playback = playback;
        mock
    }

    pub fn world(&self) -> MutexGuard<'_, World> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn pcm(&self, direction: Direction) -> MockPcm {
        self.open(&PcmSource::Name("mock".into()), direction)
            .unwrap()
    }
}

impl Backend for Mock {
    type Pcm = MockPcm;

    fn cards(&self) -> Result<Vec<CardPcm>, AlsaError> {
        Ok(self.world().cards.clone())
    }

    fn hints(&self) -> Result<Vec<Hint>, AlsaError> {
        Ok(self.world().hints.clone())
    }

    fn open(&self, source: &PcmSource, direction: Direction) -> Result<MockPcm, Errno> {
        let mut world = self.world();
        if let Some(e) = world.open_error {
            return Err(e);
        }
        if let PcmSource::Name(name) = source {
            world.opened.push(format!("{direction:?} {name}"));
        }
        let sim = world.side(direction).as_mut().ok_or(Errno::NOENT)?;
        if std::mem::replace(&mut sim.open, true) {
            return Err(Errno::BUSY);
        }
        Ok(MockPcm {
            mock: self.clone(),
            direction,
        })
    }

    fn watch(&self) -> Result<Box<dyn CardWatch>, Errno> {
        let changes = self.world().watch.take().ok_or(Errno::INVAL)?;
        Ok(Box::new(MockWatch(changes)))
    }
}

struct MockWatch(Receiver<()>);

impl CardWatch for MockWatch {
    fn wait(&mut self, timeout: Duration) -> Result<bool, Errno> {
        match self.0.recv_timeout(timeout) {
            Ok(()) => Ok(true),
            Err(RecvTimeoutError::Timeout) => Ok(false),
            Err(RecvTimeoutError::Disconnected) => Err(Errno::INVAL),
        }
    }
}

pub struct MockPcm {
    mock: Mock,
    direction: Direction,
}

impl MockPcm {
    fn with<R>(&mut self, f: impl FnOnce(&mut Sim, f64) -> R) -> R {
        let mut world = self.mock.world();
        let now = world.now;
        f(world.side(self.direction).as_mut().unwrap(), now)
    }
}

impl Drop for MockPcm {
    fn drop(&mut self) {
        self.with(|sim, _| sim.open = false);
    }
}

impl Pcm for MockPcm {
    fn caps(&mut self) -> Result<HwCaps, Errno> {
        self.with(|sim, _| Ok(sim.caps.clone()))
    }

    fn set_hw(&mut self, r: &HwRequest) -> Result<HwActual, Errno> {
        self.with(|sim, _| {
            sim.requests.push(*r);
            let (channels, formats) = (sim.caps.channels, &sim.caps.formats);
            let fits = (channels.0..=channels.1).contains(&r.channels)
                && !sim.refused_channels.contains(&r.channels);
            if !fits || !formats.contains(&r.format) {
                return Err(Errno::INVAL);
            }
            let period = r.period.clamp(sim.caps.period.0, sim.caps.period.1);
            let period = period.next_multiple_of(sim.period_step);
            let actual = HwActual {
                rate: r.rate.clamp(sim.caps.rate.0, sim.caps.rate.1),
                period,
                buffer: period * r.periods.clamp(sim.min_periods, sim.max_periods),
            };
            sim.actual = Some(actual);
            sim.frame_bytes = r.channels as usize * r.format.bytes_per_sample();
            Ok(actual)
        })
    }

    fn set_sw(&mut self, avail_min: u32, buffer: u32) -> Result<(), Errno> {
        let actual = self.with(|sim, _| sim.actual).unwrap();
        assert_eq!((avail_min, buffer), (actual.period, actual.buffer));
        Ok(())
    }

    fn link(&mut self, _other: &mut Self) -> Result<(), Errno> {
        self.with(|sim, _| sim.scripted(Op::Link))?;
        self.with(|sim, _| sim.linked = true);
        Ok(())
    }

    fn prepare(&mut self) -> Result<(), Errno> {
        self.with(|sim, _| {
            sim.scripted(Op::Prepare)?;
            (sim.running_since, sim.moved) = (None, 0);
            sim.prepares += 1;
            Ok(())
        })
    }

    fn start(&mut self) -> Result<(), Errno> {
        let mut world = self.mock.world();
        let now = world.now;
        let sim = world.side(self.direction).as_mut().unwrap();
        sim.scripted(Op::Start)?;
        (sim.running_since, sim.starts) = (Some(now), sim.starts + 1);
        if sim.linked {
            let other = world.capture.as_mut().unwrap();
            (other.running_since, other.starts) = (Some(now), other.starts + 1);
        }
        Ok(())
    }

    fn halt(&mut self) -> Result<(), Errno> {
        self.with(|sim, _| sim.running_since = None);
        Ok(())
    }

    fn resume(&mut self) -> Result<(), Errno> {
        self.with(|sim, _| sim.scripted(Op::Resume))
    }

    fn wait(&mut self, timeout: Duration) -> Result<bool, Errno> {
        let mut world = self.mock.world();
        let now = world.now;
        let sim = world.side(self.direction).as_mut().unwrap();
        let actual = sim.actual.unwrap();
        // Time passes one frame at a time until a period is ready or the timeout is over.
        let end = now + timeout.as_secs_f64() * f64::from(actual.rate);
        let mut then = now;
        let ready = loop {
            let running = sim.running_since.is_some() && !sim.stalled;
            if running && sim.avail(self.direction, then)? >= actual.period.into() {
                break true;
            }
            if then >= end {
                break false;
            }
            then += 1.0;
        };
        world.now = then;
        Ok(ready)
    }

    fn avail(&mut self) -> Result<u32, Errno> {
        let direction = self.direction;
        self.with(|sim, now| {
            sim.scripted(Op::Avail)?;
            if sim.stalled {
                return Ok(0);
            }
            sim.avail(direction, now).map(|n| n as u32)
        })
    }

    fn delay(&mut self) -> Result<i64, Errno> {
        let direction = self.direction;
        self.with(|sim, now| {
            let avail = sim.avail(direction, now)? as i64;
            Ok(sim.hidden_delay
                + match direction {
                    Direction::Capture => avail,
                    Direction::Playback => sim.buffer() as i64 - avail,
                })
        })
    }

    fn read(&mut self, buf: &mut [u8]) -> Result<usize, Errno> {
        self.with(|sim, now| {
            sim.scripted(Op::Read)?;
            let ready = sim.avail(Direction::Capture, now)? as usize;
            let frames = ready.min(buf.len() / sim.frame_bytes);
            if frames == 0 {
                return Err(Errno::AGAIN);
            }
            // Beyond the scripted data the input is silent.
            for byte in &mut buf[..frames * sim.frame_bytes] {
                *byte = sim.data.get(sim.read_at).copied().unwrap_or(0);
                sim.read_at += 1;
            }
            sim.moved += frames as u64;
            Ok(frames)
        })
    }

    fn write(&mut self, buf: &[u8]) -> Result<usize, Errno> {
        self.with(|sim, now| {
            sim.scripted(Op::Write)?;
            let room = sim.avail(Direction::Playback, now)? as usize;
            let frames = room.min(buf.len() / sim.frame_bytes);
            if frames == 0 {
                return Err(Errno::AGAIN);
            }
            let bytes = &buf[..frames * sim.frame_bytes];
            assert!(sim.data.len() + bytes.len() <= sim.data.capacity());
            sim.data.extend_from_slice(bytes);
            sim.moved += frames as u64;
            Ok(frames)
        })
    }
}

/// A sound card's PCM for the lists.
pub fn card(id: &str, device: u32, playback: bool) -> CardPcm {
    CardPcm {
        card_id: id.into(),
        card_name: format!("{id} card"),
        device,
        pcm_name: "Analog".into(),
        playback,
    }
}

pub fn hint(name: &str, description: &str) -> Hint {
    Hint {
        name: name.into(),
        description: description.into(),
    }
}

/// `Sim` that accepts only `format`.
pub fn only(format: SampleFormat) -> Sim {
    let mut sim = Sim::default();
    sim.caps.formats = vec![format];
    sim
}
