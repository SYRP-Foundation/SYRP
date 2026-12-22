// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! The Standard MIDI File reader.

use std::io::{self, Read};

use syrp_midi::{MidiData, MidiMessage};

use super::{MidiFile, MidiFileError, SmfType, TimeFormat};
use crate::message::is_end_of_track;
use crate::sequence::MidiMessageSequence;

/// Bounds on what [`MidiFile::read_from`] accepts, so that untrusted input cannot exhaust
/// memory. Reading fails with [`MidiFileError::LimitExceeded`] at the first bound passed.
///
/// The defaults are 4096 tracks, 1,048,576 events (created note offs included) and 64 MiB of
/// input.
/// ```
/// use syrp_midi_utils::file::ReadLimits;
/// let limits = ReadLimits::default().with_max_tracks(1);
/// assert_eq!((limits.max_tracks(), limits.max_bytes()), (1, 64 << 20));
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ReadLimits {
    max_tracks: usize,
    max_events: usize,
    max_bytes: u64,
}

impl Default for ReadLimits {
    fn default() -> Self {
        ReadLimits {
            max_tracks: 4096,
            max_events: 1 << 20,
            max_bytes: 64 << 20,
        }
    }
}

impl ReadLimits {
    /// The most tracks a file may declare.
    /// ```
    /// assert_eq!(syrp_midi_utils::file::ReadLimits::default().max_tracks(), 4096);
    /// ```
    #[must_use]
    pub fn max_tracks(self) -> usize {
        self.max_tracks
    }

    /// The most events all tracks together may hold.
    /// ```
    /// assert_eq!(syrp_midi_utils::file::ReadLimits::default().max_events(), 1 << 20);
    /// ```
    #[must_use]
    pub fn max_events(self) -> usize {
        self.max_events
    }

    /// The most bytes read from the stream, skipped chunks included.
    /// ```
    /// assert_eq!(syrp_midi_utils::file::ReadLimits::default().max_bytes(), 64 << 20);
    /// ```
    #[must_use]
    pub fn max_bytes(self) -> u64 {
        self.max_bytes
    }

    /// Replaces the track limit.
    /// ```
    /// let limits = syrp_midi_utils::file::ReadLimits::default().with_max_tracks(16);
    /// assert_eq!(limits.max_tracks(), 16);
    /// ```
    #[must_use]
    pub fn with_max_tracks(mut self, tracks: usize) -> Self {
        self.max_tracks = tracks;
        self
    }

    /// Replaces the event limit.
    /// ```
    /// let limits = syrp_midi_utils::file::ReadLimits::default().with_max_events(1000);
    /// assert_eq!(limits.max_events(), 1000);
    /// ```
    #[must_use]
    pub fn with_max_events(mut self, events: usize) -> Self {
        self.max_events = events;
        self
    }

    /// Replaces the byte limit.
    /// ```
    /// let limits = syrp_midi_utils::file::ReadLimits::default().with_max_bytes(1 << 30);
    /// assert_eq!(limits.max_bytes(), 1 << 30);
    /// ```
    #[must_use]
    pub fn with_max_bytes(mut self, bytes: u64) -> Self {
        self.max_bytes = bytes;
        self
    }
}

