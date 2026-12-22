// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! Dispatchers: [`BytestreamToUmpDispatcher`], [`U32ToUmpDispatcher`] and
//! [`ToBytestreamDispatcher`], with their [`Receiver`] and [`ByteReceiver`] callbacks.

use syrp_error::{Diagnostic, ErrorCode};
use syrp_midi::{BytesToUmp, SysExStatus, UmpMessageType, UmpPacket};
use syrp_rt::RtSafe;

use super::{Midi1ToMidi2Translator, midi2_to_midi1};

/// Data bytes in a full SysEx7 packet.
const SYSEX7_BYTES: usize = 6;
const GROUPS: usize = 16;

/// Why a dispatcher could not be built.
/// ```
/// use syrp_midi_utils::ump::{BytestreamToUmpDispatcher, MidiProtocol, UmpError};
/// let e = BytestreamToUmpDispatcher::new(16, MidiProtocol::Midi1, 64).unwrap_err();
/// assert_eq!(e, UmpError::GroupOutOfRange);
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum UmpError {
    /// The group is above 15 (`SYRP-MIDI-0002`).
    GroupOutOfRange,
    /// The SysEx storage could not be allocated (`SYRP-UMP-0001`).
    OutOfMemory,
}

impl std::fmt::Display for UmpError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            UmpError::GroupOutOfRange => "UMP group out of range (0 to 15)",
            UmpError::OutOfMemory => "UMP dispatcher SysEx buffer cannot be allocated",
        })
    }
}

impl std::error::Error for UmpError {}

impl Diagnostic for UmpError {
    fn code(&self) -> ErrorCode {
        ErrorCode::new(match self {
            UmpError::GroupOutOfRange => "SYRP-MIDI-0002",
            UmpError::OutOfMemory => "SYRP-UMP-0001",
        })
    }
}

/// The protocol of the channel voice packets a dispatcher sends.
/// ```
/// use syrp_midi_utils::ump::MidiProtocol;
/// assert_eq!(MidiProtocol::default(), MidiProtocol::Midi1);
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum MidiProtocol {
    /// MIDI 1.0 channel voice packets (message type 2).
    #[default]
    Midi1,
    /// MIDI 2.0 channel voice packets (message type 4).
    Midi2,
}

/// Receives packets from a dispatcher, on the thread that called it. Closures taking the
/// same arguments are receivers too.
///
/// The callback must be RT-safe itself when the dispatcher runs on an audio thread.
/// ```
/// use syrp_midi::UmpPacket;
/// use syrp_midi_utils::ump::{Receiver, U32ToUmpDispatcher};
/// #[derive(Default)]
/// struct Count(usize);
/// impl Receiver for Count {
///     fn packet(&mut self, _: UmpPacket, _: f64) { self.0 += 1; }
/// }
/// let mut count = Count::default();
/// U32ToUmpDispatcher::new().dispatch(&[0, 0x2090_3C64], 0.0, &mut count);
/// assert_eq!(count.0, 2);
/// ```
pub trait Receiver {
    /// Called for each packet, with the timestamp of the call that completed it.
    /// ```
    /// use syrp_midi::UmpPacket;
    /// use syrp_midi_utils::ump::Receiver;
    /// let mut last = None;
    /// (|p: UmpPacket, time: f64| last = Some((p, time))).packet(UmpPacket::noop(), 1.5);
    /// assert_eq!(last, Some((UmpPacket::noop(), 1.5)));
    /// ```
    fn packet(&mut self, packet: UmpPacket, timestamp: f64);
}

impl<F: FnMut(UmpPacket, f64)> Receiver for F {
    fn packet(&mut self, packet: UmpPacket, timestamp: f64) {
        self(packet, timestamp);
    }
}

/// Receives MIDI 1.0 messages from a [`ToBytestreamDispatcher`], on the thread that called
/// it. Closures taking the same arguments are receivers too.
/// ```
/// use syrp_midi_utils::ump::ByteReceiver;
/// struct Cable(Vec<u8>);
/// impl ByteReceiver for Cable {
///     fn message(&mut self, _group: u8, bytes: &[u8], _: f64) { self.0.extend(bytes); }
/// }
/// let mut cable = Cable(Vec::new());
/// cable.message(0, &[0xF8], 0.0);
/// assert_eq!(cable.0, [0xF8]);
/// ```
pub trait ByteReceiver {
    /// Called for each message with its group (0 to 15) and one whole MIDI 1.0 message:
    /// status byte first (no running status), SysEx from `0xF0` to `0xF7`.
    /// ```
    /// use syrp_midi_utils::ump::ByteReceiver;
    /// let mut n = 0;
    /// (|_group: u8, bytes: &[u8], _time: f64| n = bytes.len()).message(0, &[0xC0, 1], 0.0);
    /// assert_eq!(n, 2);
    /// ```
    fn message(&mut self, group: u8, bytes: &[u8], timestamp: f64);
}

