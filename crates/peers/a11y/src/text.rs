//! Splits a [`TextInterface`]'s text into AccessKit text runs: at most one line each, all
//! in one direction, with the length, place and word starts of every character.

use std::{borrow::Cow, collections::HashSet, ops::Range};

use syrp_geom::Rect;
use syrp_peer_api::accesskit::{self, Node, NodeId, TextDirection, TextPosition};
use unicode_segmentation::UnicodeSegmentation;

use crate::{
    TextInterface,
    tree::{finite, to_accesskit},
};

/// AccessKit stores word starts as bytes, so a run can hold no more characters than this.
const MAX_RUN: usize = u8::MAX as usize;

/// One character as AccessKit counts them: a grapheme cluster, or a whole CRLF.
struct Glyph {
    start: usize,
    bytes: Range<usize>,
    word_start: bool,
    bounds: Option<Rect<f64>>,
}

/// Where a run's characters are in the text.
#[derive(Debug)]
struct Run {
    id: NodeId,
    starts: Vec<usize>,
    end: usize,
}

/// Turns character offsets in the text into AccessKit positions and back.
#[derive(Debug, Default)]
pub(crate) struct TextMap(Vec<Run>);

impl TextMap {
    /// Whether there are no runs, so that the element has no text to select.
    pub(crate) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Whether a run is part of this text.
    pub(crate) fn contains(&self, run: NodeId) -> bool {
        self.0.iter().any(|r| r.id == run)
    }

    /// The position of a `char` offset. A place between two runs belongs to the later one.
    pub(crate) fn position(&self, offset: usize) -> Option<TextPosition> {
        let start = |run: &Run| run.starts.first().copied().unwrap_or(run.end);
        let run = self.0.iter().rfind(|run| start(run) <= offset)?;
        let character_index = if offset >= run.end {
            run.starts.len()
        } else {
            run.starts
                .partition_point(|&s| s <= offset)
                .saturating_sub(1)
        };
        Some(TextPosition {
            node: run.id,
            character_index,
        })
    }

    /// The `char` offset of a position, or `None` if it is not in this text.
    pub(crate) fn offset(&self, position: &TextPosition) -> Option<usize> {
        let run = self.0.iter().find(|run| run.id == position.node)?;
        match position.character_index {
            i if i == run.starts.len() => Some(run.end),
            i => run.starts.get(i).copied(),
        }
    }
}

/// How a character follows the one before it.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Join {
    SameRun,
    /// A new run on the same line.
    SameLine,
    NewLine,
}

/// The text as assistive technology may see it: bullets if it is protected.
pub(crate) fn shown(text: &dyn TextInterface) -> Cow<'_, str> {
    let content = text.text();
    if text.is_protected() {
        "\u{2022}".repeat(content.chars().count()).into()
    } else {
        content
    }
}

/// Builds the runs of `text`; `id` names the run at each index. There is always at least
/// one run, so that an empty field has a place for the caret.
pub(crate) fn runs(
    text: &dyn TextInterface,
    mut id: impl FnMut(usize) -> NodeId,
) -> (Vec<(NodeId, Node)>, TextMap) {
    let content = &*shown(text);
    let (glyphs, total) = glyphs(text, content);

    let mut nodes: Vec<(NodeId, Node)> = Vec::new();
    let mut map = TextMap::default();
    let mut push = |range: Range<usize>, rtl: bool, join: Join| {
        let run_id = id(nodes.len());
        let mut node = run_node(&glyphs[range.clone()], content, rtl);
        if let (Join::SameLine, Some((previous_id, previous))) = (join, nodes.last_mut()) {
            previous.set_next_on_line(run_id);
            node.set_previous_on_line(*previous_id);
        }
        nodes.push((run_id, node));
        map.0.push(Run {
            id: run_id,
            starts: glyphs[range.clone()].iter().map(|g| g.start).collect(),
            end: glyphs.get(range.end).map_or(total, |g| g.start),
        });
    };

    let (mut from, mut from_join) = (0, Join::NewLine);
    let mut rtl = None;
    for i in 1..glyphs.len() {
        let mut join = join(&glyphs[i - 1], &glyphs[i], content, &mut rtl);
        if join == Join::SameRun && i - from == MAX_RUN {
            join = Join::SameLine;
        }
        if join != Join::SameRun {
            push(from..i, rtl == Some(true), from_join);
            (from, from_join, rtl) = (i, join, None);
        }
    }
    push(from..glyphs.len(), rtl == Some(true), from_join);
    // After a final line break the caret can stand on an empty last line.
    if glyphs.last().is_some_and(|g| ends_line(g, content)) {
        push(glyphs.len()..glyphs.len(), false, Join::NewLine);
    }
    (nodes, map)
}

