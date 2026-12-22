//! A model of the daemon's graph, kept up to date from registry and metadata events. It has no
//! PipeWire types, so it builds and is tested on every OS.

use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::{Duration, Instant};

use crate::seam::{Signal, lock};

/// What a node can do as an audio device.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Class {
    Sink,
    Source,
    Duplex,
}

/// A sink or source node.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Node {
    pub(crate) id: u32,
    /// `node.name`: stable across restarts.
    pub(crate) name: String,
    /// The name to show to users.
    pub(crate) label: String,
    pub(crate) class: Class,
}

/// One mono audio port of any node.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Port {
    pub(crate) id: u32,
    pub(crate) node: u32,
    /// The port's position among its node's ports of the same direction.
    pub(crate) index: u32,
    pub(crate) name: String,
    /// The channel position (`FL`, `FR`...) or the port's name.
    pub(crate) label: String,
    /// The port receives audio.
    pub(crate) input: bool,
    /// The port of a sink that repeats what the sink plays.
    pub(crate) monitor: bool,
}

/// A registry object this backend cares about.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Global {
    Node(Node),
    Port(Port),
    Link { id: u32, output: u32, input: u32 },
    Metadata { id: u32, name: String },
}

impl Global {
    /// Reads a registry event: the object's id, its interface type and its properties.
    pub(crate) fn parse<'a>(
        id: u32,
        kind: &str,
        get: impl Fn(&str) -> Option<&'a str>,
    ) -> Option<Global> {
        let number = |key: &str| get(key)?.parse::<u32>().ok();
        match kind.strip_prefix("PipeWire:Interface:")? {
            "Node" => {
                let class = get("media.class")?;
                let class = match class.split('/').take(2).collect::<Vec<_>>()[..] {
                    ["Audio", "Sink"] => Class::Sink,
                    ["Audio", "Source"] => Class::Source,
                    ["Audio", "Duplex"] => Class::Duplex,
                    _ => return None,
                };
                let name = get("node.name")?.to_owned();
                let label = get("node.description").or(get("node.nick"));
                let label = label.unwrap_or(&name).to_owned();
                Some(Global::Node(Node {
                    id,
                    name,
                    label,
                    class,
                }))
            }
            "Port" => {
                if get("format.dsp")? != "32 bit float mono audio" {
                    return None;
                }
                let name = get("port.name")?.to_owned();
                Some(Global::Port(Port {
                    id,
                    node: number("node.id")?,
                    index: number("port.id")?,
                    label: get("audio.channel").unwrap_or(&name).to_owned(),
                    name,
                    input: get("port.direction")? == "in",
                    monitor: get("port.monitor") == Some("true"),
                }))
            }
            "Link" => Some(Global::Link {
                id,
                output: number("link.output.port")?,
                input: number("link.input.port")?,
            }),
            "Metadata" => {
                let name = get("metadata.name")?.to_owned();
                Some(Global::Metadata { id, name })
            }
            _ => None,
        }
    }
}

/// The `settings` metadata: what the daemon allows. The defaults are used until it arrives.
#[derive(Debug, Clone, PartialEq)]
struct Settings {
    rate: u32,
    allowed_rates: Vec<u32>,
    quantum: u32,
    min_quantum: u32,
    max_quantum: u32,
    force_rate: u32,
    force_quantum: u32,
}

/// The daemon's graph as far as this backend needs it.
#[derive(Debug, Default)]
pub(crate) struct Graph {
    nodes: Vec<Node>,
    ports: Vec<Port>,
    links: Vec<(u32, u32, u32)>,
    settings: Option<Settings>,
    /// The `default` metadata object and the node names it gives.
    default_metadata: Option<u32>,
    default_sink: Option<String>,
    default_source: Option<String>,
    /// The connection to the daemon has ended; nothing here changes any more.
    pub(crate) dead: bool,
}

static EMPTY_SETTINGS: Settings = Settings {
    rate: 48_000,
    allowed_rates: Vec::new(),
    quantum: 1024,
    min_quantum: 32,
    max_quantum: 2048,
    force_rate: 0,
    force_quantum: 0,
};

impl Graph {
    fn add(&mut self, global: Global) {
        match global {
            Global::Node(n) => self.nodes.push(n),
            Global::Port(p) => {
                self.ports.push(p);
                self.ports.sort_by_key(|p| (p.node, p.index, p.id));
            }
            Global::Link { id, output, input } => self.links.push((id, output, input)),
            Global::Metadata { id, name } => {
                if name == "default" {
                    self.default_metadata = Some(id);
                }
            }
        }
    }

    fn remove(&mut self, id: u32) {
        self.nodes.retain(|n| n.id != id);
        self.ports.retain(|p| p.id != id);
        self.links.retain(|l| l.0 != id);
        if self.default_metadata == Some(id) {
            self.default_metadata = None;
            self.default_sink = None;
            self.default_source = None;
        }
    }

