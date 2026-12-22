// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! What changed between two looks at the system's endpoints.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use syrp_device_api::{DeviceChange, DeviceId, DeviceInfo};

/// Which way MIDI flows, seen from the application.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Direction {
    Input,
    Output,
}

/// One endpoint, as CoreMIDI reports it now.
#[derive(Debug, Clone)]
pub(crate) struct Endpoint {
    /// CoreMIDI's reference, valid while the endpoint exists.
    pub(crate) object: u32,
    pub(crate) direction: Direction,
    pub(crate) info: DeviceInfo,
    /// Set for good once the endpoint disappears. Open ports share it.
    pub(crate) gone: Arc<AtomicBool>,
}

impl Endpoint {
    pub(crate) fn new(object: u32, direction: Direction, unique_id: i32, name: String) -> Self {
        Endpoint {
            object,
            direction,
            info: DeviceInfo::new(DeviceId::new(unique_id.to_string()), name),
            gone: Arc::default(),
        }
    }

    fn is(&self, other: &Endpoint) -> bool {
        self.object == other.object
            && self.direction == other.direction
            && self.info.id() == other.info.id()
    }
}

/// Replaces `known` with `found` and returns the difference, removals first. Endpoints in both
/// keep their `gone` flag; those that left have it set. An endpoint recreated with its old id
/// is a removal and an addition, so ports open on the old one still learn that it went.
pub(crate) fn reconcile(known: &mut Vec<Endpoint>, mut found: Vec<Endpoint>) -> Vec<DeviceChange> {
    let mut changes = Vec::new();
    for old in known.iter() {
        if let Some(same) = found.iter_mut().find(|e| e.is(old)) {
            same.gone = Arc::clone(&old.gone);
        } else {
            old.gone.store(true, Ordering::Release);
            changes.push(DeviceChange::Removed(old.info.id().clone()));
        }
    }
    let new = found.iter().filter(|e| !known.iter().any(|k| k.is(e)));
    changes.extend(new.map(|e| DeviceChange::Added(e.info.id().clone())));
    *known = found;
    changes
}

#[cfg(test)]
mod tests {
    use super::*;

    fn endpoint(object: u32, id: i32) -> Endpoint {
        Endpoint::new(object, Direction::Input, id, format!("Port {id}"))
    }

    #[test]
    fn b2_reconcile_reports_additions_and_removals() {
        let mut known = Vec::new();
        let added = |id: &str| DeviceChange::Added(DeviceId::new(id));
        let removed = |id: &str| DeviceChange::Removed(DeviceId::new(id));
        let changes = reconcile(&mut known, vec![endpoint(1, 10), endpoint(2, -20)]);
        assert_eq!(changes, [added("10"), added("-20")]);
        let (first, second) = (known[0].gone.clone(), known[1].gone.clone());
        assert_eq!(
            reconcile(&mut known, vec![endpoint(1, 10), endpoint(2, -20)]),
            []
        );
        let changes = reconcile(&mut known, vec![endpoint(3, 30), endpoint(1, 10)]);
        assert_eq!(changes, [removed("-20"), added("30")]);
        assert!(second.load(Ordering::Acquire) && !first.load(Ordering::Acquire));
    }

    #[test]
    fn b2_an_endpoint_is_its_object_direction_and_id() {
        let output = Endpoint::new(1, Direction::Output, 10, String::new());
        assert!(endpoint(1, 10).is(&endpoint(1, 10)) && !endpoint(1, 10).is(&output));
        assert_eq!((output.info.id().as_str(), output.info.name()), ("10", ""));
    }

    #[test]
    fn b2_reconcile_disconnects_old_ports_when_an_id_comes_back() {
        let mut known = vec![endpoint(1, 10)];
        let old = known[0].gone.clone();
        assert_eq!(reconcile(&mut known, vec![endpoint(9, 10)]).len(), 2);
        assert!(old.load(Ordering::Acquire) && !known[0].gone.load(Ordering::Acquire));
    }
}
