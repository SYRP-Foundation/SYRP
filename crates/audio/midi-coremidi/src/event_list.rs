// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! The memory layout of CoreMIDI's `MIDIEventList`, as Apple documents it.
//!
//! A list is a sequence of 32-bit words: the protocol, the number of packets, then the packets
//! back to back. A packet is a 64-bit host time (two words, 4-byte aligned), a word count, and
//! that many words of Universal MIDI Packets.

use std::ptr::NonNull;

use syrp_midi::UmpPacket;

/// Words before the first packet.
const LIST_HEADER: usize = 2;
/// Words before a packet's data.
const PACKET_HEADER: usize = 3;
/// The most data words put in one packet: the size of CoreMIDI's own packet struct.
const PACKET_WORDS: usize = 64;
/// The size of an outgoing list (4 KiB; CoreMIDI accepts up to 64 KiB).
const LIST_WORDS: usize = 1024;

/// A reusable outgoing event list. Only [`new`](Self::new) allocates.
pub(crate) struct EventList {
    words: Box<[u32; LIST_WORDS]>,
    /// Words in use.
    len: usize,
    /// Where the last packet starts; 0 when there is none.
    last: usize,
}

impl EventList {
    /// An empty list for a `MIDIProtocolID`.
    pub(crate) fn new(protocol: i32) -> Self {
        let mut words = Box::new([0; LIST_WORDS]);
        words[0] = protocol.cast_unsigned();
        EventList {
            words,
            len: LIST_HEADER,
            last: 0,
        }
    }

    pub(crate) fn clear(&mut self) {
        self.words[1] = 0;
        self.len = LIST_HEADER;
        self.last = 0;
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.last == 0
    }

    /// Appends `ump`, to the last packet if it has the same time and room. Returns false, with
    /// the list unchanged, when the list is full.
    pub(crate) fn push(&mut self, ump: &UmpPacket, time: u64) -> bool {
        let data = ump.words();
        let [a, b, c, d, e, f, g, h] = time.to_ne_bytes();
        let time = [
            u32::from_ne_bytes([a, b, c, d]),
            u32::from_ne_bytes([e, f, g, h]),
        ];
        let joins = !self.is_empty()
            && self.words[self.last..self.last + 2] == time
            && self.words[self.last + 2] as usize + data.len() <= PACKET_WORDS;
        let header = if joins { 0 } else { PACKET_HEADER };
        if self.len + header + data.len() > LIST_WORDS {
            return false;
        }
        if !joins {
            self.last = self.len;
            self.words[self.len..self.len + 2].copy_from_slice(&time);
            self.words[self.len + 2] = 0;
            self.len += PACKET_HEADER;
            self.words[1] += 1;
        }
        self.words[self.len..self.len + data.len()].copy_from_slice(data);
        self.words[self.last + 2] += data.len() as u32;
        self.len += data.len();
        true
    }

    /// The start of the list, valid for reads of the whole buffer while `self` is borrowed.
    pub(crate) fn as_ptr(&self) -> NonNull<u32> {
        NonNull::from(&*self.words).cast()
    }
}

/// Calls `packet` with the host time and data words of each packet in an event list.
///
/// # Safety
/// `list` must be non-null, 4-byte aligned, and point to a complete event list in the layout
/// above that stays valid and unchanged until this returns.
pub(crate) unsafe fn read_event_list(list: *const u32, mut packet: impl FnMut(u64, &[u32])) {
    // SAFETY: the caller guarantees a complete list, so its two header words are readable.
    let count = unsafe { *list.add(1) };
    // SAFETY: the first packet follows the header, or this is one past the end and unread.
    let mut at = unsafe { list.add(LIST_HEADER) };
    for _ in 0..count {
        // SAFETY: the list holds `count` packets back to back and fewer than `count` have been
        // passed, so `at` is at a packet header. The time may be only 4-byte aligned.
        let (time, len) = unsafe { (at.cast::<u64>().read_unaligned(), *at.add(2) as usize) };
        // SAFETY: the header's count says `len` initialised words follow it, all in the list
        // the caller keeps valid and unchanged.
        let words = unsafe { std::slice::from_raw_parts(at.add(PACKET_HEADER), len) };
        packet(time, words);
        // SAFETY: the next packet, or the end of the list, follows this packet's data.
        at = unsafe { at.add(PACKET_HEADER + len) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use syrp_midi::SysExStatus;

    fn read(list: &EventList) -> Vec<(u64, Vec<u32>)> {
        let mut packets = Vec::new();
        // SAFETY: `EventList` holds a complete list, borrowed for the whole call.
        unsafe { read_event_list(list.as_ptr().as_ptr(), |t, w| packets.push((t, w.to_vec()))) };
        packets
    }

    #[test]
    fn b1_event_list_layout_matches_the_documented_struct() {
        let mut list = EventList::new(1);
        let time = 0x0102_0304_0506_0708_u64;
        assert!(list.push(&UmpPacket::noop(), time));
        assert_eq!(list.words[..2], [1, 1]);
        let bytes: Vec<u8> = list.words[2..4]
            .iter()
            .flat_map(|w| w.to_ne_bytes())
            .collect();
        assert_eq!(bytes, time.to_ne_bytes());
        assert_eq!(list.words[4..6], [1, 0]);
    }

    #[test]
    fn b1_packets_split_by_time_and_size_and_read_back() {
        let sysex = UmpPacket::sysex7(0, SysExStatus::Continue, &[1, 2, 3, 4, 5, 6]).unwrap();
        let mut list = EventList::new(1);
        assert!(read(&list).is_empty());
        for _ in 0..33 {
            assert!(list.push(&sysex, 7));
        }
        assert!(list.push(&UmpPacket::noop(), 8));
        let sizes: Vec<_> = read(&list).iter().map(|(t, w)| (*t, w.len())).collect();
        assert_eq!(sizes, [(7, 64), (7, 2), (8, 1)]);
        list.clear();
        assert!(list.is_empty() && read(&list).is_empty());
    }

    #[test]
    fn b1_a_full_list_refuses_and_stays_intact() {
        let sysex = UmpPacket::sysex7(0, SysExStatus::Continue, &[1]).unwrap();
        let mut list = EventList::new(1);
        let mut pushed = 0;
        while list.push(&sysex, 0) {
            pushed += 1;
        }
        let words: usize = read(&list).iter().map(|(_, w)| w.len()).sum();
        assert_eq!(words, 2 * pushed);
        assert!(list.len <= LIST_WORDS && pushed > 400);
    }
}