    /// Applies a metadata property; `None` removes it, and no key removes them all.
    fn set(&mut self, metadata: &str, key: Option<&str>, value: Option<&str>) {
        let named = || value.and_then(json_name);
        match (metadata, key) {
            ("default", Some("default.audio.sink")) => self.default_sink = named(),
            ("default", Some("default.audio.source")) => self.default_source = named(),
            ("default", None) => (self.default_sink, self.default_source) = (None, None),
            ("settings", Some(key)) => {
                let s = self.settings.get_or_insert_with(|| EMPTY_SETTINGS.clone());
                let numbers = numbers(value.unwrap_or_default());
                let first = numbers.first().copied().unwrap_or(0);
                match key {
                    "clock.rate" => s.rate = first,
                    "clock.allowed-rates" => s.allowed_rates = numbers,
                    "clock.quantum" => s.quantum = first,
                    "clock.min-quantum" => s.min_quantum = first,
                    "clock.max-quantum" => s.max_quantum = first,
                    "clock.force-rate" => s.force_rate = first,
                    "clock.force-quantum" => s.force_quantum = first,
                    _ => {}
                }
            }
            _ => {}
        }
    }

    /// Sinks, then sources, in the order the daemon announced them.
    pub(crate) fn devices(&self) -> impl Iterator<Item = &Node> + use<'_> {
        let sources = self.nodes.iter().filter(|n| n.class == Class::Source);
        let sinks = self.nodes.iter().filter(|n| n.class != Class::Source);
        sinks.chain(sources)
    }

    pub(crate) fn node(&self, name: &str) -> Option<&Node> {
        self.nodes.iter().find(|n| n.name == name)
    }

    /// The default sink, or the default source on a machine with no sink.
    pub(crate) fn default_device(&self) -> Option<&str> {
        let known = |n: &&String| self.node(n).is_some();
        let sink = self.default_sink.as_ref().filter(known);
        let found = sink.or(self.default_source.as_ref().filter(known));
        found.map(String::as_str)
    }

    pub(crate) fn port(&self, node: u32, name: &str) -> Option<&Port> {
        self.ports.iter().find(|p| p.node == node && p.name == name)
    }

    /// The ports an application plays into: a sink's or duplex node's inputs.
    pub(crate) fn playback_ports(&self, node: &Node) -> Vec<Port> {
        let all = self.ports.iter().filter(|p| p.node == node.id && p.input);
        all.cloned().collect()
    }

    /// The ports an application records from: a source's or duplex node's outputs, or for a
    /// sink its monitor ports.
    pub(crate) fn capture_ports(&self, node: &Node) -> Vec<Port> {
        let monitor = node.class == Class::Sink;
        let mine = |p: &&Port| p.node == node.id && !p.input && p.monitor == monitor;
        self.ports.iter().filter(mine).cloned().collect()
    }

    pub(crate) fn is_linked(&self, output: u32, input: u32) -> bool {
        self.links.iter().any(|l| (l.1, l.2) == (output, input))
    }

    /// The rates the graph may run at, ascending.
    pub(crate) fn rates(&self) -> Vec<u32> {
        let s = self.settings.as_ref().unwrap_or(&EMPTY_SETTINGS);
        if s.force_rate != 0 {
            return vec![s.force_rate];
        }
        let mut rates = s.allowed_rates.clone();
        rates.push(s.rate);
        rates.retain(|r| *r != 0);
        rates.sort_unstable();
        rates.dedup();
        rates
    }

    /// The buffer sizes to offer, ascending: the powers of two the daemon allows and its default.
    pub(crate) fn sizes(&self) -> Vec<u32> {
        let s = self.settings.as_ref().unwrap_or(&EMPTY_SETTINGS);
        if s.force_quantum != 0 {
            return vec![s.force_quantum];
        }
        let mut sizes: Vec<u32> = (0..31).map(|bit| 1 << bit).collect();
        sizes.push(s.quantum);
        sizes.retain(|q| (s.min_quantum.max(1)..=s.max_quantum).contains(q));
        sizes.sort_unstable();
        sizes.dedup();
        sizes
    }
}

/// Every whole number in `text`, which is one number or a list such as `[ 44100, 48000 ]`.
fn numbers(text: &str) -> Vec<u32> {
    let words = text.split(|c: char| !c.is_ascii_digit());
    words.filter_map(|w| w.parse().ok()).collect()
}

/// The `name` of a small JSON object such as `{ "name": "alsa_output.usb" }`.
fn json_name(text: &str) -> Option<String> {
    let (_, rest) = text.split_once("\"name\"")?;
    let rest = rest.trim_start().strip_prefix(':')?;
    let mut chars = rest.trim_start().strip_prefix('"')?.chars();
    let mut name = String::new();
    loop {
        match chars.next()? {
            '"' => return Some(name),
            '\\' => name.push(match chars.next()? {
                'n' => '\n',
                't' => '\t',
                'u' => {
                    let hex: String = chars.by_ref().take(4).collect();
                    char::from_u32(u32::from_str_radix(&hex, 16).ok()?)?
                }
                other => other,
            }),
            c => name.push(c),
        }
    }
}