impl MidiFile {
    /// Reads a Standard MIDI File of type 0, 1 or 2 and returns it with its type. Timestamps
    /// are in ticks.
    ///
    /// Running status is expanded, chunks other than tracks are skipped, and reading stops
    /// after the last track the header declares. With `create_matching_note_offs`, notes left
    /// on get a note off at the end of their track, and every note on is paired with its note
    /// off ([`MidiMessageSequence::update_matched_pairs`]); without it, no pairs are set.
    ///
    /// Malformed or oversized input is an error, never a panic or a partial file (see the
    /// [module documentation](super#open-questions)). Memory use is bounded by `limits` and
    /// by the bytes the stream really delivers, not by the lengths it declares.
    /// ```
    /// use syrp_midi_utils::file::{MidiFile, ReadLimits, SmfType};
    /// let bytes = b"MThd\0\0\0\x06\0\0\0\x01\0\x60MTrk\0\0\0\x08\0\x90\x3C\x40\x60\xFF\x2F\0";
    /// let (file, kind) = MidiFile::read_from(&mut &bytes[..], true, ReadLimits::default())?;
    /// assert_eq!(kind, SmfType::Single);
    /// // The note on, the note off created for it, and the end of the track.
    /// assert_eq!(file.track(0).map(|t| t.len()), Some(3));
    /// # Ok::<(), syrp_midi_utils::file::MidiFileError>(())
    /// ```
    #[doc(alias = "readFrom")]
    pub fn read_from(
        input: &mut dyn Read,
        create_matching_note_offs: bool,
        limits: ReadLimits,
    ) -> Result<(MidiFile, SmfType), MidiFileError> {
        let mut input = Input {
            stream: input,
            left: limits.max_bytes,
        };
        let (id, len) = input.chunk_header().map_err(|e| match e {
            MidiFileError::Truncated => MidiFileError::NotAMidiFile,
            other => other,
        })?;
        if id != *b"MThd" || len < 6 {
            return Err(MidiFileError::NotAMidiFile);
        }
        let [t0, t1, n0, n1, d0, d1] = input.array()?;
        let smf_type = SmfType::from_number(u16::from_be_bytes([t0, t1]))
            .ok_or(MidiFileError::UnsupportedType)?;
        let count = usize::from(u16::from_be_bytes([n0, n1]));
        if smf_type == SmfType::Single && count > 1 {
            return Err(MidiFileError::UnsupportedType);
        }
        let time_format = TimeFormat::from_header_bytes([d0, d1])?;
        if count > limits.max_tracks {
            return Err(MidiFileError::LimitExceeded);
        }
        // The specification asks readers to honour a longer header.
        input.skip(len - 6)?;

        let mut tracks = Vec::new();
        let mut events_left = limits.max_events;
        while tracks.len() < count {
            let (id, len) = input.chunk_header()?;
            if id != *b"MTrk" {
                input.skip(len)?;
                continue;
            }
            let data = input.bytes(len)?;
            let mut events = parse_track(&data, tracks.len(), &mut events_left)?;
            drop(data);
            if create_matching_note_offs {
                close_open_notes(&mut events, &mut events_left)?;
            }
            let mut track = into_sequence(events)?;
            if create_matching_note_offs {
                track.update_matched_pairs();
            }
            tracks.push(track);
        }
        let file = MidiFile {
            tracks,
            time_format,
        };
        Ok((file, smf_type))
    }
}

/// The input stream and how many more bytes may be read from it.
struct Input<'a> {
    stream: &'a mut dyn Read,
    left: u64,
}

impl Input<'_> {
    fn charge(&mut self, len: u64) -> Result<(), MidiFileError> {
        self.left = self
            .left
            .checked_sub(len)
            .ok_or(MidiFileError::LimitExceeded)?;
        Ok(())
    }

    fn array<const N: usize>(&mut self) -> Result<[u8; N], MidiFileError> {
        self.charge(N as u64)?;
        let mut bytes = [0; N];
        self.stream.read_exact(&mut bytes).map_err(io_error)?;
        Ok(bytes)
    }

    /// A chunk's four-character id and its data length.
    fn chunk_header(&mut self) -> Result<([u8; 4], u32), MidiFileError> {
        let [a, b, c, d, len @ ..] = self.array::<8>()?;
        Ok(([a, b, c, d], u32::from_be_bytes(len)))
    }

    fn skip(&mut self, len: u32) -> Result<(), MidiFileError> {
        let len = u64::from(len);
        self.charge(len)?;
        let mut data = (&mut *self.stream).take(len);
        if io::copy(&mut data, &mut io::sink()).map_err(io_error)? == len {
            Ok(())
        } else {
            Err(MidiFileError::Truncated)
        }
    }

    /// Reads `len` bytes, growing the buffer only as they arrive.
    fn bytes(&mut self, len: u32) -> Result<Vec<u8>, MidiFileError> {
        const FIRST: usize = 1 << 16;
        self.charge(u64::from(len))?;
        let len = usize::try_from(len).map_err(|_| MidiFileError::OutOfMemory)?;
        let mut data = Vec::new();
        while data.len() < len {
            let have = data.len();
            let step = have.max(FIRST).min(len - have);
            data.try_reserve_exact(step)
                .map_err(|_| MidiFileError::OutOfMemory)?;
            data.resize(have + step, 0);
            self.stream
                .read_exact(&mut data[have..])
                .map_err(io_error)?;
        }
        Ok(data)
    }
}

fn io_error(error: io::Error) -> MidiFileError {
    match error.kind() {
        io::ErrorKind::UnexpectedEof => MidiFileError::Truncated,
        kind => MidiFileError::Io(kind),
    }
}

