// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! [`MpeZone`] and [`MpeZoneLayout`]: which channels carry MPE, and with which pitch-bend
//! ranges.
//!
//! ```
//! use syrp_midi::MidiMessage;
//! use syrp_mpe::MpeZoneLayout;
//! let mut layout = MpeZoneLayout::new();
//! // An MPE Configuration Message: RPN 6 on channel 1 with 5 member channels.
//! for (controller, value) in [(100, 6), (101, 0), (6, 5)] {
//!     layout.process_next_midi_event(&MidiMessage::controller(1, controller, value)?);
//! }
//! assert_eq!(layout.lower_zone().member_channel_count(), 5);
//! # Ok::<(), syrp_midi::MidiError>(())
//! ```

use std::fmt;
use std::sync::Arc;

use syrp_midi::{MidiBuffer, MidiData};
use syrp_midi_utils::{MidiRpnDetector, MidiRpnMessage};

use crate::MpeError;

/// The most member channels a zone can have.
pub const MAX_MEMBER_CHANNELS: u8 = 15;
/// The widest pitch-bend range, in semitones.
pub const MAX_PITCHBEND_RANGE: u8 = 96;
/// The per-note pitch-bend range of a new zone, in semitones.
pub const DEFAULT_PER_NOTE_PITCHBEND_RANGE: u8 = 48;
/// The master pitch-bend range of a new zone, in semitones.
pub const DEFAULT_MASTER_PITCHBEND_RANGE: u8 = 2;

/// The RPN that sets a channel's pitch-bend range.
pub(crate) const PITCHBEND_RANGE_RPN: u16 = 0;
/// The RPN of the MPE Configuration Message.
pub(crate) const ZONE_LAYOUT_RPN: u16 = 6;

/// Which end of the 16 channels a zone starts from.
/// ```
/// use syrp_mpe::{MpeZone, MpeZoneKind};
/// assert_eq!(MpeZone::new(MpeZoneKind::Upper, 3, 48, 2)?.master_channel(), 16);
/// # Ok::<(), syrp_mpe::MpeError>(())
/// ```
#[doc(alias = "MPEZone::Type")]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MpeZoneKind {
    /// Master channel 1, member channels counting up from 2.
    Lower,
    /// Master channel 16, member channels counting down from 15.
    Upper,
}

/// One zone: a master channel, its member channels and their pitch-bend ranges, in the role
/// of JUCE's `MPEZone`. A zone without member channels is inactive and uses no channel.
/// ```
/// use syrp_mpe::{MpeZone, MpeZoneKind};
/// let zone = MpeZone::new(MpeZoneKind::Upper, 3, 48, 2)?;
/// assert_eq!(zone.member_channels().collect::<Vec<_>>(), [15, 14, 13]);
/// # Ok::<(), syrp_mpe::MpeError>(())
/// ```
#[doc(alias = "MPEZone")]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct MpeZone {
    kind: MpeZoneKind,
    member_channels: u8,
    per_note_pitchbend_range: u8,
    master_pitchbend_range: u8,
}

impl MpeZone {
    /// A zone with `member_channels` (0 to 15) and pitch-bend ranges in semitones (0 to 96).
    /// Anything else is [`MpeError::InvalidZone`]. The MPE defaults are 48 and 2 semitones.
    /// ```
    /// use syrp_mpe::{MpeZone, MpeZoneKind};
    /// assert!(MpeZone::new(MpeZoneKind::Lower, 15, 48, 2)?.is_active());
    /// assert!(MpeZone::new(MpeZoneKind::Lower, 16, 48, 2).is_err());
    /// # Ok::<(), syrp_mpe::MpeError>(())
    /// ```
    pub fn new(
        kind: MpeZoneKind,
        member_channels: u8,
        per_note_pitchbend_range: u8,
        master_pitchbend_range: u8,
    ) -> Result<Self, MpeError> {
        if member_channels > MAX_MEMBER_CHANNELS
            || per_note_pitchbend_range > MAX_PITCHBEND_RANGE
            || master_pitchbend_range > MAX_PITCHBEND_RANGE
        {
            return Err(MpeError::InvalidZone);
        }
        Ok(MpeZone {
            kind,
            member_channels,
            per_note_pitchbend_range,
            master_pitchbend_range,
        })
    }

