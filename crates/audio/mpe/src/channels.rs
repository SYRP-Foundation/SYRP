// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! Choosing channels: [`MpeChannelAssigner`] for the notes of a controller, and
//! [`MpeChannelRemapper`] for several MPE sources that share one zone.

use std::ops::RangeInclusive;

use syrp_midi::{MidiData, MidiMessage};

use crate::{MpeError, MpeZone};

/// What an assigner knows about one channel. `playing` has one bit per note number.
#[derive(Debug, Clone, Copy, Default)]
struct AssignedChannel {
    channel: u8,
    playing: u128,
    last_note: Option<u8>,
}

impl AssignedChannel {
    fn is_playing(&self, note: u8) -> bool {
        self.playing & (1 << note) != 0
    }

    /// The distance from `note` to the nearest other note playing here.
    fn distance(&self, note: u8) -> Option<u8> {
        (0..128)
            .filter(|&other| other != note && self.is_playing(other))
            .map(|other| other.abs_diff(note))
            .min()
    }
}

fn check_note(note: u8) -> Result<(), MpeError> {
    if note > 127 {
        return Err(MpeError::ValueOutOfRange);
    }
    Ok(())
}

/// Picks a channel for each new note, in the role of JUCE's `MPEChannelAssigner`. Tell it
/// about every note on and note off. Allocation-free.
///
/// A new note goes to the first of these that exists (from the `MPEChannelAssigner`
/// documentation):
/// 1. a free channel whose last note had the same number;
/// 2. the next free channel, going round the channels in turn;
/// 3. the channel playing the closest different note. On a tie, the one with fewer notes,
///    then the one nearer the start (Syrp's choice).
///
/// When every channel plays only that same note, the next channel in turn is used.
/// ```
/// use syrp_mpe::{MpeChannelAssigner, MpeZone, MpeZoneKind};
/// let zone = MpeZone::new(MpeZoneKind::Lower, 3, 48, 2)?;
/// let mut assigner = MpeChannelAssigner::new(zone)?;
/// assert_eq!(assigner.find_channel_for_new_note(60)?, 2);
/// assert_eq!(assigner.find_channel_for_new_note(64)?, 3);
/// assigner.note_off(60, None)?;
/// assert_eq!(assigner.find_channel_for_new_note(60)?, 2); // its old channel
/// # Ok::<(), syrp_mpe::MpeError>(())
/// ```
#[doc(alias = "MPEChannelAssigner")]
#[derive(Debug, Clone)]
pub struct MpeChannelAssigner {
    channels: [AssignedChannel; 16],
    count: usize,
    /// Where the next search for a free channel starts.
    next: usize,
}

impl MpeChannelAssigner {
    /// An assigner for the member channels of `zone`, starting next to its master channel. An
    /// inactive zone is [`MpeError::InvalidZone`].
    /// ```
    /// use syrp_mpe::{MpeChannelAssigner, MpeZone, MpeZoneKind};
    /// assert!(MpeChannelAssigner::new(MpeZone::inactive(MpeZoneKind::Lower)).is_err());
    /// ```
    pub fn new(zone: MpeZone) -> Result<Self, MpeError> {
        if !zone.is_active() {
            return Err(MpeError::InvalidZone);
        }
        Ok(Self::with_channels(zone.member_channels()))
    }

    /// An assigner for ordinary, non-MPE channels (legacy mode): all of `channel_range`, which
    /// must be within 1 to 16 and not empty, else [`MpeError::ValueOutOfRange`].
    /// ```
    /// use syrp_mpe::MpeChannelAssigner;
    /// assert_eq!(MpeChannelAssigner::for_channel_range(1..=16)?.find_channel_for_new_note(60)?, 1);
    /// # Ok::<(), syrp_mpe::MpeError>(())
    /// ```
    pub fn for_channel_range(channel_range: RangeInclusive<u8>) -> Result<Self, MpeError> {
        if channel_range.is_empty() || *channel_range.start() < 1 || *channel_range.end() > 16 {
            return Err(MpeError::ValueOutOfRange);
        }
        Ok(Self::with_channels(channel_range))
    }

