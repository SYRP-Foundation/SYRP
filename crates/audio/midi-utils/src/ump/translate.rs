// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! Channel voice translation: [`Midi1ToMidi2Translator`] and [`midi2_to_midi1`].

use syrp_midi::{MidiError, UmpMessageType, UmpPacket};
use syrp_rt::RtSafe;

use super::{scale_down, scale_up};

/// Channel voice opcodes shared by both protocols.
const NOTE_OFF: u8 = 0x8;
const NOTE_ON: u8 = 0x9;
const POLY_PRESSURE: u8 = 0xA;
const CONTROL_CHANGE: u8 = 0xB;
const PROGRAM_CHANGE: u8 = 0xC;
const CHANNEL_PRESSURE: u8 = 0xD;
const PITCH_BEND: u8 = 0xE;
/// MIDI 2.0 opcodes that replace the RPN and NRPN controller sequences.
const REGISTERED_CONTROLLER: u8 = 0x2;
const ASSIGNABLE_CONTROLLER: u8 = 0x3;

/// Controllers that MIDI 2.0 expresses with other messages.
const BANK_MSB: u8 = 0;
const DATA_MSB: u8 = 6;
const BANK_LSB: u8 = 32;
const DATA_LSB: u8 = 38;
const NRPN_LSB: u8 = 98;
const NRPN_MSB: u8 = 99;
const RPN_LSB: u8 = 100;
const RPN_MSB: u8 = 101;
const RESET_ALL_CONTROLLERS: u8 = 121;

/// The velocity of a note off made from a note on with velocity 0: the centre value, which
/// is MIDI 1.0's default release velocity of 64.
const DEFAULT_RELEASE_VELOCITY: u16 = 0x8000;
/// The program change option flag that says the bank bytes are valid.
const BANK_VALID: u16 = 1;

/// What one channel remembers between packets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ChannelState {
    /// The selected parameter is an NRPN rather than an RPN.
    assignable: bool,
    parameter_msb: Option<u8>,
    parameter_lsb: Option<u8>,
    /// The latest data entry MSB for the selected parameter.
    value_msb: Option<u8>,
    /// `value_msb` has not been sent yet: it waits for an LSB or the end of the sequence.
    msb_pending: bool,
    /// An LSB that arrived before any MSB.
    early_lsb: Option<u8>,
    bank: [u8; 2],
    /// A bank select arrived after the last program change.
    bank_pending: bool,
}

impl ChannelState {
    const NEW: Self = ChannelState {
        assignable: false,
        parameter_msb: None,
        parameter_lsb: None,
        value_msb: None,
        msb_pending: false,
        early_lsb: None,
        bank: [0; 2],
        bank_pending: false,
    };

    /// The selected parameter's opcode and index (MSB and LSB bytes), or `None` when a byte
    /// is missing or both are 127, the null parameter.
    fn parameter(&self) -> Option<(u8, u16)> {
        let index = u16::from_be_bytes([self.parameter_msb?, self.parameter_lsb?]);
        let opcode = if self.assignable {
            ASSIGNABLE_CONTROLLER
        } else {
            REGISTERED_CONTROLLER
        };
        (index != 0x7F7F).then_some((opcode, index))
    }

    fn forget_value(&mut self) {
        self.value_msb = None;
        self.msb_pending = false;
        self.early_lsb = None;
    }

    /// Records one parameter-select byte.
    fn select(&mut self, assignable: bool, is_msb: bool, value: u8) {
        if self.assignable != assignable {
            self.assignable = assignable;
            self.parameter_msb = None;
            self.parameter_lsb = None;
        }
        if is_msb {
            self.parameter_msb = Some(value);
        } else {
            self.parameter_lsb = Some(value);
        }
        self.forget_value();
    }

    /// The value of a data entry MSB that is still waiting for its LSB, which is now known
    /// not to be coming.
    fn take_pending(&mut self) -> Option<[u8; 2]> {
        let msb = self.value_msb.filter(|_| self.msb_pending)?;
        self.msb_pending = false;
        Some([msb, 0])
    }
}

