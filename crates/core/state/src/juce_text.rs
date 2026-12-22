//! XML text laid out as JUCE lays it out; the rules are in the
//! [`juce_compat`](crate::juce_compat) documentation. `syrp_var`'s own writer differs: it breaks
//! lines elsewhere, keeps characters outside ASCII and puts no empty line after the header.

use std::fmt::Write as _;

use syrp_var::XmlElement;

const HEADER: &str = "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\r\n\r\n";
const NEW_LINE: &str = "\r\n";
/// Spaces for each level.
const INDENT: usize = 2;
/// A line with more bytes than this after the end of the tag name gets no more attributes.
const LINE_WRAP: usize = 60;

/// `element` with a header, one element to a line.
pub(crate) fn document(element: &XmlElement) -> String {
    let mut writer = Writer {
        out: HEADER.to_owned(),
        lines: true,
    };
    writer.tree(element);
    writer.out.push_str(NEW_LINE);
    writer.out
}

/// `element` alone, without line breaks.
pub(crate) fn single_line(element: &XmlElement) -> String {
    let mut writer = Writer {
        out: String::new(),
        lines: false,
    };
    writer.tree(element);
    writer.out
}

struct Writer {
    out: String,
    /// Whether elements and long tags are broken into lines.
    lines: bool,
}

impl Writer {
    /// Works through the tree without recursion, because its depth comes from the data.
    fn tree(&mut self, root: &XmlElement) {
        // Each open element, how many of its children are written, and whether the last was text.
        let mut open = vec![(root, 0, false)];
        self.start_tag(root, 0);
        while let Some((element, next, after_text)) = open.last_mut() {
            let (element, inline) = (*element, *after_text);
            let Some(child) = element.children().get(*next) else {
                open.pop();
                if element.num_children() > 0 {
                    if !inline {
                        self.new_line(open.len());
                    }
                    self.out.push_str("</");
                    self.out.push_str(element.tag_name());
                    self.out.push('>');
                }
                continue;
            };
            *next += 1;
            *after_text = child.is_text_element();
            if let Some(text) = child.as_text() {
                self.escape(text, true);
            } else if let Some(child) = child.as_element() {
                let depth = open.len();
                if !inline {
                    self.new_line(depth);
                }
                self.start_tag(child, depth);
                open.push((child, 0, false));
            }
        }
    }

    fn new_line(&mut self, depth: usize) {
        if self.lines {
            self.out.push_str(NEW_LINE);
            self.spaces(depth * INDENT);
        }
    }

    fn spaces(&mut self, count: usize) {
        self.out.extend(std::iter::repeat_n(' ', count));
    }

    /// Writes the whole tag of an element without children. Line lengths are in bytes, and a
    /// continued line starts under the end of the tag name.
    fn start_tag(&mut self, element: &XmlElement, depth: usize) {
        self.out.push('<');
        self.out.push_str(element.tag_name());
        let align = depth * INDENT + 1 + element.tag_name().len();
        let mut text_start = self.out.len();
        for (i, attribute) in element.attributes().enumerate() {
            if self.lines && i > 0 && self.out.len() - text_start > LINE_WRAP {
                self.out.push_str(NEW_LINE);
                self.spaces(align);
                text_start = self.out.len();
            }
            self.out.push(' ');
            self.out.push_str(attribute.name());
            self.out.push_str("=\"");
            self.escape(attribute.value(), false);
            self.out.push('"');
        }
        let end = if element.num_children() == 0 {
            "/>"
        } else {
            ">"
        };
        self.out.push_str(end);
    }

    /// Everything but printable ASCII becomes a decimal reference, except that line ends stay as
    /// they are between tags.
    fn escape(&mut self, text: &str, between_tags: bool) {
        for c in text.chars() {
            match c {
                '&' => self.out.push_str("&amp;"),
                '<' => self.out.push_str("&lt;"),
                '>' => self.out.push_str("&gt;"),
                '"' => self.out.push_str("&quot;"),
                ' '..='~' => self.out.push(c),
                '\r' | '\n' if between_tags => self.out.push(c),
                // Writing into a `String` cannot fail.
                _ => drop(write!(self.out, "&#{};", u32::from(c))),
            }
        }
    }
}