    fn with_channels(channels: impl Iterator<Item = u8>) -> Self {
        let mut assigner = MpeChannelAssigner {
            channels: Default::default(),
            count: 0,
            next: 0,
        };
        for (slot, channel) in assigner.channels.iter_mut().zip(channels) {
            slot.channel = channel;
            assigner.count += 1;
        }
        assigner
    }

    /// Chooses the channel for a note on and remembers the note as playing there. A note
    /// number above 127 is [`MpeError::ValueOutOfRange`].
    /// ```
    /// let mut assigner = syrp_mpe::MpeChannelAssigner::for_channel_range(1..=2)?;
    /// assigner.find_channel_for_new_note(40)?;
    /// assigner.find_channel_for_new_note(80)?;
    /// assert_eq!(assigner.find_channel_for_new_note(78)?, 2); // both busy: 80 is closer
    /// # Ok::<(), syrp_mpe::MpeError>(())
    /// ```
    #[doc(alias = "findMidiChannelForNewNote")]
    pub fn find_channel_for_new_note(&mut self, note: u8) -> Result<u8, MpeError> {
        check_note(note)?;
        let channels = &self.channels[..self.count];
        let is_free = |i: &usize| channels[*i].playing == 0;
        let chosen = (0..self.count)
            .find(|i| is_free(i) && channels[*i].last_note == Some(note))
            .or_else(|| {
                (0..self.count)
                    .map(|i| (self.next + i) % self.count)
                    .find(is_free)
            })
            .or_else(|| {
                (0..self.count)
                    .filter_map(|i| Some((channels[i].distance(note)?, i)))
                    .min_by_key(|&(distance, i)| (distance, channels[i].playing.count_ones()))
                    .map(|(_, i)| i)
            })
            .unwrap_or(self.next);
        self.next = (chosen + 1) % self.count;
        let slot = &mut self.channels[chosen];
        slot.playing |= 1 << note;
        slot.last_note = Some(note);
        Ok(slot.channel)
    }

    /// The channel a playing note was assigned to, or `None` when it is not playing. When the
    /// note plays on several channels, the one nearest the start.
    /// ```
    /// let mut assigner = syrp_mpe::MpeChannelAssigner::for_channel_range(3..=5)?;
    /// assigner.find_channel_for_new_note(60)?;
    /// assert_eq!(assigner.find_channel_for_existing_note(60), Some(3));
    /// assert_eq!(assigner.find_channel_for_existing_note(61), None);
    /// # Ok::<(), syrp_mpe::MpeError>(())
    /// ```
    #[doc(alias = "findMidiChannelForExistingNote")]
    #[must_use]
    pub fn find_channel_for_existing_note(&self, note: u8) -> Option<u8> {
        if note > 127 {
            return None;
        }
        self.channels[..self.count]
            .iter()
            .find(|c| c.is_playing(note))
            .map(|c| c.channel)
    }

    /// Forgets a playing note: the one on `channel`, or without a channel the one that
    /// [`find_channel_for_existing_note`](Self::find_channel_for_existing_note) finds. A note
    /// that is not playing is ignored; one above 127 is [`MpeError::ValueOutOfRange`].
    /// ```
    /// let mut assigner = syrp_mpe::MpeChannelAssigner::for_channel_range(3..=5)?;
    /// assigner.find_channel_for_new_note(60)?;
    /// assigner.note_off(60, Some(3))?;
    /// assert_eq!(assigner.find_channel_for_existing_note(60), None);
    /// # Ok::<(), syrp_mpe::MpeError>(())
    /// ```
    #[doc(alias = "noteOff")]
    pub fn note_off(&mut self, note: u8, channel: Option<u8>) -> Result<(), MpeError> {
        check_note(note)?;
        let playing = self.channels[..self.count]
            .iter_mut()
            .find(|c| c.is_playing(note) && channel.is_none_or(|wanted| wanted == c.channel));
        if let Some(slot) = playing {
            slot.playing &= !(1 << note);
            slot.last_note = Some(note);
        }
        Ok(())
    }