impl<F: FnMut(u8, &[u8], f64)> ByteReceiver for F {
    fn message(&mut self, group: u8, bytes: &[u8], timestamp: f64) {
        self(group, bytes, timestamp);
    }
}

/// What [`SysExAssembly`] is doing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Assembly {
    Idle,
    Collecting,
    /// The message is already too large; its remaining packets are ignored.
    Overflowed,
}

/// Collects the data bytes of one SysEx7 message in storage owned by the caller, framed by
/// `0xF0` and `0xF7`.
#[derive(Debug, Clone, Copy)]
struct SysExAssembly {
    state: Assembly,
    /// Bytes written so far, the `0xF0` included.
    len: usize,
}

impl SysExAssembly {
    const IDLE: Self = SysExAssembly {
        state: Assembly::Idle,
        len: 0,
    };

    /// Adds a SysEx7 packet. A Start or Complete begins a new message, so call
    /// [`finish`](Self::finish) first. Continue and End without a Start are ignored.
    fn add(&mut self, storage: &mut [u8], packet: UmpPacket) {
        if matches!(
            packet.sysex_status(),
            Some(SysExStatus::Start | SysExStatus::Complete)
        ) {
            self.state = Assembly::Collecting;
            self.len = 1;
            storage[0] = 0xF0;
        }
        if self.state != Assembly::Collecting {
            return;
        }
        for byte in packet.sysex_bytes().into_iter().flatten() {
            // The last byte of the storage is kept for the 0xF7.
            if self.len + 1 >= storage.len() {
                self.state = Assembly::Overflowed;
                return;
            }
            storage[self.len] = byte;
            self.len += 1;
        }
    }

    /// Ends the message: its bytes (`0xF0` to `0xF7`) if there is one and it fitted. Adds
    /// one to `dropped` when it did not fit.
    fn finish<'a>(&mut self, storage: &'a mut [u8], dropped: &mut u64) -> Option<&'a [u8]> {
        let state = std::mem::replace(&mut self.state, Assembly::Idle);
        match state {
            Assembly::Idle => None,
            Assembly::Collecting => {
                storage[self.len] = 0xF7;
                Some(&storage[..=self.len])
            }
            Assembly::Overflowed => {
                *dropped = dropped.saturating_add(1);
                None
            }
        }
    }
}

/// Zeroed storage for `count` messages of `capacity` data bytes each, plus the framing.
fn sysex_storage(capacity: usize, count: usize) -> Result<Box<[u8]>, UmpError> {
    let size = capacity
        .checked_add(2)
        .and_then(|n| n.checked_mul(count))
        .ok_or(UmpError::OutOfMemory)?;
    let mut storage = Vec::new();
    storage
        .try_reserve_exact(size)
        .map_err(|_| UmpError::OutOfMemory)?;
    storage.resize(size, 0);
    Ok(storage.into_boxed_slice())
}

/// Turns a MIDI 1.0 byte stream into packets for a [`Receiver`], optionally translated to
/// MIDI 2.0 channel voice packets.
///
/// The bytes follow [`BytesToUmp`]'s rules: any chunking, running status, real-time bytes
/// anywhere, meaningless bytes dropped. A SysEx is collected whole and sent as consecutive
/// SysEx7 packets once it ends, so a receiver never sees part of one: a SysEx with more data
/// bytes than the fixed capacity is dropped entirely and counted by
/// [`dropped_sysex`](Self::dropped_sysex). Real-time messages inside a SysEx go out at once,
/// before it.
///
/// Only [`new`](Self::new) allocates; dropping it frees memory, so do that off the audio
/// thread.
/// ```
/// use syrp_midi::UmpPacket;
/// use syrp_midi_utils::ump::{BytestreamToUmpDispatcher, MidiProtocol};
/// let mut d = BytestreamToUmpDispatcher::new(0, MidiProtocol::Midi2, 1024)?;
/// let mut out = Vec::new();
/// d.dispatch(&[0x90, 60, 127, 62], 0.5, &mut |p: UmpPacket, t: f64| out.push((p, t)));
/// d.dispatch(&[0], 0.75, &mut |p: UmpPacket, t: f64| out.push((p, t)));
/// assert_eq!(out[0], (UmpPacket::midi2_note_on(0, 1, 60, 0xFFFF, 0, 0).unwrap(), 0.5));
/// assert_eq!(out[1], (UmpPacket::midi2_note_off(0, 1, 62, 0x8000, 0, 0).unwrap(), 0.75));
/// # Ok::<(), syrp_midi_utils::ump::UmpError>(())
/// ```
#[derive(Debug)]
pub struct BytestreamToUmpDispatcher {
    group: u8,
    decoder: BytesToUmp,
    translator: Option<Midi1ToMidi2Translator>,
    assembly: SysExAssembly,
    storage: Box<[u8]>,
    dropped: u64,
}

