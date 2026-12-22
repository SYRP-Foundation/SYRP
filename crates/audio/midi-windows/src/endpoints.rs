// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! How the endpoints of Windows MIDI Services appear as MIDI 1.0 ports.
//!
//! An endpoint is one two-way stream with up to 16 groups. Microsoft's porting guide equates a
//! MIDI 1.0 port with an endpoint, a group and a direction, which is the model here.

use syrp_device_api::{DeviceId, DeviceInfo};

use crate::driver::Direction;
use crate::{UmpDirection, UmpEndpointDetails, UmpEndpointInfo, UmpFunctionBlock, UmpProtocol};

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Endpoint {
    pub(crate) id: String,
    pub(crate) name: String,
    pub(crate) protocol: UmpProtocol,
    /// With the function blocks. `None` if the device has not described itself.
    pub(crate) details: Option<UmpEndpointDetails>,
    /// Group terminal blocks, which USB devices have.
    pub(crate) terminal_blocks: Vec<UmpFunctionBlock>,
}

impl Endpoint {
    /// Function blocks replace group terminal blocks if there are any; the two are never
    /// merged, as they describe the same groups.
    fn blocks(&self) -> &[UmpFunctionBlock] {
        match &self.details {
            Some(d) if !d.function_blocks().is_empty() => d.function_blocks(),
            _ => &self.terminal_blocks,
        }
    }

    pub(crate) fn info(&self) -> UmpEndpointInfo {
        UmpEndpointInfo {
            id: ump_id(&self.id),
            name: self.name.clone(),
            protocol: self.protocol,
            details: self.details.clone(),
        }
    }
}

/// The public id of an endpoint as a whole.
pub(crate) fn ump_id(endpoint: &str) -> DeviceId {
    DeviceId::new(format!("wms-ump:{endpoint}"))
}

/// The endpoint in an id from [`ump_id`].
pub(crate) fn ump_endpoint_of(id: &DeviceId) -> Option<&str> {
    id.as_str().strip_prefix("wms-ump:")
}

/// The endpoint in an id from [`port_id`].
pub(crate) fn endpoint_of(id: &DeviceId) -> Option<&str> {
    let (_, rest) = id.as_str().split_once(':')?;
    rest.rsplit_once('|').map(|(endpoint, _)| endpoint)
}

/// The public id of one group of an endpoint.
pub(crate) fn port_id(direction: Direction, endpoint: &str, group: u8) -> DeviceId {
    let prefix = match direction {
        Direction::Input => "wms-in",
        Direction::Output => "wms-out",
    };
    DeviceId::new(format!("{prefix}:{endpoint}|{group}"))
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
    // Directions are the device's: what it sends is an input here.
    let other = match direction {
        Direction::Input => UmpDirection::Input,
        Direction::Output => UmpDirection::Output,
    };
    let mut ports = Vec::new();
    for endpoint in endpoints {
        for group in 0..16_u8 {
            // A block of unknown direction counts as two-way, so as not to hide a port.
            let covers = |b: &&UmpFunctionBlock| {
                b.is_active()
                    && b.direction() != other
                    && group
                        .checked_sub(b.first_group())
                        .is_some_and(|g| g < b.group_count())
            };
            let Some(block) = endpoint.blocks().iter().find(covers) else {
                continue;
            };
            let id = port_id(direction, &endpoint.id, group);
            // People count groups from 1.
            let name = if block.name().is_empty() {
                format!("{} (Group {})", endpoint.name, group + 1)
            } else {
                format!("{} (Group {}, {})", endpoint.name, group + 1, block.name())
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