/// Where a connection delivers its events: on PipeWire's main-loop thread, never the audio
/// thread or the message thread.
pub(crate) struct Feed {
    graph: Mutex<Graph>,
    changed: Condvar,
    signal: Arc<Signal>,
}

impl Feed {
    pub(crate) fn new(signal: Arc<Signal>) -> Self {
        Feed {
            graph: Mutex::default(),
            changed: Condvar::new(),
            signal,
        }
    }

    fn edit(&self, f: impl FnOnce(&mut Graph)) {
        f(&mut lock(&self.graph));
        self.changed.notify_all();
        self.signal.raise(Signal::CHANGED);
    }

    pub(crate) fn added(&self, global: Global) {
        self.edit(|g| g.add(global));
    }

    pub(crate) fn removed(&self, id: u32) {
        self.edit(|g| g.remove(id));
    }

    pub(crate) fn metadata(&self, metadata: &str, key: Option<&str>, value: Option<&str>) {
        self.edit(|g| g.set(metadata, key, value));
    }

    /// The daemon closed the connection.
    pub(crate) fn disconnected(&self) {
        self.edit(|g| g.dead = true);
    }

    pub(crate) fn read<R>(&self, f: impl FnOnce(&Graph) -> R) -> R {
        f(&lock(&self.graph))
    }

    /// Waits until `f` finds something. `None` after `limit` or once the connection ended.
    pub(crate) fn wait<R>(
        &self,
        limit: Duration,
        mut f: impl FnMut(&Graph) -> Option<R>,
    ) -> Option<R> {
        let deadline = Instant::now() + limit;
        let mut graph = lock(&self.graph);
        loop {
            if let Some(found) = f(&graph) {
                return Some(found);
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() || graph.dead {
                return None;
            }
            let woken = self.changed.wait_timeout(graph, left);
            graph = woken.unwrap_or_else(PoisonError::into_inner).0;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(kind: &str, props: &[(&'static str, &'static str)]) -> Option<Global> {
        let get = |key: &str| props.iter().find(|p| p.0 == key).map(|p| p.1);
        Global::parse(7, &format!("PipeWire:Interface:{kind}"), get)
    }

    #[test]
    fn b4_registry_objects_are_read_from_their_properties() {
        let class = |c| match parse("Node", &[("media.class", c), ("node.name", "n")]) {
            Some(Global::Node(n)) => Some((n.class, n.label)),
            _ => None,
        };
        assert_eq!(class("Audio/Sink"), Some((Class::Sink, "n".into())));
        let source = Some((Class::Source, "n".into()));
        assert_eq!(class("Audio/Source/Virtual"), source);
        assert_eq!(class("Audio/Duplex"), Some((Class::Duplex, "n".into())));
        assert_eq!(class("Stream/Output/Audio"), None);
        assert_eq!(class("Video/Source"), None);
        let mut port = vec![
            ("format.dsp", "32 bit float mono audio"),
            ("node.id", "4"),
            ("port.id", "1"),
            ("port.name", "monitor_FR"),
            ("audio.channel", "FR"),
            ("port.direction", "out"),
            ("port.monitor", "true"),
        ];
        let expected = Port {
            id: 7,
            node: 4,
            index: 1,
            name: "monitor_FR".into(),
            label: "FR".into(),
            input: false,
            monitor: true,
        };
        assert_eq!(parse("Port", &port), Some(Global::Port(expected)));
        port[0].1 = "8 bit raw midi";
        assert_eq!(parse("Port", &port), None);
        assert_eq!(parse("Client", &[]), None);
    }

    #[test]
    fn b4_settings_decide_rates_and_sizes() {
        let mut g = Graph::default();
        assert_eq!((g.rates(), g.sizes().len()), (vec![48_000], 7));
        let mut set = |k: &str, v: &str| g.set("settings", Some(k), Some(v));
        set("clock.rate", "48000");
        set("clock.allowed-rates", "[ 96000, 44100 48000 ]");
        set("clock.quantum", "480");
        set("clock.min-quantum", "100");
        set("clock.max-quantum", "1024");
        assert_eq!(g.rates(), [44_100, 48_000, 96_000]);
        assert_eq!(g.sizes(), [128, 256, 480, 512, 1024]);
        g.set("settings", Some("clock.force-rate"), Some("44100"));
        g.set("settings", Some("clock.force-quantum"), Some("64"));
        assert_eq!((g.rates(), g.sizes()), (vec![44_100], vec![64]));
    }

    #[test]
    fn b4_default_names_are_read_from_json() {
        assert_eq!(json_name(r#"{ "name": "a.b" }"#), Some("a.b".into()));
        assert_eq!(
            json_name(r#"{"name":"q\"\\\u00e9"}"#),
            Some("q\"\\é".into())
        );
        for bad in [
            "",
            "{}",
            r#"{"name":3}"#,
            r#"{"name":"x"#,
            r#"{"name":"\u12"}"#,
        ] {
            assert_eq!(json_name(bad), None, "{bad}");
        }
    }
}
