// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! `MockPcm`: simulated PCMs that negotiate on any OS.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use syrp_audio_basics::convert::SampleFormat;

use crate::AlsaError;
use crate::pcm::{
    Backend, CardPcm, Direction, Errno, FORMATS, Hint, HwActual, HwCaps, HwRequest, Pcm, PcmSource,
    RATES,
};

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
    pub requests: Vec<HwRequest>,
    pub actual: Option<HwActual>,
    pub frame_bytes: usize,
    pub linked: bool,
    pub open: bool,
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
            requests: Vec::new(),
            actual: None,
            frame_bytes: 0,
            linked: false,
            open: false,
        }
    }
}

/// The simulated system: one capture and one playback PCM, and lists.
#[derive(Default)]
pub struct World {
    pub capture: Option<Sim>,
    pub playback: Option<Sim>,
    pub open_error: Option<Errno>,
    pub cards: Vec<CardPcm>,
    pub hints: Vec<Hint>,
    pub opened: Vec<String>,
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
}

pub struct MockPcm {
    mock: Mock,
    direction: Direction,
}

impl MockPcm {
    fn with<R>(&mut self, f: impl FnOnce(&mut Sim) -> R) -> R {
        let mut world = self.mock.world();
        f(world.side(self.direction).as_mut().unwrap())
    }
}

impl Drop for MockPcm {
    fn drop(&mut self) {
        self.with(|sim| sim.open = false);
    }
}

impl Pcm for MockPcm {
    fn caps(&mut self) -> Result<HwCaps, Errno> {
        self.with(|sim| Ok(sim.caps.clone()))
    }

    fn set_hw(&mut self, r: &HwRequest) -> Result<HwActual, Errno> {
        self.with(|sim| {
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
        let actual = self.with(|sim| sim.actual).unwrap();
        assert_eq!((avail_min, buffer), (actual.period, actual.buffer));
        Ok(())
    }

    fn link(&mut self, _other: &mut Self) -> Result<(), Errno> {
        self.with(|sim| sim.linked = true);
        Ok(())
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