    /// A zone with the default pitch-bend ranges. `member_channels` is at most 15.
    const fn with_defaults(kind: MpeZoneKind, member_channels: u8) -> Self {
        MpeZone {
            kind,
            member_channels,
            per_note_pitchbend_range: DEFAULT_PER_NOTE_PITCHBEND_RANGE,
            master_pitchbend_range: DEFAULT_MASTER_PITCHBEND_RANGE,
        }
    }

    /// An inactive zone with the default pitch-bend ranges.
    /// ```
    /// use syrp_mpe::{MpeZone, MpeZoneKind};
    /// let zone = MpeZone::inactive(MpeZoneKind::Lower);
    /// assert_eq!((zone.is_active(), zone.per_note_pitchbend_range()), (false, 48));
    /// ```
    #[must_use]
    pub const fn inactive(kind: MpeZoneKind) -> Self {
        Self::with_defaults(kind, 0)
    }

    /// Whether this is the lower or the upper zone.
    /// ```
    /// use syrp_mpe::{MpeZone, MpeZoneKind};
    /// assert_eq!(MpeZone::inactive(MpeZoneKind::Upper).kind(), MpeZoneKind::Upper);
    /// ```
    #[doc(alias = "isLowerZone")]
    #[doc(alias = "isUpperZone")]
    #[must_use]
    pub const fn kind(self) -> MpeZoneKind {
        self.kind
    }

    /// True when the zone has member channels.
    /// ```
    /// use syrp_mpe::{MpeZone, MpeZoneKind};
    /// assert!(!MpeZone::inactive(MpeZoneKind::Upper).is_active());
    /// ```
    #[doc(alias = "isActive")]
    #[must_use]
    pub const fn is_active(self) -> bool {
        self.member_channels > 0
    }

    /// How many member channels the zone has, 0 to 15.
    /// ```
    /// use syrp_mpe::{MpeZone, MpeZoneKind};
    /// assert_eq!(MpeZone::new(MpeZoneKind::Lower, 4, 48, 2)?.member_channel_count(), 4);
    /// # Ok::<(), syrp_mpe::MpeError>(())
    /// ```
    #[doc(alias = "numMemberChannels")]
    #[must_use]
    pub const fn member_channel_count(self) -> u8 {
        self.member_channels
    }

    /// The range of per-note pitch bends, in semitones either way.
    /// ```
    /// use syrp_mpe::{MpeZone, MpeZoneKind};
    /// assert_eq!(MpeZone::new(MpeZoneKind::Lower, 4, 24, 2)?.per_note_pitchbend_range(), 24);
    /// # Ok::<(), syrp_mpe::MpeError>(())
    /// ```
    #[doc(alias = "perNotePitchbendRange")]
    #[must_use]
    pub const fn per_note_pitchbend_range(self) -> u8 {
        self.per_note_pitchbend_range
    }

    /// The range of pitch bends on the master channel, in semitones either way.
    /// ```
    /// use syrp_mpe::{MpeZone, MpeZoneKind};
    /// assert_eq!(MpeZone::new(MpeZoneKind::Lower, 4, 48, 12)?.master_pitchbend_range(), 12);
    /// # Ok::<(), syrp_mpe::MpeError>(())
    /// ```
    #[doc(alias = "masterPitchbendRange")]
    #[must_use]
    pub const fn master_pitchbend_range(self) -> u8 {
        self.master_pitchbend_range
    }

    /// The master channel: 1 for the lower zone, 16 for the upper.
    /// ```
    /// use syrp_mpe::{MpeZone, MpeZoneKind};
    /// assert_eq!(MpeZone::inactive(MpeZoneKind::Lower).master_channel(), 1);
    /// ```
    #[doc(alias = "getMasterChannel")]
    #[must_use]
    pub const fn master_channel(self) -> u8 {
        match self.kind {
            MpeZoneKind::Lower => 1,
            MpeZoneKind::Upper => 16,
        }
    }

