// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! How the endpoints of Windows MIDI Services appear as MIDI 1.0 ports.
//!
//! An endpoint is one two-way stream with up to 16 groups. Microsoft's porting guide equates a
//! MIDI 1.0 port with an endpoint, a group and a direction, which is the model here.

use syrp_device_api::{DeviceId, DeviceInfo};

use crate::driver::Direction;

/// Which way a block's data goes, seen from the device as the service reports it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum BlockDirection {
    /// The device receives: an output port here.
    Input,
    /// The device sends: an input port here.
    Output,
    Both,
}

/// A function block or group terminal block.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Block {
    /// Empty while the device has not sent it yet.
    pub(crate) name: String,
    pub(crate) direction: BlockDirection,
    /// 0 to 15.
    pub(crate) first_group: u8,
    pub(crate) group_count: u8,
    pub(crate) active: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Endpoint {
    pub(crate) id: String,
    pub(crate) name: String,
    pub(crate) function_blocks: Vec<Block>,
    pub(crate) terminal_blocks: Vec<Block>,
}

impl Endpoint {
    /// Function blocks replace group terminal blocks if there are any; the two are never
    /// merged, as they describe the same groups.
    fn blocks(&self) -> &[Block] {
        if self.function_blocks.is_empty() {
            &self.terminal_blocks
        } else {
            &self.function_blocks
        }
    }
}

/// One MIDI 1.0 port of an endpoint.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct GroupPort {
    pub(crate) info: DeviceInfo,
    pub(crate) endpoint: String,
    pub(crate) group: u8,
}

/// The ports of `endpoints` in `direction`: one for each group an active block covers, in group
/// order. Ids hold the endpoint's id and the group, never a name, as users can rename both.
pub(crate) fn group_ports(direction: Direction, endpoints: &[Endpoint]) -> Vec<GroupPort> {
    let (prefix, wanted) = match direction {
        Direction::Input => ("wms-in", BlockDirection::Output),
        Direction::Output => ("wms-out", BlockDirection::Input),
    };
    let mut ports = Vec::new();
    for endpoint in endpoints {
        for group in 0..16_u8 {
            let covers = |b: &&Block| {
                b.active
                    && (b.direction == wanted || b.direction == BlockDirection::Both)
                    && (u16::from(b.first_group)
                        ..u16::from(b.first_group) + u16::from(b.group_count))
                        .contains(&u16::from(group))
            };
            let Some(block) = endpoint.blocks().iter().find(covers) else {
                continue;
            };
            let id = DeviceId::new(format!("{prefix}:{}|{group}", endpoint.id));
            // People count groups from 1.
            let name = if block.name.is_empty() {
                format!("{} (Group {})", endpoint.name, group + 1)
            } else {
                format!("{} (Group {}, {})", endpoint.name, group + 1, block.name)
            };
            ports.push(GroupPort {
                info: DeviceInfo::new(id, name),
                endpoint: endpoint.id.clone(),
                group,
            });
        }
    }
    ports
}
