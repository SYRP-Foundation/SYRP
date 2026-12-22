// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! [`MpeMessages`]: the MIDI messages that configure an MPE device's zones.

use syrp_midi::MidiMessage;
use syrp_midi_utils::MidiRpnGenerator;

use crate::zone::{MAX_PITCHBEND_RANGE, PITCHBEND_RANGE_RPN, ZONE_LAYOUT_RPN};
use crate::{MpeError, MpeZone, MpeZoneKind, MpeZoneLayout};

/// Builds the messages that set up the zones of an MPE device, in the role of JUCE's
/// `MPEMessages`. Send them in order. They follow the MPE specification: RPN 6 on a master
/// channel sets a zone, and RPN 0 sets pitch-bend ranges.
///
/// Nothing changes locally: feed the messages to an [`MpeZoneLayout`] or an
/// [`MpeInstrument`](crate::MpeInstrument) to follow them. Per-note expression needs no
/// builder; it is ordinary channel messages. All builders allocate.
/// ```
/// use syrp_mpe::{MpeMessages, MpeZoneLayout};
/// let mut layout = MpeZoneLayout::new();
/// for message in MpeMessages::set_lower_zone(5, 24, 2)? {
///     layout.process_next_midi_event(&message);
/// }
/// assert_eq!(layout.lower_zone().member_channel_count(), 5);
/// assert_eq!(layout.lower_zone().per_note_pitchbend_range(), 24);
/// # Ok::<(), syrp_mpe::MpeError>(())
/// ```
#[doc(alias = "MPEMessages")]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct MpeMessages;

/// Adds the control changes that set RPN `parameter` of `channel` to the 7-bit `value`.
fn push_rpn(
    out: &mut Vec<MidiMessage>,
    channel: u8,
    parameter: u16,
    value: u8,
) -> Result<(), MpeError> {
    let messages = MidiRpnGenerator::generate(channel, parameter, value.into(), false, false)
        .map_err(|_| MpeError::ValueOutOfRange)?;
    out.extend(messages);
    Ok(())
}

/// Adds the messages for one zone: the configuration message, then its pitch-bend ranges.
/// The per-note range goes to every member channel, as the MPE specification recommends for
/// receivers that do not share it across the zone.
fn push_zone(out: &mut Vec<MidiMessage>, zone: MpeZone) -> Result<(), MpeError> {
    let master = zone.master_channel();
    push_rpn(out, master, ZONE_LAYOUT_RPN, zone.member_channel_count())?;
    if zone.is_active() {
        for channel in zone.member_channels() {
            let range = zone.per_note_pitchbend_range();
            push_rpn(out, channel, PITCHBEND_RANGE_RPN, range)?;
        }
        let range = zone.master_pitchbend_range();
        push_rpn(out, master, PITCHBEND_RANGE_RPN, range)?;
    }
    Ok(())
}

fn pitchbend_range(channel: u8, semitones: u8) -> Result<Vec<MidiMessage>, MpeError> {
    if semitones > MAX_PITCHBEND_RANGE {
        return Err(MpeError::ValueOutOfRange);
    }
    let mut out = Vec::new();
    push_rpn(&mut out, channel, PITCHBEND_RANGE_RPN, semitones)?;
    Ok(out)
}

impl MpeMessages {
    /// Sets the lower zone. The arguments are those of [`MpeZone::new`], and so are the
    /// errors. Zero `member_channels` turns the zone off, and then the ranges are not sent.
    /// ```
    /// use syrp_midi::MidiData;
    /// let messages = syrp_mpe::MpeMessages::set_lower_zone(3, 48, 2)?;
    /// assert_eq!(messages[2].bytes(), &[0xB0, 6, 3]);
    /// # Ok::<(), syrp_mpe::MpeError>(())
    /// ```
    #[doc(alias = "setLowerZone")]
    pub fn set_lower_zone(
        member_channels: u8,
        per_note_pitchbend_range: u8,
        master_pitchbend_range: u8,
    ) -> Result<Vec<MidiMessage>, MpeError> {
        let mut out = Vec::new();
        push_zone(
            &mut out,
            MpeZone::new(
                MpeZoneKind::Lower,
                member_channels,
                per_note_pitchbend_range,
                master_pitchbend_range,
            )?,
        )?;
        Ok(out)
    }

    /// Sets the upper zone, as [`set_lower_zone`](Self::set_lower_zone) sets the lower one.
    /// ```
    /// use syrp_midi::MidiData;
    /// let messages = syrp_mpe::MpeMessages::set_upper_zone(3, 48, 2)?;
    /// assert_eq!(messages[2].bytes(), &[0xBF, 6, 3]);
    /// # Ok::<(), syrp_mpe::MpeError>(())
    /// ```
    #[doc(alias = "setUpperZone")]
    pub fn set_upper_zone(
        member_channels: u8,
        per_note_pitchbend_range: u8,
        master_pitchbend_range: u8,
    ) -> Result<Vec<MidiMessage>, MpeError> {
        let mut out = Vec::new();
        push_zone(
            &mut out,
            MpeZone::new(
                MpeZoneKind::Upper,
                member_channels,
                per_note_pitchbend_range,
                master_pitchbend_range,
            )?,
        )?;
        Ok(out)
    }