/// A cursor over one track's data. Its methods return `None` past the end or on bad data.
struct Cursor<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> Cursor<'a> {
    fn byte(&mut self) -> Option<u8> {
        let byte = *self.data.get(self.pos)?;
        self.pos += 1;
        Some(byte)
    }

    fn slice(&mut self, len: usize) -> Option<&'a [u8]> {
        let slice = self.data[self.pos..].get(..len)?;
        self.pos += len;
        Some(slice)
    }

    /// A variable-length quantity of at most four bytes.
    fn vlq(&mut self) -> Option<u32> {
        let mut value = 0;
        for _ in 0..4 {
            let byte = self.byte()?;
            value = (value << 7) | u32::from(byte & 0x7F);
            if byte < 0x80 {
                return Some(value);
            }
        }
        None
    }

    /// A length and that many bytes.
    fn sized(&mut self) -> Option<&'a [u8]> {
        let len = usize::try_from(self.vlq()?).ok()?;
        self.slice(len)
    }
}

/// Parses one track's data into messages stamped with their ticks.
struct TrackParser<'a, 'b> {
    cursor: Cursor<'a>,
    events: Vec<MidiMessage>,
    /// How many more events the limits allow, over all tracks.
    events_left: &'b mut usize,
    /// The channel status that running status repeats.
    running: Option<u8>,
    /// A SysEx whose closing `F7` has not arrived.
    open_sysex: Option<OpenSysEx>,
    /// The error for the event being parsed.
    malformed: MidiFileError,
}

struct OpenSysEx {
    bytes: Vec<u8>,
    time: f64,
    /// Its place in the event list: that of its first packet.
    index: usize,
}

/// The events of a track, up to and including its end-of-track event.
fn parse_track(
    data: &[u8],
    track: usize,
    events_left: &mut usize,
) -> Result<Vec<MidiMessage>, MidiFileError> {
    let mut parser = TrackParser {
        cursor: Cursor { data, pos: 0 },
        events: Vec::new(),
        events_left,
        running: None,
        open_sysex: None,
        malformed: MidiFileError::MalformedTrack { track, offset: 0 },
    };
    let mut ticks = 0_u64;
    while parser.cursor.pos < data.len() {
        let offset = parser.cursor.pos;
        parser.malformed = MidiFileError::MalformedTrack { track, offset };
        ticks += u64::from(parser.cursor.vlq().ok_or(parser.malformed)?);
        // Exact below 2^53 ticks, which takes over 33 million maximal deltas to reach.
        if parser.event(ticks as f64)? {
            break;
        }
    }
    if parser.open_sysex.is_some() {
        return Err(parser.malformed);
    }
    Ok(parser.events)
}

impl TrackParser<'_, '_> {
    /// Parses the event after a delta time; true for the end of the track.
    fn event(&mut self, time: f64) -> Result<bool, MidiFileError> {
        let bad = self.malformed;
        let first = self.cursor.byte().ok_or(bad)?;
        if first >= 0xF0 {
            self.running = None;
        }
        match first {
            0xFF => {
                let kind = self.cursor.byte().ok_or(bad)?;
                let data = self.cursor.sized().ok_or(bad)?;
                let message = MidiMessage::meta(kind, data).map_err(|_| bad)?;
                let is_end = is_end_of_track(&message);
                self.insert(self.events.len(), message, time)?;
                return Ok(is_end);
            }
            0xF0 if self.open_sysex.is_none() => {
                let open = OpenSysEx {
                    bytes: vec![0xF0],
                    time,
                    index: self.events.len(),
                };
                self.sysex_packet(open)?;
            }
            0xF7 => match self.open_sysex.take() {
                Some(open) => self.sysex_packet(open)?,
                None => self.escape(time)?,
            },
            // Nothing that would be sent to a device may come between SysEx packets, and
            // system messages are only allowed inside an escape.
            _ if self.open_sysex.is_some() || first >= 0xF0 => return Err(bad),
            _ => self.channel_message(first, time)?,
        }
        Ok(false)
    }

    /// A channel message whose first byte, a status or (in running status) data, is `first`.
    fn channel_message(&mut self, first: u8, time: f64) -> Result<(), MidiFileError> {
        let bad = self.malformed;
        let (status, data) = if first >= 0x80 {
            (first, self.cursor.byte().ok_or(bad)?)
        } else {
            (self.running.ok_or(bad)?, first)
        };
        self.running = Some(status);
        let message = if (0xC0..0xE0).contains(&status) {
            MidiMessage::from_bytes(&[status, data])
        } else {
            let second = self.cursor.byte().ok_or(bad)?;
            MidiMessage::from_bytes(&[status, data, second])
        };
        self.insert(self.events.len(), message.map_err(|_| bad)?, time)
    }

