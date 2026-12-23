//! Reading updates.

use syrp_peer_api::{TreeUpdate, accesskit::Node};

pub fn node(update: &TreeUpdate, id: u64) -> &Node {
    let mut nodes = update.nodes.iter();
    nodes
        .find(|(node, _)| node.0 == id)
        .map(|(_, n)| n)
        .expect("the node is in the update")
}

pub fn ids(update: &TreeUpdate) -> Vec<u64> {
    let mut ids: Vec<_> = update.nodes.iter().map(|(id, _)| id.0).collect();
    ids.sort_unstable();
    ids
}