/// Translates MIDI 1.0 channel voice packets (message type 2) into MIDI 2.0 channel voice
/// packets (message type 4), following the MIDI 2.0 specification's default translation.
///
/// - Values are widened with [`scale_up`]. A note on with velocity 0 becomes a note off with
///   velocity `0x8000` (64 in MIDI 1.0).
/// - Controllers 101/100 (RPN) and 99/98 (NRPN) select a parameter; controllers 6 and 38
///   become one registered or assignable controller packet. A 6 is held until its 38 arrives
///   or it is clear that none will: at the next 6, 98, 99, 100 or 101. A 38 after a sent
///   value sends again with the same MSB.
/// - Controllers 0 and 32 (bank select) are held and attached to the next program change only.
///   A byte that was not sent again keeps its last value (0 at first).
/// - Every other packet passes through unchanged, whatever its message type.
///
/// The specification leaves these cases open, so they are Syrp's choice:
///
/// - A 38 that comes before its 6 is held and sent with it, because some senders,
///   [`MidiRpnGenerator`](crate::MidiRpnGenerator) included, write the LSB first.
/// - Data entry is dropped when no parameter, or the null parameter, is selected.
/// - Reset all controllers (121) sends a held value, then deselects the parameter, as MIDI
///   1.0 receivers do, and passes through.
///
/// State is separate for each of the 16 groups times 16 channels, stored inline. No method
/// allocates.
/// ```
/// use syrp_midi::UmpPacket;
/// use syrp_midi_utils::ump::Midi1ToMidi2Translator;
/// let mut t = Midi1ToMidi2Translator::new();
/// let mut out = Vec::new();
/// // RPN 0 (pitch bend range) set to 2 semitones, 0 cents.
/// for (cc, value) in [(101, 0), (100, 0), (6, 2), (38, 0)] {
///     t.translate(UmpPacket::midi1_channel_voice(0, 0xB0, cc, value)?, |p| out.push(p));
/// }
/// assert_eq!(out, [UmpPacket::midi2_channel_voice(0, 0x2, 1, 0, 2 << 25)?]);
/// # Ok::<(), syrp_midi::MidiError>(())
/// ```
#[doc(alias = "Midi1ToMidi2DefaultTranslator")]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Midi1ToMidi2Translator {
    channels: [[ChannelState; 16]; 16],
}

impl Default for Midi1ToMidi2Translator {
    fn default() -> Self {
        Self::new()
    }
}

impl Midi1ToMidi2Translator {
    /// A translator with no parameter selected and no bank held.
    /// ```
    /// use syrp_midi_utils::ump::Midi1ToMidi2Translator;
    /// assert_eq!(Midi1ToMidi2Translator::new(), Midi1ToMidi2Translator::default());
    /// ```
    #[must_use]
    pub const fn new() -> Self {
        Midi1ToMidi2Translator {
            channels: [[ChannelState::NEW; 16]; 16],
        }
    }

    /// Forgets every selected parameter, held value and held bank without sending anything.
    /// ```
    /// use syrp_midi::UmpPacket;
    /// use syrp_midi_utils::ump::Midi1ToMidi2Translator;
    /// let mut t = Midi1ToMidi2Translator::new();
    /// t.translate(UmpPacket::midi1_channel_voice(0, 0xB0, 0, 5)?, |_| {});
    /// t.reset();
    /// assert_eq!(t, Midi1ToMidi2Translator::new());
    /// # Ok::<(), syrp_midi::MidiError>(())
    /// ```
    pub fn reset(&mut self) {
        *self = Self::new();
    }

