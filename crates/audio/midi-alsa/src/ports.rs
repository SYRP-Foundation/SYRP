// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! The list of other clients' ports: which count as devices, their ids and their names.

use std::fmt::Write;

use syrp_device_api::{DeviceChange, DeviceId, DeviceInfo};

use crate::event::Addr;

/// Sequencer port capability bits.
pub(crate) mod caps {
    pub(crate) const READ: u32 = 1 << 0;
    pub(crate) const WRITE: u32 = 1 << 1;
    pub(crate) const SUBS_READ: u32 = 1 << 5;
    pub(crate) const SUBS_WRITE: u32 = 1 << 6;
    pub(crate) const NO_EXPORT: u32 = 1 << 7;
    pub(crate) const INACTIVE: u32 = 1 << 8;
    pub(crate) const UMP_ENDPOINT: u32 = 1 << 9;
}

const INPUT: u32 = caps::READ | caps::SUBS_READ;
const OUTPUT: u32 = caps::WRITE | caps::SUBS_WRITE;
/// Ports that are private, switched off, or a UMP device's all-groups port, whose groups have
/// ports of their own.
const HIDDEN: u32 = caps::NO_EXPORT | caps::INACTIVE | caps::UMP_ENDPOINT;

/// Which way MIDI flows, seen from this program.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Direction {
    Input,
    Output,
}

impl Direction {
    const fn caps(self) -> u32 {
        match self {
            Direction::Input => INPUT,
            Direction::Output => OUTPUT,
        }
    }
}

/// A port as the sequencer describes it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PortDesc {
    pub(crate) addr: Addr,
    pub(crate) client_name: String,
    pub(crate) port_name: String,
    pub(crate) caps: u32,
}

impl PortDesc {
    fn offers(&self, direction: Direction) -> bool {
        self.caps & HIDDEN == 0 && self.caps & direction.caps() == direction.caps()
    }

    fn is_device(&self) -> bool {
        self.offers(Direction::Input) || self.offers(Direction::Output)
    }

    fn same_port(&self, other: &PortDesc) -> bool {
        self.addr == other.addr
            && self.client_name == other.client_name
            && self.port_name == other.port_name
    }
}

/// The id of the `nth` port (from 1) with these names: `alsa-seq:<client>/<port>`, then `#2` and
/// so on for further ports of the same names. `%`, `/` and `#` in names are written as `%25`,
/// `%2F` and `%23`, so different names never give the same id.
pub(crate) fn device_id(client_name: &str, port_name: &str, nth: usize) -> DeviceId {
    escaped_id("alsa-seq:", client_name, port_name, nth)
}

/// The id of the `nth` UMP endpoint with this name and product instance id, in the same form.
pub(crate) fn ump_device_id(name: &str, product_instance_id: &str, nth: usize) -> DeviceId {
    escaped_id("alsa-ump:", name, product_instance_id, nth)
}

fn escaped_id(prefix: &str, first: &str, second: &str, nth: usize) -> DeviceId {
    let mut id = String::from(prefix);
    for (i, name) in [first, second].into_iter().enumerate() {
        if i == 1 {
            id.push('/');
        }
        for c in name.chars() {
            match c {
                '%' => id.push_str("%25"),
                '/' => id.push_str("%2F"),
                '#' => id.push_str("%23"),
                _ => id.push(c),
            }
        }
    }
    if nth > 1 {
        // Writing to a string cannot fail.
        let _ = write!(id, "#{nth}");
    }
    DeviceId::new(id)
}

/// The name shown to users: the port's name, after the client's unless it starts with that.
pub(crate) fn display_name(client_name: &str, port_name: &str) -> String {
    if port_name.starts_with(client_name) {
        port_name.to_owned()
    } else if port_name.is_empty() {
        client_name.to_owned()
    } else {
        format!("{client_name}: {port_name}")
    }
}

#[derive(Debug)]
struct Entry {
    desc: PortDesc,
    id: DeviceId,
}

/// The ports known so far. A port keeps the id it was first given for as long as it exists, even
/// when an earlier port of the same names goes away.
#[derive(Debug, Default)]
pub(crate) struct Registry {
    entries: Vec<Entry>,
}

impl Registry {
    /// Takes in the current ports and returns what changed, removals first, with the addresses
    /// of the ports that are gone.
    pub(crate) fn update(&mut self, mut now: Vec<PortDesc>) -> (Vec<Addr>, Vec<DeviceChange>) {
        now.retain(PortDesc::is_device);
        now.sort_by_key(|p| p.addr);
        let (gone, mut changes) = self.remove(|old| !now.iter().any(|new| new.same_port(old)));
        for desc in now {
            if let Some(entry) = self.entries.iter_mut().find(|e| e.desc.addr == desc.addr) {
                entry.desc = desc;
                continue;
            }
            // One of the first `entries.len() + 1` ids is free.
            let id = (1..)
                .map(|nth| device_id(&desc.client_name, &desc.port_name, nth))
                .find(|id| self.entries.iter().all(|e| e.id != *id));
            if let Some(id) = id {
                changes.push(DeviceChange::Added(id.clone()));
                self.entries.push(Entry { desc, id });
            }
        }
        self.entries.sort_by_key(|e| e.desc.addr);
        (gone, changes)
    }

    /// Removes the ports `which` picks.
    pub(crate) fn remove(
        &mut self,
        which: impl Fn(&PortDesc) -> bool,
    ) -> (Vec<Addr>, Vec<DeviceChange>) {
        let (mut gone, mut changes) = (Vec::new(), Vec::new());
        self.entries.retain(|entry| {
            let remove = which(&entry.desc);
            if remove {
                gone.push(entry.desc.addr);
                changes.push(DeviceChange::Removed(entry.id.clone()));
            }
            !remove
        });
        (gone, changes)
    }

    /// The devices of one direction, in address order.
    pub(crate) fn list(&self, direction: Direction) -> Vec<DeviceInfo> {
        self.offering(direction).map(Entry::info).collect()
    }

    /// Finds a device by id.
    pub(crate) fn find(&self, id: &DeviceId, direction: Direction) -> Option<(Addr, DeviceInfo)> {
        let entry = self.offering(direction).find(|e| e.id == *id)?;
        Some((entry.desc.addr, entry.info()))
    }

    fn offering(&self, direction: Direction) -> impl Iterator<Item = &Entry> {
        self.entries
            .iter()
            .filter(move |e| e.desc.offers(direction))
    }
}

impl Entry {
    fn info(&self) -> DeviceInfo {
        let desc = &self.desc;
        DeviceInfo::new(
            self.id.clone(),
            display_name(&desc.client_name, &desc.port_name),
        )
    }
}