    /// Forgets every playing note. Channels still remember their last note.
    /// ```
    /// let mut assigner = syrp_mpe::MpeChannelAssigner::for_channel_range(3..=5)?;
    /// assigner.find_channel_for_new_note(60)?;
    /// assigner.all_notes_off();
    /// assert_eq!(assigner.find_channel_for_existing_note(60), None);
    /// # Ok::<(), syrp_mpe::MpeError>(())
    /// ```
    #[doc(alias = "allNotesOff")]
    pub fn all_notes_off(&mut self) {
        for slot in &mut self.channels {
            slot.playing = 0;
        }
    }
}

/// Which source and source channel a zone channel is lent to, and when it was last used.
#[derive(Debug, Clone, Copy, Default)]
struct Loan {
    owner: Option<(u32, u8)>,
    last_used: u64,
}

/// Keeps several MPE sources apart when they feed the same zone, in the role of JUCE's
/// `MPEChannelRemapper`. Each source has an id that the caller picks and keeps.
///
/// The first source to use a member channel keeps it. When another source sends on the same
/// channel, its messages move to a channel nobody uses or, when there is none, to the one
/// used longest ago, whose old owner then has to find another. The move stays until it is
/// cleared or the channel is taken. JUCE's documentation does not say which channel is
/// picked, so the order is Syrp's choice: least recently used, then furthest from the master.
/// ```
/// use syrp_mpe::{MpeChannelRemapper, MpeZone, MpeZoneKind};
/// let mut remapper = MpeChannelRemapper::new(MpeZone::new(MpeZoneKind::Lower, 15, 48, 2)?)?;
/// assert_eq!(remapper.remap_channel(2, 100), 2);
/// assert_eq!(remapper.remap_channel(2, 200), 16); // source 100 has channel 2
/// assert_eq!(remapper.remap_channel(2, 200), 16);
/// # Ok::<(), syrp_mpe::MpeError>(())
/// ```
#[doc(alias = "MPEChannelRemapper")]
#[derive(Debug, Clone)]
pub struct MpeChannelRemapper {
    zone: MpeZone,
    /// Indexed by channel - 1; only the zone's member channels are used.
    loans: [Loan; 16],
    clock: u64,
}

impl MpeChannelRemapper {
    /// The source id for messages that are not MPE. They are never moved.
    /// ```
    /// assert_eq!(syrp_mpe::MpeChannelRemapper::NOT_MPE, 0);
    /// ```
    #[doc(alias = "notMPE")]
    pub const NOT_MPE: u32 = 0;

    /// A remapper into the member channels of `zone`. An inactive zone is
    /// [`MpeError::InvalidZone`].
    /// ```
    /// use syrp_mpe::{MpeChannelRemapper, MpeZone, MpeZoneKind};
    /// assert!(MpeChannelRemapper::new(MpeZone::inactive(MpeZoneKind::Upper)).is_err());
    /// ```
    pub fn new(zone: MpeZone) -> Result<Self, MpeError> {
        if !zone.is_active() {
            return Err(MpeError::InvalidZone);
        }
        Ok(MpeChannelRemapper {
            zone,
            loans: [Loan::default(); 16],
            clock: 0,
        })
    }

    /// The channel that a message of `source_id` on `channel` should use. Channels that are
    /// not member channels of the zone, and [`NOT_MPE`](Self::NOT_MPE), come back unchanged.
    /// Allocation-free, for use on the audio thread.
    /// ```
    /// use syrp_mpe::{MpeChannelRemapper, MpeZone, MpeZoneKind};
    /// let mut remapper = MpeChannelRemapper::new(MpeZone::new(MpeZoneKind::Lower, 4, 48, 2)?)?;
    /// assert_eq!(remapper.remap_channel(1, 7), 1); // the master channel
    /// # Ok::<(), syrp_mpe::MpeError>(())
    /// ```
    pub fn remap_channel(&mut self, channel: u8, source_id: u32) -> u8 {
        if source_id == Self::NOT_MPE || !self.zone.is_member_channel(channel) {
            return channel;
        }
        let owner = Some((source_id, channel));
        let loan = |c: u8| self.loans[usize::from(c - 1)];
        let members = || self.zone.member_channels();
        let target = members()
            .find(|&c| loan(c).owner == owner)
            .or_else(|| loan(channel).owner.is_none().then_some(channel))
            .or_else(|| {
                members()
                    .rev()
                    .min_by_key(|&c| (loan(c).owner.is_some(), loan(c).last_used))
            })
            .unwrap_or(channel);
        self.clock += 1;
        self.loans[usize::from(target - 1)] = Loan {
            owner,
            last_used: self.clock,
        };
        target
    }