    /// The member channels, starting next to the master channel: 2, 3, ... for the lower
    /// zone and 15, 14, ... for the upper.
    /// ```
    /// use syrp_mpe::{MpeZone, MpeZoneKind};
    /// let zone = MpeZone::new(MpeZoneKind::Lower, 2, 48, 2)?;
    /// assert_eq!(zone.member_channels().collect::<Vec<_>>(), [2, 3]);
    /// # Ok::<(), syrp_mpe::MpeError>(())
    /// ```
    #[doc(alias = "getFirstMemberChannel")]
    #[doc(alias = "getLastMemberChannel")]
    pub fn member_channels(self) -> impl ExactSizeIterator<Item = u8> + DoubleEndedIterator {
        (0..self.member_channels).map(move |i| match self.kind {
            MpeZoneKind::Lower => 2 + i,
            MpeZoneKind::Upper => 15 - i,
        })
    }

    /// True when `channel` (1 to 16) is one of the zone's member channels.
    /// ```
    /// use syrp_mpe::{MpeZone, MpeZoneKind};
    /// let zone = MpeZone::new(MpeZoneKind::Upper, 2, 48, 2)?;
    /// assert!(zone.is_member_channel(14) && !zone.is_member_channel(13));
    /// # Ok::<(), syrp_mpe::MpeError>(())
    /// ```
    #[doc(alias = "isUsingChannelAsMemberChannel")]
    #[must_use]
    pub const fn is_member_channel(self, channel: u8) -> bool {
        match self.kind {
            MpeZoneKind::Lower => channel >= 2 && channel <= 1 + self.member_channels,
            MpeZoneKind::Upper => channel <= 15 && channel >= 16 - self.member_channels,
        }
    }

    /// True when the zone is active and `channel` is its master or a member channel.
    /// ```
    /// use syrp_mpe::{MpeZone, MpeZoneKind};
    /// assert!(MpeZone::new(MpeZoneKind::Lower, 2, 48, 2)?.is_using(1));
    /// assert!(!MpeZone::inactive(MpeZoneKind::Lower).is_using(1));
    /// # Ok::<(), syrp_mpe::MpeError>(())
    /// ```
    #[doc(alias = "isUsing")]
    #[must_use]
    pub const fn is_using(self, channel: u8) -> bool {
        self.is_active() && (channel == self.master_channel() || self.is_member_channel(channel))
    }
}

/// Hears about changes to an [`MpeZoneLayout`], in the role of JUCE's
/// `MPEZoneLayout::Listener`. Called synchronously on the thread that changed the layout, so
/// it must not allocate, lock or block when the layout is fed from the audio thread.
/// ```
/// use std::sync::{Arc, atomic::{AtomicU8, Ordering}};
/// use syrp_mpe::{MpeZoneLayout, MpeZoneLayoutListener};
/// #[derive(Default)]
/// struct LowerSize(AtomicU8);
/// impl MpeZoneLayoutListener for LowerSize {
///     fn zone_layout_changed(&self, layout: &MpeZoneLayout) {
///         self.0.store(layout.lower_zone().member_channel_count(), Ordering::Relaxed);
///     }
/// }
/// let size = Arc::new(LowerSize::default());
/// let mut layout = MpeZoneLayout::new();
/// layout.add_listener(size.clone());
/// layout.set_lower_zone(7, 48, 2)?;
/// assert_eq!(size.0.load(Ordering::Relaxed), 7);
/// # Ok::<(), syrp_mpe::MpeError>(())
/// ```
#[doc(alias = "MPEZoneLayout::Listener")]
pub trait MpeZoneLayoutListener: Send + Sync {
    /// The zones of `layout` are different from before.
    #[doc(alias = "zoneLayoutChanged")]
    fn zone_layout_changed(&self, layout: &MpeZoneLayout);
}