    /// Adds the next packet to `open`, and the finished message once it ends in `F7`.
    fn sysex_packet(&mut self, mut open: OpenSysEx) -> Result<(), MidiFileError> {
        let data = self.cursor.sized().ok_or(self.malformed)?;
        open.bytes
            .try_reserve(data.len())
            .map_err(|_| MidiFileError::OutOfMemory)?;
        open.bytes.extend_from_slice(data);
        if data.last() == Some(&0xF7) {
            let message = MidiMessage::from_bytes(&open.bytes).map_err(|_| self.malformed)?;
            self.insert(open.index, message, open.time)?;
        } else {
            self.open_sysex = Some(open);
        }
        Ok(())
    }

    /// An `F7` event outside a SysEx: whole messages sent as they are.
    fn escape(&mut self, time: f64) -> Result<(), MidiFileError> {
        let bad = self.malformed;
        let mut data = self.cursor.sized().ok_or(bad)?;
        while let Some(status) = data.first() {
            let len = match status {
                0xF0 => data.iter().position(|b| *b == 0xF7).ok_or(bad)? + 1,
                0x80..=0xBF | 0xE0..=0xEF | 0xF2 => 3,
                0xC0..=0xDF | 0xF1 | 0xF3 => 2,
                // `FF` is a System Reset here, not a meta event.
                0xF4..=0xF6 | 0xF8..=0xFF => 1,
                _ => return Err(bad),
            };
            let (bytes, rest) = data.split_at_checked(len).ok_or(bad)?;
            let message = MidiMessage::from_bytes(bytes).map_err(|_| bad)?;
            self.insert(self.events.len(), message, time)?;
            data = rest;
        }
        Ok(())
    }

    fn insert(
        &mut self,
        index: usize,
        message: MidiMessage,
        time: f64,
    ) -> Result<(), MidiFileError> {
        insert(
            &mut self.events,
            self.events_left,
            index,
            message.with_timestamp(time),
        )
    }
}

/// Inserts an event if the limits and the allocator allow it.
fn insert(
    events: &mut Vec<MidiMessage>,
    events_left: &mut usize,
    index: usize,
    message: MidiMessage,
) -> Result<(), MidiFileError> {
    *events_left = events_left
        .checked_sub(1)
        .ok_or(MidiFileError::LimitExceeded)?;
    events
        .try_reserve(1)
        .map_err(|_| MidiFileError::OutOfMemory)?;
    events.insert(index, message);
    Ok(())
}

/// Adds a note off at the end of the track for every note on without a later note off,
/// counting as [`MidiMessageSequence::update_matched_pairs`] pairs them.
fn close_open_notes(
    events: &mut Vec<MidiMessage>,
    events_left: &mut usize,
) -> Result<(), MidiFileError> {
    let mut open = [[0_u32; 128]; 16];
    for event in &*events {
        let (Some(channel), Some(note)) = (event.channel(), event.note_number()) else {
            continue;
        };
        let count = &mut open[usize::from(channel - 1)][usize::from(note)];
        if event.is_note_on() {
            *count += 1;
        } else if event.is_note_off() {
            *count = count.saturating_sub(1);
        }
    }
    let Some(last) = events.last() else {
        return Ok(());
    };
    let time = last.timestamp();
    let end_marker = if is_end_of_track(last) {
        events.pop()
    } else {
        None
    };
    for (channel, notes) in (1..).zip(&open) {
        for (note, count) in (0..).zip(notes) {
            for _ in 0..*count {
                let off = MidiMessage::note_off(channel, note, 0)
                    .expect("the channel and note come from a valid message");
                let at = events.len();
                insert(events, events_left, at, off.with_timestamp(time))?;
            }
        }
    }
    events.extend(end_marker);
    Ok(())
}

/// Builds a sequence from events, keeping the order of those at equal times.
///
/// Adding an event costs time proportional to the sequence's length, so this fills short
/// runs and merges runs of similar length, which keeps large tracks near linear.
pub(super) fn into_sequence(
    events: Vec<MidiMessage>,
) -> Result<MidiMessageSequence, MidiFileError> {
    const RUN: usize = 256;
    let mut runs: Vec<MidiMessageSequence> = Vec::new();
    let mut events = events.into_iter().peekable();
    while events.peek().is_some() {
        let mut run = MidiMessageSequence::new();
        for event in events.by_ref().take(RUN) {
            run.add_event(event, 0.0)?;
        }
        while let Some(mut earlier) = runs.pop_if(|earlier| earlier.len() <= run.len()) {
            earlier.add_sequence(&run, 0.0)?;
            run = earlier;
        }
        runs.push(run);
    }
    let mut whole = runs.pop().unwrap_or_default();
    while let Some(mut earlier) = runs.pop() {
        earlier.add_sequence(&whole, 0.0)?;
        whole = earlier;
    }
    Ok(whole)
}