impl BytestreamToUmpDispatcher {
    /// A dispatcher whose packets carry `group` (0 to 15) and use `protocol`, for SysEx
    /// messages of up to `sysex_capacity` data bytes (without `0xF0` and `0xF7`).
    ///
    /// [`UmpError::GroupOutOfRange`] or [`UmpError::OutOfMemory`] otherwise.
    /// ```
    /// use syrp_midi_utils::ump::{BytestreamToUmpDispatcher, MidiProtocol};
    /// assert!(BytestreamToUmpDispatcher::new(15, MidiProtocol::Midi1, 0).is_ok());
    /// ```
    pub fn new(group: u8, protocol: MidiProtocol, sysex_capacity: usize) -> Result<Self, UmpError> {
        Ok(BytestreamToUmpDispatcher {
            group,
            decoder: BytesToUmp::new(group).ok_or(UmpError::GroupOutOfRange)?,
            translator: match protocol {
                MidiProtocol::Midi1 => None,
                MidiProtocol::Midi2 => Some(Midi1ToMidi2Translator::new()),
            },
            assembly: SysExAssembly::IDLE,
            storage: sysex_storage(sysex_capacity, 1)?,
            dropped: 0,
        })
    }

    /// Feeds bytes in order, passing each packet they complete to `receiver` with
    /// `timestamp`.
    /// ```
    /// use syrp_midi::UmpPacket;
    /// use syrp_midi_utils::ump::{BytestreamToUmpDispatcher, MidiProtocol};
    /// let mut d = BytestreamToUmpDispatcher::new(0, MidiProtocol::Midi1, 8).unwrap();
    /// let mut n = 0;
    /// d.dispatch(&[0xF0, 1, 2, 3, 4, 5, 6, 7, 0xF7], 0.0, &mut |_: UmpPacket, _: f64| n += 1);
    /// assert_eq!(n, 2); // six data bytes, then one
    /// ```
    pub fn dispatch<R: Receiver + ?Sized>(
        &mut self,
        bytes: &[u8],
        timestamp: f64,
        receiver: &mut R,
    ) {
        let BytestreamToUmpDispatcher {
            group,
            decoder,
            translator,
            assembly,
            storage,
            dropped,
        } = self;
        decoder.feed(bytes, |packet| {
            if packet.message_type() == UmpMessageType::Data64 {
                assembly.add(storage, packet);
                if matches!(
                    packet.sysex_status(),
                    Some(SysExStatus::End | SysExStatus::Complete)
                ) && let Some([_, data @ .., _]) = assembly.finish(storage, dropped)
                {
                    send_sysex7(*group, data, |p| receiver.packet(p, timestamp));
                }
            } else if let Some(translator) = translator {
                translator.translate(packet, |p| receiver.packet(p, timestamp));
            } else {
                receiver.packet(packet, timestamp);
            }
        });
    }

    /// Forgets any partial message, running status and translation state, without sending
    /// anything. The count of dropped messages stays.
    /// ```
    /// use syrp_midi::UmpPacket;
    /// use syrp_midi_utils::ump::{BytestreamToUmpDispatcher, MidiProtocol};
    /// let mut d = BytestreamToUmpDispatcher::new(0, MidiProtocol::Midi1, 8).unwrap();
    /// d.dispatch(&[0x90, 60], 0.0, &mut |_: UmpPacket, _: f64| {});
    /// d.reset();
    /// d.dispatch(&[100], 0.0, &mut |_: UmpPacket, _: f64| unreachable!());
    /// ```
    pub fn reset(&mut self) {
        self.decoder.reset();
        self.assembly = SysExAssembly::IDLE;
        if let Some(translator) = &mut self.translator {
            translator.reset();
        }
    }