/// The lower and upper zone of an MPE device, in the role of JUCE's `MPEZoneLayout`.
///
/// A channel belongs to at most one zone. Setting a zone takes the channels it needs from
/// the other one, which shrinks and, with no member channel left, turns off (the MPE
/// specification: the newest configuration wins). MPE is on while either zone is active.
///
/// An inactive zone always has the default pitch-bend ranges (Syrp's choice), so two layouts
/// with the same active zones are equal. `==` compares the zones only. A clone has the same
/// zones and pending RPN state but no listeners.
///
/// [`process_next_midi_event`](Self::process_next_midi_event) and everything else except
/// `add_listener` and `remove_listener` are allocation-free, so a layout can live on the
/// audio thread.
/// ```
/// let mut layout = syrp_mpe::MpeZoneLayout::new();
/// layout.set_upper_zone(10, 48, 2)?;
/// layout.set_lower_zone(8, 48, 2)?; // takes channels 2 to 9, so 10 to 15 remain
/// assert_eq!(layout.upper_zone().member_channel_count(), 6);
/// # Ok::<(), syrp_mpe::MpeError>(())
/// ```
#[doc(alias = "MPEZoneLayout")]
pub struct MpeZoneLayout {
    lower: MpeZone,
    upper: MpeZone,
    rpn: MidiRpnDetector,
    listeners: Vec<Arc<dyn MpeZoneLayoutListener>>,
}

impl fmt::Debug for MpeZoneLayout {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MpeZoneLayout")
            .field("lower", &self.lower)
            .field("upper", &self.upper)
            .field("listeners", &self.listeners.len())
            .finish_non_exhaustive()
    }
}

impl Default for MpeZoneLayout {
    fn default() -> Self {
        Self::new()
    }
}

impl Clone for MpeZoneLayout {
    fn clone(&self) -> Self {
        MpeZoneLayout {
            lower: self.lower,
            upper: self.upper,
            rpn: self.rpn.clone(),
            listeners: Vec::new(),
        }
    }
}

impl PartialEq for MpeZoneLayout {
    fn eq(&self, other: &Self) -> bool {
        (self.lower, self.upper) == (other.lower, other.upper)
    }
}

impl Eq for MpeZoneLayout {}

impl MpeZoneLayout {
    /// A layout with both zones inactive.
    /// ```
    /// assert!(!syrp_mpe::MpeZoneLayout::new().is_active());
    /// ```
    #[must_use]
    pub fn new() -> Self {
        MpeZoneLayout {
            lower: MpeZone::inactive(MpeZoneKind::Lower),
            upper: MpeZone::inactive(MpeZoneKind::Upper),
            rpn: MidiRpnDetector::new(),
            listeners: Vec::new(),
        }
    }

    /// The lower zone.
    /// ```
    /// assert_eq!(syrp_mpe::MpeZoneLayout::new().lower_zone().master_channel(), 1);
    /// ```
    #[doc(alias = "getLowerZone")]
    #[must_use]
    pub fn lower_zone(&self) -> MpeZone {
        self.lower
    }

    /// The upper zone.
    /// ```
    /// assert_eq!(syrp_mpe::MpeZoneLayout::new().upper_zone().master_channel(), 16);
    /// ```
    #[doc(alias = "getUpperZone")]
    #[must_use]
    pub fn upper_zone(&self) -> MpeZone {
        self.upper
    }

    /// True when either zone is active, that is, when MPE is on.
    /// ```
    /// let mut layout = syrp_mpe::MpeZoneLayout::new();
    /// layout.set_upper_zone(1, 48, 2)?;
    /// assert!(layout.is_active());
    /// # Ok::<(), syrp_mpe::MpeError>(())
    /// ```
    #[doc(alias = "isActive")]
    #[must_use]
    pub fn is_active(&self) -> bool {
        self.lower.is_active() || self.upper.is_active()
    }

    /// The active zone that uses `channel` (1 to 16) as its master or a member, if any.
    /// ```
    /// let mut layout = syrp_mpe::MpeZoneLayout::new();
    /// layout.set_lower_zone(15, 48, 2)?;
    /// assert_eq!(layout.zone_using(16), Some(layout.lower_zone()));
    /// # Ok::<(), syrp_mpe::MpeError>(())
    /// ```
    #[must_use]
    pub fn zone_using(&self, channel: u8) -> Option<MpeZone> {
        [self.lower, self.upper]
            .into_iter()
            .find(|z| z.is_using(channel))
    }