    /// Sets the per-note pitch-bend range of an active lower zone, in semitones (0 to 96, else
    /// [`MpeError::ValueOutOfRange`]). Sent on channel 2, a member of every lower zone; a
    /// receiver applies it to the whole zone (MPE specification).
    /// ```
    /// use syrp_midi::MidiData;
    /// let messages = syrp_mpe::MpeMessages::set_lower_zone_per_note_pitchbend_range(24)?;
    /// assert_eq!(messages[2].bytes(), &[0xB1, 6, 24]);
    /// # Ok::<(), syrp_mpe::MpeError>(())
    /// ```
    #[doc(alias = "setLowerZonePerNotePitchbendRange")]
    pub fn set_lower_zone_per_note_pitchbend_range(
        semitones: u8,
    ) -> Result<Vec<MidiMessage>, MpeError> {
        pitchbend_range(2, semitones)
    }

    /// Sets the per-note pitch-bend range of an active upper zone, on channel 15. See
    /// [`set_lower_zone_per_note_pitchbend_range`](Self::set_lower_zone_per_note_pitchbend_range).
    /// ```
    /// use syrp_midi::MidiData;
    /// let messages = syrp_mpe::MpeMessages::set_upper_zone_per_note_pitchbend_range(24)?;
    /// assert_eq!(messages[2].bytes(), &[0xBE, 6, 24]);
    /// # Ok::<(), syrp_mpe::MpeError>(())
    /// ```
    #[doc(alias = "setUpperZonePerNotePitchbendRange")]
    pub fn set_upper_zone_per_note_pitchbend_range(
        semitones: u8,
    ) -> Result<Vec<MidiMessage>, MpeError> {
        pitchbend_range(15, semitones)
    }

    /// Sets the master pitch-bend range of an active lower zone, in semitones (0 to 96, else
    /// [`MpeError::ValueOutOfRange`]).
    /// ```
    /// use syrp_midi::MidiData;
    /// let messages = syrp_mpe::MpeMessages::set_lower_zone_master_pitchbend_range(12)?;
    /// assert_eq!(messages[2].bytes(), &[0xB0, 6, 12]);
    /// # Ok::<(), syrp_mpe::MpeError>(())
    /// ```
    #[doc(alias = "setLowerZoneMasterPitchbendRange")]
    pub fn set_lower_zone_master_pitchbend_range(
        semitones: u8,
    ) -> Result<Vec<MidiMessage>, MpeError> {
        pitchbend_range(1, semitones)
    }

    /// Sets the master pitch-bend range of an active upper zone, in semitones (0 to 96, else
    /// [`MpeError::ValueOutOfRange`]).
    /// ```
    /// use syrp_midi::MidiData;
    /// let messages = syrp_mpe::MpeMessages::set_upper_zone_master_pitchbend_range(12)?;
    /// assert_eq!(messages[2].bytes(), &[0xBF, 6, 12]);
    /// # Ok::<(), syrp_mpe::MpeError>(())
    /// ```
    #[doc(alias = "setUpperZoneMasterPitchbendRange")]
    pub fn set_upper_zone_master_pitchbend_range(
        semitones: u8,
    ) -> Result<Vec<MidiMessage>, MpeError> {
        pitchbend_range(16, semitones)
    }

    /// Turns the lower zone off.
    /// ```
    /// use syrp_midi::MidiData;
    /// assert_eq!(syrp_mpe::MpeMessages::clear_lower_zone()[2].bytes(), &[0xB0, 6, 0]);
    /// ```
    #[doc(alias = "clearLowerZone")]
    #[must_use]
    pub fn clear_lower_zone() -> Vec<MidiMessage> {
        Self::zones([MpeZone::inactive(MpeZoneKind::Lower)])
    }

    /// Turns the upper zone off.
    /// ```
    /// use syrp_midi::MidiData;
    /// assert_eq!(syrp_mpe::MpeMessages::clear_upper_zone()[2].bytes(), &[0xBF, 6, 0]);
    /// ```
    #[doc(alias = "clearUpperZone")]
    #[must_use]
    pub fn clear_upper_zone() -> Vec<MidiMessage> {
        Self::zones([MpeZone::inactive(MpeZoneKind::Upper)])
    }

    /// Turns both zones, and so MPE, off.
    /// ```
    /// assert_eq!(syrp_mpe::MpeMessages::clear_all_zones().len(), 8);
    /// ```
    #[doc(alias = "clearAllZones")]
    #[must_use]
    pub fn clear_all_zones() -> Vec<MidiMessage> {
        Self::zones([
            MpeZone::inactive(MpeZoneKind::Lower),
            MpeZone::inactive(MpeZoneKind::Upper),
        ])
    }

    /// Clears both zones, then sets the active zones of `layout` with their ranges, so a
    /// device ends up with exactly this layout.
    /// ```
    /// use syrp_mpe::{MpeMessages, MpeZoneLayout};
    /// let mut layout = MpeZoneLayout::new();
    /// layout.set_lower_zone(6, 48, 2)?;
    /// layout.set_upper_zone(6, 24, 12)?;
    /// let mut device = MpeZoneLayout::new();
    /// for message in MpeMessages::set_zone_layout(&layout) {
    ///     device.process_next_midi_event(&message);
    /// }
    /// assert_eq!(device, layout);
    /// # Ok::<(), syrp_mpe::MpeError>(())
    /// ```
    #[doc(alias = "setZoneLayout")]
    #[must_use]
    pub fn set_zone_layout(layout: &MpeZoneLayout) -> Vec<MidiMessage> {
        let mut out = Self::clear_all_zones();
        let zones = [layout.lower_zone(), layout.upper_zone()];
        out.extend(Self::zones(zones.into_iter().filter(|z| z.is_active())));
        out
    }

    fn zones(zones: impl IntoIterator<Item = MpeZone>) -> Vec<MidiMessage> {
        let mut out = Vec::new();
        for zone in zones {
            push_zone(&mut out, zone).expect("an MpeZone holds only 7-bit values");
        }
        out
    }
}
