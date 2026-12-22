// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! Ids and names for the ports WinMM lists.

use std::collections::{HashMap, HashSet};

use syrp_device_api::{DeviceId, DeviceInfo};

use crate::driver::{Direction, PortRecord};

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