    /// Translates one packet, calling `emit` for each packet it produces: none when the
    /// packet is held, at most two (a held value, then the packet that released it).
    /// ```
    /// use syrp_midi::UmpPacket;
    /// use syrp_midi_utils::ump::Midi1ToMidi2Translator;
    /// let mut t = Midi1ToMidi2Translator::new();
    /// t.translate(UmpPacket::midi1_channel_voice(0, 0x90, 60, 127)?, |p| {
    ///     assert_eq!(p.words(), [0x4090_3C00, 0xFFFF_0000]);
    /// });
    /// # Ok::<(), syrp_midi::MidiError>(())
    /// ```
    #[doc(alias = "dispatch")]
    pub fn translate(&mut self, packet: UmpPacket, mut emit: impl FnMut(UmpPacket)) {
        let (UmpMessageType::Midi1ChannelVoice, Some(opcode), Some(group), Some(channel)) = (
            packet.message_type(),
            packet.opcode(),
            packet.group(),
            packet.channel(),
        ) else {
            emit(packet);
            return;
        };
        let [_, _, d1, d2] = packet.words()[0].to_be_bytes();
        let state = &mut self.channels[usize::from(group)][usize::from(channel - 1)];
        let mut voice = |opcode: u8, index: u16, data: u32| {
            send(
                UmpPacket::midi2_channel_voice(group, opcode, channel, index, data),
                &mut emit,
            );
        };
        // Note number or controller number in the first index byte, nothing in the second.
        let index = u16::from(d1) << 8;
        let wide = scale_up(d2.into(), 7, 32);
        match opcode {
            NOTE_ON if d2 == 0 => {
                voice(NOTE_OFF, index, u32::from(DEFAULT_RELEASE_VELOCITY) << 16);
            }
            NOTE_OFF | NOTE_ON => voice(opcode, index, scale_up(d2.into(), 7, 16) << 16),
            POLY_PRESSURE => voice(opcode, index, wide),
            CONTROL_CHANGE => control_change(state, d1, d2, &mut voice),
            PROGRAM_CHANGE => {
                let (flags, bank) = if state.bank_pending {
                    (BANK_VALID, state.bank)
                } else {
                    (0, [0; 2])
                };
                state.bank_pending = false;
                voice(opcode, flags, u32::from_be_bytes([d1, 0, bank[0], bank[1]]));
            }
            CHANNEL_PRESSURE => voice(opcode, 0, scale_up(d1.into(), 7, 32)),
            // Pitch bend, LSB first: 0x8 to 0xE are the only opcodes of this message type.
            _ => voice(PITCH_BEND, 0, scale_up(join14(d2, d1), 14, 32)),
        }
    }
}

// SAFETY: fixed-size plain data with no destructor; no method allocates, locks or blocks.
unsafe impl RtSafe for Midi1ToMidi2Translator {}

/// Joins two 7-bit bytes into a 14-bit value.
fn join14(msb: u8, lsb: u8) -> u32 {
    (u32::from(msb) << 7) | u32::from(lsb)
}

/// Passes on a packet built from fields that are already in range.
fn send(packet: Result<UmpPacket, MidiError>, emit: &mut impl FnMut(UmpPacket)) {
    debug_assert!(packet.is_ok(), "translated fields are always in range");
    if let Ok(packet) = packet {
        emit(packet);
    }
}

/// The controller part of [`Midi1ToMidi2Translator::translate`].
fn control_change(
    state: &mut ChannelState,
    controller: u8,
    value: u8,
    voice: &mut impl FnMut(u8, u16, u32),
) {
    let mut set_parameter = |state: &ChannelState, [msb, lsb]: [u8; 2]| {
        if let Some((opcode, index)) = state.parameter() {
            voice(opcode, index, scale_up(join14(msb, lsb), 14, 32));
        }
    };
    if matches!(
        controller,
        DATA_MSB | NRPN_LSB..=RPN_MSB | RESET_ALL_CONTROLLERS
    ) && let Some(held) = state.take_pending()
    {
        set_parameter(state, held);
    }
    match controller {
        BANK_MSB | BANK_LSB => {
            state.bank[usize::from(controller == BANK_LSB)] = value;
            state.bank_pending = true;
        }
        NRPN_LSB => state.select(true, false, value),
        NRPN_MSB => state.select(true, true, value),
        RPN_LSB => state.select(false, false, value),
        RPN_MSB => state.select(false, true, value),
        DATA_MSB | DATA_LSB if state.parameter().is_none() => {}
        DATA_MSB => {
            if let Some(lsb) = state.early_lsb.take() {
                set_parameter(state, [value, lsb]);
                // The next LSB belongs to the next MSB in this sender's order.
                state.value_msb = None;
            } else {
                state.value_msb = Some(value);
                state.msb_pending = true;
            }
        }
        DATA_LSB => {
            if let Some(msb) = state.value_msb {
                state.msb_pending = false;
                set_parameter(state, [msb, value]);
            } else {
                state.early_lsb = Some(value);
            }
        }
        _ => {
            if controller == RESET_ALL_CONTROLLERS {
                state.parameter_msb = None;
                state.parameter_lsb = None;
                state.forget_value();
            }
            let index = u16::from(controller) << 8;
            voice(CONTROL_CHANGE, index, scale_up(value.into(), 7, 32));
        }
    }
}