    /// Sets the lower zone (see [`MpeZone::new`] for the arguments) and shrinks the upper zone
    /// if they overlap. Zero `member_channels` turns the lower zone off and leaves the upper
    /// one alone. On an error nothing changes.
    /// ```
    /// let mut layout = syrp_mpe::MpeZoneLayout::new();
    /// layout.set_upper_zone(4, 48, 2)?;
    /// layout.set_lower_zone(15, 48, 2)?; // needs every channel, 16 included
    /// assert!(!layout.upper_zone().is_active());
    /// # Ok::<(), syrp_mpe::MpeError>(())
    /// ```
    #[doc(alias = "setLowerZone")]
    pub fn set_lower_zone(
        &mut self,
        member_channels: u8,
        per_note_pitchbend_range: u8,
        master_pitchbend_range: u8,
    ) -> Result<(), MpeError> {
        self.set_zone(MpeZone::new(
            MpeZoneKind::Lower,
            member_channels,
            per_note_pitchbend_range,
            master_pitchbend_range,
        )?);
        Ok(())
    }

    /// Sets the upper zone, as [`set_lower_zone`](Self::set_lower_zone) sets the lower one.
    /// ```
    /// let mut layout = syrp_mpe::MpeZoneLayout::new();
    /// layout.set_upper_zone(4, 24, 2)?;
    /// assert_eq!(layout.upper_zone().per_note_pitchbend_range(), 24);
    /// # Ok::<(), syrp_mpe::MpeError>(())
    /// ```
    #[doc(alias = "setUpperZone")]
    pub fn set_upper_zone(
        &mut self,
        member_channels: u8,
        per_note_pitchbend_range: u8,
        master_pitchbend_range: u8,
    ) -> Result<(), MpeError> {
        self.set_zone(MpeZone::new(
            MpeZoneKind::Upper,
            member_channels,
            per_note_pitchbend_range,
            master_pitchbend_range,
        )?);
        Ok(())
    }

    /// Turns both zones, and so MPE, off.
    /// ```
    /// let mut layout = syrp_mpe::MpeZoneLayout::new();
    /// layout.set_lower_zone(4, 48, 2)?;
    /// layout.clear_all_zones();
    /// assert!(!layout.is_active());
    /// # Ok::<(), syrp_mpe::MpeError>(())
    /// ```
    #[doc(alias = "clearAllZones")]
    pub fn clear_all_zones(&mut self) {
        self.replace_zones(
            MpeZone::inactive(MpeZoneKind::Lower),
            MpeZone::inactive(MpeZoneKind::Upper),
        );
    }

    /// Follows one MIDI message. Two kinds change the layout; everything else is ignored:
    /// - RPN 6 (the MPE Configuration Message) on channel 1 or 16 sets the number of member
    ///   channels of the lower or upper zone, and its pitch-bend ranges to 48 and 2 semitones.
    ///   Only the data entry MSB counts, and more than 15 channels is ignored.
    /// - RPN 0 (pitch-bend range) on a master channel sets the zone's master range, and on any
    ///   member channel the per-note range of the whole zone. Whole semitones only (the data
    ///   entry MSB); more than 96 is ignored.
    /// ```
    /// use syrp_midi::MidiMessage;
    /// let mut layout = syrp_mpe::MpeZoneLayout::new();
    /// layout.set_lower_zone(5, 48, 2).unwrap();
    /// for (controller, value) in [(101, 0), (100, 0), (6, 24)] {
    ///     layout.process_next_midi_event(&MidiMessage::controller(3, controller, value)?);
    /// }
    /// assert_eq!(layout.lower_zone().per_note_pitchbend_range(), 24);
    /// # Ok::<(), syrp_midi::MidiError>(())
    /// ```
    #[doc(alias = "processNextMidiEvent")]
    pub fn process_next_midi_event(&mut self, message: &impl MidiData) {
        if let (Some(channel), Some(controller), Some(value)) = (
            message.channel(),
            message.controller_number(),
            message.controller_value(),
        ) && let Some(rpn) = self.rpn.try_parse(channel, controller, value)
            && !rpn.is_nrpn()
        {
            self.apply_rpn(rpn);
        }
    }

    /// Follows every message of `buffer`, in order.
    /// ```
    /// let mut buffer = syrp_midi::MidiBuffer::new();
    /// for bytes in [[0xBF, 101, 0], [0xBF, 100, 6], [0xBF, 6, 3]] {
    ///     buffer.add_event(&bytes, 0)?;
    /// }
    /// let mut layout = syrp_mpe::MpeZoneLayout::new();
    /// layout.process_next_midi_buffer(&buffer);
    /// assert_eq!(layout.upper_zone().member_channel_count(), 3);
    /// # Ok::<(), syrp_midi::MidiError>(())
    /// ```
    #[doc(alias = "processNextMidiBuffer")]
    pub fn process_next_midi_buffer(&mut self, buffer: &MidiBuffer) {
        for event in buffer {
            self.process_next_midi_event(&event);
        }
    }