    /// How many SysEx messages were dropped because they were larger than the capacity.
    /// ```
    /// use syrp_midi::UmpPacket;
    /// use syrp_midi_utils::ump::{BytestreamToUmpDispatcher, MidiProtocol};
    /// let mut d = BytestreamToUmpDispatcher::new(0, MidiProtocol::Midi1, 1).unwrap();
    /// d.dispatch(&[0xF0, 1, 2, 0xF7], 0.0, &mut |_: UmpPacket, _: f64| unreachable!());
    /// assert_eq!(d.dropped_sysex(), 1);
    /// ```
    #[must_use]
    pub fn dropped_sysex(&self) -> u64 {
        self.dropped
    }
}

// SAFETY: no method but `new` allocates or frees, and none locks or blocks; the destructor
// frees the SysEx storage and is documented to run off the audio thread.
unsafe impl RtSafe for BytestreamToUmpDispatcher {}

/// Sends the data bytes of a whole SysEx as SysEx7 packets, each but the last one full.
fn send_sysex7(group: u8, data: &[u8], mut emit: impl FnMut(UmpPacket)) {
    let last = data.len().div_ceil(SYSEX7_BYTES).max(1) - 1;
    for i in 0..=last {
        let start = i * SYSEX7_BYTES;
        let chunk = &data[start..data.len().min(start + SYSEX7_BYTES)];
        let status = match (i == 0, i == last) {
            (true, true) => SysExStatus::Complete,
            (true, false) => SysExStatus::Start,
            (false, false) => SysExStatus::Continue,
            (false, true) => SysExStatus::End,
        };
        let packet = UmpPacket::sysex7(group, status, chunk);
        debug_assert!(packet.is_ok(), "the decoder only stores data bytes");
        if let Ok(packet) = packet {
            emit(packet);
        }
    }
}

/// Reassembles packets from a stream of 32-bit words, in any chunking, for a [`Receiver`].
///
/// The top four bits of a packet's first word are its message type, and the UMP format gives
/// every type a size, reserved ones included. So a packet that is not well formed (see
/// [`UmpPacket::read`]) is skipped whole and counted by
/// [`malformed_packets`](Self::malformed_packets), and the stream stays in step at the next
/// one. Packets of a reserved type are passed on for the receiver to ignore. Packets are
/// not translated, and SysEx packets go through one by one, so there is no SysEx storage and
/// no capacity to choose. Never allocates.
/// ```
/// use syrp_midi::UmpPacket;
/// use syrp_midi_utils::ump::U32ToUmpDispatcher;
/// let mut d = U32ToUmpDispatcher::new();
/// let mut out = Vec::new();
/// d.dispatch(&[0x4090_3C00], 1.0, &mut |p: UmpPacket, t: f64| out.push((p, t)));
/// assert!(out.is_empty()); // half a packet
/// d.dispatch(&[0xFFFF_0000], 2.0, &mut |p: UmpPacket, t: f64| out.push((p, t)));
/// assert_eq!(out, [(UmpPacket::midi2_note_on(0, 1, 60, 0xFFFF, 0, 0).unwrap(), 2.0)]);
/// ```
#[derive(Debug, Clone, Default)]
pub struct U32ToUmpDispatcher {
    words: [u32; 4],
    len: usize,
    malformed: u64,
}

impl U32ToUmpDispatcher {
    /// A dispatcher at the start of a packet.
    /// ```
    /// assert_eq!(syrp_midi_utils::ump::U32ToUmpDispatcher::new().malformed_packets(), 0);
    /// ```
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Feeds words in order, passing each packet they complete to `receiver` with
    /// `timestamp`.
    /// ```
    /// use syrp_midi::UmpPacket;
    /// let mut n = 0;
    /// let mut d = syrp_midi_utils::ump::U32ToUmpDispatcher::new();
    /// d.dispatch(&[0x10F8_0000, 0x20C0_0500], 0.0, &mut |_: UmpPacket, _: f64| n += 1);
    /// assert_eq!(n, 2);
    /// ```
    pub fn dispatch<R: Receiver + ?Sized>(
        &mut self,
        words: &[u32],
        timestamp: f64,
        receiver: &mut R,
    ) {
        for &word in words {
            self.words[self.len] = word;
            self.len += 1;
            let size = UmpMessageType::from_nibble((self.words[0] >> 28) as u8).word_count();
            if self.len < size {
                continue;
            }
            self.len = 0;
            match UmpPacket::read(&self.words[..size]) {
                Ok((packet, _)) => receiver.packet(packet, timestamp),
                Err(_) => self.malformed = self.malformed.saturating_add(1),
            }
        }
    }

