// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! WinMM's ports: their ids and names, and opening them through a [`WinMmDriver`].

use std::collections::{HashMap, HashSet};

use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::time::Duration;

use syrp_device_api::{DeviceId, DeviceInfo, MidiInput, MidiInputCallback};
use syrp_midi::{MidiData, MidiMessage, MidiMessageKind};

use crate::WindowsMidiError;
use crate::backend::{PortSource, Sender};
use crate::codec::pack_short;
use crate::driver::{ChangeSignal, Direction, OutputPort, PortRecord, Result, WinMmDriver};
use crate::input::OpenInput;

/// When to list the ports again after a device change. Windows reports the change before
/// WinMM's list shows it, which can take several seconds, so look more than once.
pub(crate) const RESCAN_DELAYS: [Duration; 4] = [
    Duration::from_millis(100),
    Duration::from_millis(500),
    Duration::from_millis(2000),
    Duration::from_millis(5000),
];

/// WinMM as a [`PortSource`].
pub(crate) struct WinMmPorts(pub(crate) Arc<dyn WinMmDriver>);

impl WinMmPorts {
    fn find(&self, direction: Direction, id: &DeviceId) -> Result<(u32, DeviceInfo)> {
        let records = self.0.ports(direction);
        let infos = identify(direction, &records);
        let mut ports = records.iter().map(|r| r.index).zip(infos);
        ports
            .find(|(_, info)| info.id() == id)
            .ok_or(WindowsMidiError::PortNotFound)
    }
}

impl PortSource for WinMmPorts {
    fn name(&self) -> &'static str {
        "WinMM"
    }

    fn list(&self, direction: Direction) -> Vec<DeviceInfo> {
        identify(direction, &self.0.ports(direction))
    }

    fn open_input(
        &self,
        id: &DeviceId,
        callback: Box<dyn MidiInputCallback>,
        removed: Arc<AtomicBool>,
    ) -> Result<Box<dyn MidiInput>> {
        let (index, info) = self.find(Direction::Input, id)?;
        let input = OpenInput::open(&self.0, index, info, callback, removed)?;
        Ok(Box::new(input))
    }

    fn open_output(&self, id: &DeviceId) -> Result<(DeviceInfo, Box<dyn Sender>)> {
        let (index, info) = self.find(Direction::Output, id)?;
        Ok((info, Box::new(WinMmSender(self.0.open_output(index)?))))
    }

    fn watch(&self, signal: ChangeSignal) -> Result<Box<dyn Send>> {
        self.0.watch(signal)
    }
}

struct WinMmSender(Box<dyn OutputPort>);

impl Sender for WinMmSender {
    fn send(&mut self, message: &MidiMessage) -> Result<()> {
        match message.kind() {
            MidiMessageKind::SysEx => self.0.send_long(message.bytes()),
            MidiMessageKind::Meta => Err(WindowsMidiError::NotSendable),
            _ => {
                let word = pack_short(message.bytes()).ok_or(WindowsMidiError::NotSendable)?;
                self.0.send_short(word)
            }
        }
    }
}

/// Gives each record a stable id and a unique name, in the order of `records`.
///
/// The id is the direction plus the device interface path, or plus the name for the software
/// ports that report no path. Ports sharing one (a device with several ports) are told apart
/// by a `|2`, `|3`... suffix in WinMM's order. A repeated name gets ` (2)`, ` (3)`... in id
/// order, so it does not depend on the order in which devices were plugged in.
pub(crate) fn identify(direction: Direction, records: &[PortRecord]) -> Vec<DeviceInfo> {
    let prefix = match direction {
        Direction::Input => "winmm-in",
        Direction::Output => "winmm-out",
    };
    let mut seen: HashMap<String, u32> = HashMap::new();
    let ids: Vec<String> = records
        .iter()
        .map(|r| {
            let base = match &r.interface {
                Some(path) => format!("{prefix}:{path}"),
                None => format!("{prefix}:name:{}", r.name),
            };
            let n = seen.entry(base.clone()).or_default();
            *n += 1;
            if *n == 1 { base } else { format!("{base}|{n}") }
        })
        .collect();

    let mut order: Vec<usize> = (0..records.len()).collect();
    order.sort_by(|&a, &b| ids[a].cmp(&ids[b]));
    let mut used = HashSet::new();
    let mut names = vec![String::new(); records.len()];
    for i in order {
        let base = &records[i].name;
        let mut name = base.clone();
        let mut n = 2;
        while !used.insert(name.clone()) {
            name = format!("{base} ({n})");
            n += 1;
        }
        names[i] = name;
    }
    ids.into_iter()
        .zip(names)
        .map(|(id, name)| DeviceInfo::new(DeviceId::new(id), name))
        .collect()
}
