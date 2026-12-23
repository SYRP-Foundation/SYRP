// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! Keeps hostile documents from exhausting the stack.
//!
//! The parser calls itself for each level of elements, and again for each pattern, marker, mask,
//! clip path or filter that something in another one refers to. It limits the first but not the
//! second. So the levels it can need are counted before it runs, and a thread with a stack of
//! that size runs it if the current one might be too small.

use std::collections::HashMap;

use usvg::roxmltree::{Document, Node, NodeId};

use super::{MAX_DEPTH, resources};
use crate::DrawableError;

/// Stack for one level. Debug builds were measured to use up to 16 KiB.
const LEVEL: usize = 24 << 10;
/// The most levels for one document: a stack of 240 MiB, of which only what is used is ever
/// real memory.
const MAX_LEVELS: u32 = 10_000;
/// Documents with this many levels or fewer, as icons are, run on the current thread.
const FEW_LEVELS: u32 = 16;

/// An upper bound on how many levels the parser goes down for this document, without those for
/// images in it.
pub(super) fn levels(document: &Document<'_>) -> u32 {
    let mut heights = Heights {
        ids: HashMap::new(),
        known: HashMap::new(),
    };
    for node in document.descendants() {
        if let Some(id) = node.attribute("id") {
            heights.ids.insert(id, node);
        }
    }
    // Something in a definition can refer to any other one, but the parser never enters a
    // definition that it is already in.
    let definitions = document.descendants().filter(|node| {
        let name = node.tag_name().name();
        matches!(name, "pattern" | "marker" | "mask" | "clipPath" | "filter")
    });
    let mut levels = heights.of(document.root_element(), 0);
    for definition in definitions {
        levels = levels.saturating_add(1 + heights.of(definition, 0));
    }
    levels
}

struct Heights<'a, 'input> {
    ids: HashMap<&'a str, Node<'a, 'input>>,
    known: HashMap<NodeId, u32>,
}

impl<'a, 'input> Heights<'a, 'input> {
    /// The levels of elements from `node` down, following links, up to the parser's limit.
    fn of(&mut self, node: Node<'a, 'input>, depth: u32) -> u32 {
        if depth >= MAX_DEPTH {
            return MAX_DEPTH;
        }
        if let Some(&height) = self.known.get(&node.id()) {
            return height;
        }
        // The answer if a link leads back here.
        self.known.insert(node.id(), MAX_DEPTH);
        let mut below = 0;
        for child in node.children().filter(Node::is_element) {
            below = below.max(self.of(child, depth + 1));
        }
        let link = node.attributes().find(|a| a.name() == "href");
        let link = link.and_then(|a| a.value().trim().strip_prefix('#'));
        if let Some(&target) = link.and_then(|id| self.ids.get(id)) {
            below = below.max(self.of(target, depth + 1));
        }
        let height = (below + 1).min(MAX_DEPTH);
        self.known.insert(node.id(), height);
        height
    }
}

/// Runs `work`, which parses `document`, with enough stack.
pub(super) fn with_stack<T: Send>(
    document: &Document<'_>,
    work: impl FnOnce() -> Result<T, DrawableError> + Send,
) -> Result<T, DrawableError> {
    let mut levels = levels(document);
    let image = |node: Node<'_, '_>| matches!(node.tag_name().name(), "image" | "feImage");
    if document.descendants().any(image) {
        levels = levels.saturating_add(resources::NESTED_LEVELS);
    }
    if levels <= FEW_LEVELS {
        return work();
    }
    let too_deep = DrawableError::SvgTooComplex {
        limit: "10,000 levels in all its patterns, markers, masks, clip paths and filters",
    };
    if levels > MAX_LEVELS {
        return Err(too_deep);
    }
    std::thread::scope(|scope| {
        let thread = std::thread::Builder::new()
            .name("syrp-svg".into())
            .stack_size(levels as usize * LEVEL);
        match thread.spawn_scoped(scope, work) {
            Ok(running) => match running.join() {
                Ok(result) => result,
                Err(panic) => std::panic::resume_unwind(panic),
            },
            // No room for such a stack.
            Err(_) => Err(too_deep),
        }
    })
}