    /// Forgets the words of a partial packet: the next word starts a new one. The count of
    /// malformed packets stays.
    /// ```
    /// use syrp_midi::UmpPacket;
    /// let mut d = syrp_midi_utils::ump::U32ToUmpDispatcher::new();
    /// d.dispatch(&[0x4090_3C00], 0.0, &mut |_: UmpPacket, _: f64| unreachable!());
    /// d.reset();
    /// let mut n = 0;
    /// d.dispatch(&[0x10F8_0000], 0.0, &mut |_: UmpPacket, _: f64| n += 1);
    /// assert_eq!(n, 1);
    /// ```
    pub fn reset(&mut self) {
        self.len = 0;
    }

    /// How many packets were skipped because a field was invalid for their message type.
    /// ```
    /// use syrp_midi::UmpPacket;
    /// let mut d = syrp_midi_utils::ump::U32ToUmpDispatcher::new();
    /// d.dispatch(&[0x2000_0000], 0.0, &mut |_: UmpPacket, _: f64| unreachable!());
    /// assert_eq!(d.malformed_packets(), 1);
    /// ```
    #[must_use]
    pub fn malformed_packets(&self) -> u64 {
        self.malformed
    }
}

// SAFETY: fixed-size plain data with no destructor; no method allocates, locks or blocks.
unsafe impl RtSafe for U32ToUmpDispatcher {}

/// Turns packets into MIDI 1.0 messages for a [`ByteReceiver`], one whole message per call.
///
/// - System and MIDI 1.0 channel voice packets become their bytes. MIDI 2.0 channel voice
///   packets go through [`midi2_to_midi1`] first.
/// - SysEx7 packets are collected per group and sent as one `0xF0` to `0xF7` message. One
///   with more data bytes than the fixed capacity is dropped entirely and counted by
///   [`dropped_sysex`](Self::dropped_sysex). Continue and End packets without a Start are
///   ignored.
/// - As the UMP specification says, any other packet in the group except real-time messages
///   ends an open SysEx: what has arrived is sent, closed with `0xF7`, then the packet.
/// - Everything else (utility, SysEx8, mixed data, flex data, stream and reserved types) has
///   no MIDI 1.0 bytes. It is ignored and leaves an open SysEx open.
///
/// Only [`new`](Self::new) allocates; dropping it frees memory, so do that off the audio
/// thread.
/// ```
/// use syrp_midi::UmpPacket;
/// use syrp_midi_utils::ump::ToBytestreamDispatcher;
/// let mut d = ToBytestreamDispatcher::new(1024)?;
/// let on = UmpPacket::midi2_note_on(2, 1, 60, 0xFFFF, 0, 0).unwrap();
/// let mut out = Vec::new();
/// d.dispatch(on, 0.0, &mut |group: u8, bytes: &[u8], _: f64| out.push((group, bytes.to_vec())));
/// assert_eq!(out, [(2, vec![0x90, 60, 127])]);
/// # Ok::<(), syrp_midi_utils::ump::UmpError>(())
/// ```
#[derive(Debug)]
pub struct ToBytestreamDispatcher {
    assemblies: [SysExAssembly; GROUPS],
    /// One region of equal size per group.
    storage: Box<[u8]>,
    dropped: u64,
}

impl ToBytestreamDispatcher {
    /// A dispatcher for SysEx messages of up to `sysex_capacity` data bytes (without `0xF0`
    /// and `0xF7`). Each of the 16 groups gets its own storage of that size, because their
    /// messages may interleave.
    ///
    /// [`UmpError::OutOfMemory`] when that cannot be allocated.
    /// ```
    /// use syrp_midi_utils::ump::{ToBytestreamDispatcher, UmpError};
    /// assert!(ToBytestreamDispatcher::new(256).is_ok());
    /// assert_eq!(ToBytestreamDispatcher::new(usize::MAX).unwrap_err(), UmpError::OutOfMemory);
    /// ```
    pub fn new(sysex_capacity: usize) -> Result<Self, UmpError> {
        Ok(ToBytestreamDispatcher {
            assemblies: [SysExAssembly::IDLE; GROUPS],
            storage: sysex_storage(sysex_capacity, GROUPS)?,
            dropped: 0,
        })
    }