    /// Moves `message` to the channel [`remap_channel`](Self::remap_channel) gives, keeping
    /// its timestamp. Allocates when the message moves.
    /// ```
    /// use syrp_midi::{MidiData, MidiMessage};
    /// use syrp_mpe::{MpeChannelRemapper, MpeZone, MpeZoneKind};
    /// let mut remapper = MpeChannelRemapper::new(MpeZone::new(MpeZoneKind::Lower, 4, 48, 2)?)?;
    /// remapper.remap_channel(2, 1);
    /// let mut message = MidiMessage::note_on(2, 60, 100).unwrap();
    /// remapper.remap_midi_channel_if_needed(&mut message, 2);
    /// assert_eq!((message.channel(), message.note_number()), (Some(5), Some(60)));
    /// # Ok::<(), syrp_mpe::MpeError>(())
    /// ```
    #[doc(alias = "remapMidiChannelIfNeeded")]
    pub fn remap_midi_channel_if_needed(&mut self, message: &mut MidiMessage, source_id: u32) {
        let Some(channel) = message.channel() else {
            return;
        };
        let target = self.remap_channel(channel, source_id);
        if target == channel {
            return;
        }
        let mut bytes = [0; 3];
        let old = message.bytes();
        // Channel messages are 2 or 3 bytes long, with the channel in the low status bits.
        if let Some(new) = bytes.get_mut(..old.len()) {
            new.copy_from_slice(old);
            new[0] = (new[0] & 0xF0) | (target - 1);
            if let Ok(moved) = MidiMessage::from_bytes(new) {
                *message = moved.with_timestamp(message.timestamp());
            }
        }
    }

    /// Forgets every source.
    /// ```
    /// use syrp_mpe::{MpeChannelRemapper, MpeZone, MpeZoneKind};
    /// let mut remapper = MpeChannelRemapper::new(MpeZone::new(MpeZoneKind::Lower, 4, 48, 2)?)?;
    /// remapper.remap_channel(2, 1);
    /// remapper.reset();
    /// assert_eq!(remapper.remap_channel(2, 9), 2);
    /// # Ok::<(), syrp_mpe::MpeError>(())
    /// ```
    pub fn reset(&mut self) {
        self.loans = [Loan::default(); 16];
    }

    /// Frees a channel of the zone, whoever uses it. Other channels are ignored.
    /// ```
    /// use syrp_mpe::{MpeChannelRemapper, MpeZone, MpeZoneKind};
    /// let mut remapper = MpeChannelRemapper::new(MpeZone::new(MpeZoneKind::Lower, 4, 48, 2)?)?;
    /// remapper.remap_channel(2, 1);
    /// remapper.clear_channel(2);
    /// assert_eq!(remapper.remap_channel(2, 9), 2);
    /// # Ok::<(), syrp_mpe::MpeError>(())
    /// ```
    #[doc(alias = "clearChannel")]
    pub fn clear_channel(&mut self, channel: u8) {
        if self.zone.is_member_channel(channel) {
            self.loans[usize::from(channel - 1)].owner = None;
        }
    }

    /// Frees every channel that `source_id` uses.
    /// ```
    /// use syrp_mpe::{MpeChannelRemapper, MpeZone, MpeZoneKind};
    /// let mut remapper = MpeChannelRemapper::new(MpeZone::new(MpeZoneKind::Lower, 4, 48, 2)?)?;
    /// remapper.remap_channel(2, 1);
    /// remapper.clear_source(1);
    /// assert_eq!(remapper.remap_channel(2, 9), 2);
    /// # Ok::<(), syrp_mpe::MpeError>(())
    /// ```
    #[doc(alias = "clearSource")]
    pub fn clear_source(&mut self, source_id: u32) {
        for loan in &mut self.loans {
            if loan.owner.is_some_and(|(id, _)| id == source_id) {
                loan.owner = None;
            }
        }
    }
}