/// Splits `content` into characters, and counts its `char`s.
fn glyphs(text: &dyn TextInterface, content: &str) -> (Vec<Glyph>, usize) {
    let words = word_starts(text, content);
    let mut glyphs = Vec::new();
    let mut start = 0;
    let mut add = |at: usize, part: &str| {
        let count = part.chars().count();
        let bounds = (start..start + count).filter_map(|i| finite(text.character_bounds(i)));
        glyphs.push(Glyph {
            start,
            bytes: at..at + part.len(),
            word_start: words.contains(&at),
            bounds: bounds.reduce(|a, b| a.union(&b)),
        });
        start += count;
    };
    for (at, cluster) in content.grapheme_indices(true) {
        if cluster.len() <= usize::from(u8::MAX) {
            add(at, cluster);
        } else {
            // AccessKit stores a character's length as a byte.
            for (i, c) in cluster.char_indices() {
                add(at + i, &cluster[i..i + c.len_utf8()]);
            }
        }
    }
    (glyphs, start)
}

/// The byte offsets at which words start. Spaces belong to the word before them, except at
/// the start of a line. Protected text gives nothing away.
fn word_starts(text: &dyn TextInterface, content: &str) -> HashSet<usize> {
    if text.is_protected() {
        return HashSet::new();
    }
    let segments = content.split_word_bound_indices();
    let starts = segments.filter(|(at, segment)| {
        let is_space = segment.chars().all(char::is_whitespace);
        !is_space || *at == 0 || content[..*at].ends_with('\n')
    });
    starts.map(|(at, _)| at).collect()
}

fn ends_line(glyph: &Glyph, content: &str) -> bool {
    content[glyph.bytes.clone()].ends_with('\n')
}

/// Decides whether `next` can share a run with `previous`, and learns the run's direction
/// from the first two characters that are apart. Characters without bounds stay together.
fn join(previous: &Glyph, next: &Glyph, content: &str, rtl: &mut Option<bool>) -> Join {
    if ends_line(previous, content) {
        return Join::NewLine;
    }
    let (Some(a), Some(b)) = (previous.bounds, next.bounds) else {
        return Join::SameRun;
    };
    let within = |y: f64, r: Rect<f64>| r.y() <= y && y <= r.bottom();
    if !within(a.centre().y, b) && !within(b.centre().y, a) {
        return Join::NewLine;
    }
    // Bidirectional text jumps along the line where the direction changes. Half the line
    // height leaves room for letter spacing and kerning.
    let slack = a.height().max(b.height()) / 2.0;
    let touches = (b.x() - a.right()).abs() <= slack || (a.x() - b.right()).abs() <= slack;
    let step = b.centre().x - a.centre().x;
    let leftwards = if step == 0.0 { *rtl } else { Some(step < 0.0) };
    if !touches || (rtl.is_some() && *rtl != leftwards) {
        return Join::SameLine;
    }
    *rtl = leftwards;
    Join::SameRun
}

/// The node for one run. Bounds and character positions are left out unless every
/// character has them; a line break may lack them and is then placed at the end, with no
/// width.
fn run_node(glyphs: &[Glyph], content: &str, rtl: bool) -> Node {
    let mut node = Node::new(accesskit::Role::TextRun);
    let bytes = match (glyphs.first(), glyphs.last()) {
        (Some(first), Some(last)) => first.bytes.start..last.bytes.end,
        _ => 0..0,
    };
    node.set_value(&content[bytes]);
    let lengths = glyphs.iter().map(|g| g.bytes.len() as u8);
    node.set_character_lengths(lengths.collect::<Vec<_>>());
    let words = glyphs.iter().enumerate().filter(|(_, g)| g.word_start);
    node.set_word_starts(words.map(|(i, _)| i as u8).collect::<Vec<_>>());

    let Some(bounds) = glyphs
        .iter()
        .filter_map(|g| g.bounds)
        .reduce(|a, b| a.union(&b))
    else {
        return node;
    };
    let (mut positions, mut widths) = (Vec::new(), Vec::new());
    for glyph in glyphs {
        let (position, width) = match glyph.bounds {
            Some(b) if rtl => (bounds.right() - b.right(), b.width()),
            Some(b) => (b.x() - bounds.x(), b.width()),
            None if ends_line(glyph, content) => (bounds.width(), 0.0),
            None => return node,
        };
        positions.push(position as f32);
        widths.push(width as f32);
    }
    node.set_bounds(to_accesskit(bounds));
    node.set_text_direction(if rtl {
        TextDirection::RightToLeft
    } else {
        TextDirection::LeftToRight
    });
    node.set_character_positions(positions);
    node.set_character_widths(widths);
    node
}