    /// Registers a listener. Allocates, so not for the audio thread.
    /// ```
    /// # struct L; impl syrp_mpe::MpeZoneLayoutListener for L {
    /// #   fn zone_layout_changed(&self, _: &syrp_mpe::MpeZoneLayout) {} }
    /// syrp_mpe::MpeZoneLayout::new().add_listener(std::sync::Arc::new(L));
    /// ```
    #[doc(alias = "addListener")]
    pub fn add_listener(&mut self, listener: Arc<dyn MpeZoneLayoutListener>) {
        self.listeners.push(listener);
    }

    /// Removes a listener added earlier (compared by pointer). Returns whether it was found.
    /// ```
    /// # use std::sync::Arc;
    /// # struct L; impl syrp_mpe::MpeZoneLayoutListener for L {
    /// #   fn zone_layout_changed(&self, _: &syrp_mpe::MpeZoneLayout) {} }
    /// let mut layout = syrp_mpe::MpeZoneLayout::new();
    /// let listener: Arc<dyn syrp_mpe::MpeZoneLayoutListener> = Arc::new(L);
    /// layout.add_listener(listener.clone());
    /// assert!(layout.remove_listener(&listener));
    /// ```
    #[doc(alias = "removeListener")]
    pub fn remove_listener(&mut self, listener: &Arc<dyn MpeZoneLayoutListener>) -> bool {
        let before = self.listeners.len();
        self.listeners.retain(|l| !Arc::ptr_eq(l, listener));
        self.listeners.len() != before
    }

    fn apply_rpn(&mut self, rpn: MidiRpnMessage) {
        let msb = if rpn.is_14_bit() {
            rpn.value() >> 7
        } else {
            rpn.value()
        } as u8;
        match (rpn.parameter_number(), rpn.channel()) {
            (ZONE_LAYOUT_RPN, 1) if msb <= MAX_MEMBER_CHANNELS => {
                self.set_zone(MpeZone::with_defaults(MpeZoneKind::Lower, msb));
            }
            (ZONE_LAYOUT_RPN, 16) if msb <= MAX_MEMBER_CHANNELS => {
                self.set_zone(MpeZone::with_defaults(MpeZoneKind::Upper, msb));
            }
            (PITCHBEND_RANGE_RPN, channel) if msb <= MAX_PITCHBEND_RANGE => {
                if let Some(mut zone) = self.zone_using(channel) {
                    if channel == zone.master_channel() {
                        zone.master_pitchbend_range = msb;
                    } else {
                        zone.per_note_pitchbend_range = msb;
                    }
                    self.set_zone(zone);
                }
            }
            _ => {}
        }
    }

    /// Stores `zone` and takes its channels from the other zone.
    fn set_zone(&mut self, zone: MpeZone) {
        let shrink = |mut other: MpeZone| {
            if zone.is_active() {
                // 14 channels lie between the masters. A zone with 15 members also uses the
                // other master, which leaves the other zone nothing.
                let free = 14u8.saturating_sub(zone.member_channels);
                other.member_channels = other.member_channels.min(free);
            }
            other
        };
        match zone.kind {
            MpeZoneKind::Lower => self.replace_zones(zone, shrink(self.upper)),
            MpeZoneKind::Upper => self.replace_zones(shrink(self.lower), zone),
        }
    }

    /// Stores both zones, inactive ones with default ranges, and reports a change.
    fn replace_zones(&mut self, lower: MpeZone, upper: MpeZone) {
        let normal = |zone: MpeZone| {
            if zone.is_active() {
                zone
            } else {
                MpeZone::inactive(zone.kind)
            }
        };
        let (lower, upper) = (normal(lower), normal(upper));
        if (lower, upper) != (self.lower, self.upper) {
            (self.lower, self.upper) = (lower, upper);
            for listener in &self.listeners {
                listener.zone_layout_changed(self);
            }
        }
    }
}