    /// Feeds one packet, passing each MIDI 1.0 message it completes to `receiver` with
    /// `timestamp`.
    /// ```
    /// use syrp_midi::{SysExStatus, UmpPacket};
    /// use syrp_midi_utils::ump::ToBytestreamDispatcher;
    /// let mut d = ToBytestreamDispatcher::new(16).unwrap();
    /// let mut out = Vec::new();
    /// for (status, data) in [(SysExStatus::Start, [1, 2]), (SysExStatus::End, [3, 4])] {
    ///     let p = UmpPacket::sysex7(0, status, &data).unwrap();
    ///     d.dispatch(p, 0.0, &mut |_: u8, bytes: &[u8], _: f64| out.push(bytes.to_vec()));
    /// }
    /// assert_eq!(out, [[0xF0, 1, 2, 3, 4, 0xF7]]);
    /// ```
    pub fn dispatch<R: ByteReceiver + ?Sized>(
        &mut self,
        packet: UmpPacket,
        timestamp: f64,
        receiver: &mut R,
    ) {
        use UmpMessageType as T;
        let kind = packet.message_type();
        let (T::System | T::Midi1ChannelVoice | T::Data64 | T::Midi2ChannelVoice, Some(group)) =
            (kind, packet.group())
        else {
            return;
        };
        let g = usize::from(group);
        let size = self.storage.len() / GROUPS;
        let storage = &mut self.storage[g * size..(g + 1) * size];
        let assembly = &mut self.assemblies[g];

        let status = packet.sysex_status();
        let real_time = kind == T::System && packet.status() >= 0xF8;
        let continues = matches!(status, Some(SysExStatus::Continue | SysExStatus::End));
        if !real_time
            && !continues
            && let Some(message) = assembly.finish(storage, &mut self.dropped)
        {
            receiver.message(group, message, timestamp);
        }
        if kind == T::Data64 {
            assembly.add(storage, packet);
            if matches!(status, Some(SysExStatus::End | SysExStatus::Complete))
                && let Some(message) = assembly.finish(storage, &mut self.dropped)
            {
                receiver.message(group, message, timestamp);
            }
            return;
        }
        midi2_to_midi1(packet, |p| {
            let mut bytes = [0; 3];
            let mut len = 0;
            for byte in p.midi1_bytes().into_iter().flatten().take(bytes.len()) {
                bytes[len] = byte;
                len += 1;
            }
            if len > 0 {
                receiver.message(group, &bytes[..len], timestamp);
            }
        });
    }

    /// Forgets every partial SysEx without sending it. The count of dropped messages stays.
    /// ```
    /// use syrp_midi::{SysExStatus, UmpPacket};
    /// use syrp_midi_utils::ump::ToBytestreamDispatcher;
    /// let mut d = ToBytestreamDispatcher::new(16).unwrap();
    /// for status in [SysExStatus::Start, SysExStatus::End] {
    ///     let p = UmpPacket::sysex7(0, status, &[1]).unwrap();
    ///     d.dispatch(p, 0.0, &mut |_: u8, _: &[u8], _: f64| unreachable!());
    ///     d.reset();
    /// }
    /// ```
    pub fn reset(&mut self) {
        self.assemblies = [SysExAssembly::IDLE; GROUPS];
    }

    /// How many SysEx messages were dropped because they were larger than the capacity.
    /// ```
    /// use syrp_midi::{SysExStatus, UmpPacket};
    /// use syrp_midi_utils::ump::ToBytestreamDispatcher;
    /// let mut d = ToBytestreamDispatcher::new(1).unwrap();
    /// let p = UmpPacket::sysex7(0, SysExStatus::Complete, &[1, 2]).unwrap();
    /// d.dispatch(p, 0.0, &mut |_: u8, _: &[u8], _: f64| unreachable!());
    /// assert_eq!(d.dropped_sysex(), 1);
    /// ```
    #[must_use]
    pub fn dropped_sysex(&self) -> u64 {
        self.dropped
    }
}

// SAFETY: no method but `new` allocates or frees, and none locks or blocks; the destructor
// frees the SysEx storage and is documented to run off the audio thread.
unsafe impl RtSafe for ToBytestreamDispatcher {}