/// Translates one MIDI 2.0 channel voice packet (message type 4) into the MIDI 1.0 packets
/// (message type 2) that mean the same, in order: at most four, or none when MIDI 1.0 has no
/// equivalent. A packet of any other type passes through unchanged. Stateless and
/// allocation-free.
///
/// - Values are narrowed with [`scale_down`]. A note on whose velocity becomes 0 is sent with
///   velocity 1, because 0 would mean note off. Note attributes are lost.
/// - Registered and assignable controllers become controllers 101, 100, 6, 38 and 99, 98, 6,
///   38. No null parameter follows.
/// - A program change with a valid bank becomes controllers 0 and 32, then the program change.
/// - Dropped: per-note controllers, per-note pitch bend, per-note management, relative
///   registered and assignable controllers, the reserved opcode, and control changes 0, 6,
///   32, 38 and 98 to 101, which the specification tells receivers to ignore.
///
/// Translating a MIDI 1.0 packet with [`Midi1ToMidi2Translator`] and back gives the same
/// packet, except:
///
/// - a note on with velocity 0 comes back as a note off with velocity 64;
/// - the unused second data byte of a program change or channel pressure comes back as 0;
/// - bank select comes back only with the next program change, always as both controllers;
/// - parameter selection comes back only with a value, in full before every value, and always
///   as a 14-bit value (controller 6, then 38);
/// - parameter selection without a value, and data entry without a parameter, are lost.
/// ```
/// use syrp_midi::UmpPacket;
/// use syrp_midi_utils::ump::midi2_to_midi1;
/// let mut out = Vec::new();
/// // Program 7 in bank 1/2.
/// let program = UmpPacket::midi2_channel_voice(0, 0xC, 1, 1, 0x0700_0102)?;
/// midi2_to_midi1(program, |p| out.push(p.words()[0]));
/// assert_eq!(out, [0x20B0_0001, 0x20B0_2002, 0x20C0_0700]);
/// # Ok::<(), syrp_midi::MidiError>(())
/// ```
#[doc(alias = "midi2ToMidi1DefaultTranslation")]
pub fn midi2_to_midi1(packet: UmpPacket, mut emit: impl FnMut(UmpPacket)) {
    let (Some(opcode), Some(group), Some(channel), Some(index), Some(value)) = (
        packet.opcode(),
        packet.group(),
        packet.channel(),
        packet.index(),
        packet.value(),
    ) else {
        emit(packet);
        return;
    };
    let mut voice = |opcode: u8, d1: u8, d2: u8| {
        let status = (opcode << 4) | (channel - 1);
        // The top bit of each data byte is reserved, so it is ignored.
        send(
            UmpPacket::midi1_channel_voice(group, status, d1 & 0x7F, d2 & 0x7F),
            &mut emit,
        );
    };
    let [first, second] = index.to_be_bytes();
    let narrow = scale_down(value, 32, 7) as u8;
    match opcode {
        NOTE_OFF => voice(opcode, first, narrow),
        NOTE_ON => voice(opcode, first, narrow.max(1)),
        POLY_PRESSURE => voice(opcode, first, narrow),
        CONTROL_CHANGE => {
            let controller = first & 0x7F;
            if !matches!(
                controller,
                BANK_MSB | DATA_MSB | BANK_LSB | DATA_LSB | NRPN_LSB..=RPN_MSB
            ) {
                voice(opcode, controller, narrow);
            }
        }
        PROGRAM_CHANGE => {
            let [program, _, bank_msb, bank_lsb] = value.to_be_bytes();
            if index & BANK_VALID != 0 {
                voice(CONTROL_CHANGE, BANK_MSB, bank_msb);
                voice(CONTROL_CHANGE, BANK_LSB, bank_lsb);
            }
            voice(opcode, program, 0);
        }
        CHANNEL_PRESSURE => voice(opcode, narrow, 0),
        PITCH_BEND => {
            let bend = scale_down(value, 32, 14);
            voice(opcode, bend as u8, (bend >> 7) as u8);
        }
        REGISTERED_CONTROLLER | ASSIGNABLE_CONTROLLER => {
            let (msb, lsb) = if opcode == REGISTERED_CONTROLLER {
                (RPN_MSB, RPN_LSB)
            } else {
                (NRPN_MSB, NRPN_LSB)
            };
            let data = scale_down(value, 32, 14);
            voice(CONTROL_CHANGE, msb, first);
            voice(CONTROL_CHANGE, lsb, second);
            voice(CONTROL_CHANGE, DATA_MSB, (data >> 7) as u8);
            voice(CONTROL_CHANGE, DATA_LSB, data as u8);
        }
        _ => {} // no MIDI 1.0 equivalent
    }
}
