// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! Splits property exchange messages into chunks and joins them (M2-103-UM §5.2, M2-101-UM §8.3).

use crate::{MidiCiError, PropertyChunk, RequestId};

/// The SysEx bytes of a chunk that are neither header nor body: `0xF0`, the 13 bytes that
/// every message starts with, the request id, four numbers of two bytes, and `0xF7`.
const OVERHEAD: usize = 24;
/// The largest number that a 14-bit field holds.
const MAX_FIELD: usize = 0x3FFF;

/// Splits a message so that no chunk makes a SysEx message of more than `max_sysex_size`
/// bytes. The whole header goes into the first chunk.
pub(crate) fn split(
    request_id: RequestId,
    header: &[u8],
    body: &[u8],
    max_sysex_size: usize,
) -> Result<Vec<PropertyChunk>, MidiCiError> {
    let room = max_sysex_size.saturating_sub(OVERHEAD);
    let after_header = room.checked_sub(header.len());
    let after_header = after_header.ok_or(MidiCiError::MessageTooLarge)?;
    let (first, rest) = body.split_at(body.len().min(after_header).min(MAX_FIELD));
    let rest = rest.chunks(room.clamp(1, MAX_FIELD));
    let total = u16::try_from(1 + rest.len()).unwrap_or(u16::MAX);
    if usize::from(total) > MAX_FIELD || header.len() > MAX_FIELD {
        return Err(MidiCiError::MessageTooLarge);
    }
    let bodies = std::iter::once(first).chain(rest);
    Ok((1..=total)
        .zip(bodies)
        .map(|(this_chunk, body)| PropertyChunk {
            request_id,
            header: if this_chunk == 1 {
                header.to_vec()
            } else {
                Vec::new()
            },
            total_chunks: total,
            this_chunk,
            body: body.to_vec(),
        })
        .collect())
}

/// Why chunks do not make a message.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Broken {
    /// One is missing or came twice.
    OutOfOrder,
    /// The sender says that the data is not usable.
    Unusable,
    /// The body is larger than the limit.
    TooLarge,
}

/// A message of which some chunks have arrived.
#[derive(Debug, Default)]
pub(crate) struct Assembly {
    pub header: Vec<u8>,
    pub body: Vec<u8>,
    /// How many chunks have arrived.
    pub received: u16,
}

impl Assembly {
    /// Adds the next chunk. Returns whether the message is complete.
    pub(crate) fn add(&mut self, chunk: &PropertyChunk, max_body: usize) -> Result<bool, Broken> {
        if chunk.this_chunk == 0 {
            return Err(Broken::Unusable);
        }
        if chunk.this_chunk != self.received + 1 {
            return Err(Broken::OutOfOrder);
        }
        if chunk.body.len() > max_body - self.body.len() {
            return Err(Broken::TooLarge);
        }
        if self.received == 0 {
            self.header.clone_from(&chunk.header);
        }
        self.body.extend_from_slice(&chunk.body);
        self.received = chunk.this_chunk;
        // A total of 0 means that the sender does not know it yet.
        Ok(chunk.total_chunks != 0 && chunk.this_chunk >= chunk.total_chunks)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ChannelInGroup, Header, Message, Muid};

    fn joined(chunks: &[PropertyChunk], max_body: usize) -> Result<Assembly, Broken> {
        let mut assembly = Assembly::default();
        for (index, chunk) in chunks.iter().enumerate() {
            let done = assembly.add(chunk, max_body)?;
            assert_eq!(done, index + 1 == chunks.len());
        }
        Ok(assembly)
    }

    #[test]
    fn b6_split_messages_fill_the_limit_and_join_again() {
        let header = br#"{"status":200}"#;
        for (len, limit) in [
            (0, 128),
            (90, 128),
            (91, 128),
            (5000, 128),
            (50_000, 40_000),
        ] {
            let body: Vec<u8> = (0..len).map(|n| (n % 128) as u8).collect();
            let chunks = split(RequestId::default(), header, &body, limit).unwrap();
            for (index, chunk) in chunks.iter().enumerate() {
                let mut bytes = Vec::new();
                let to = Header::new(
                    ChannelInGroup::WHOLE_BLOCK,
                    Muid::BROADCAST,
                    Muid::BROADCAST,
                );
                let message = Message::PropertyGetReply(chunk.clone());
                message.write(&to, &mut bytes).unwrap();
                assert!(bytes.len() + 2 <= limit);
                // Every chunk but the last is as large as it can be.
                let full = bytes.len() + 2 == limit || chunk.body.len() == MAX_FIELD;
                assert!(full || index + 1 == chunks.len());
            }
            let whole = joined(&chunks, len).unwrap();
            assert_eq!((&whole.header[..], whole.body), (&header[..], body));
        }
        // 104 bytes of header fit into 128, 105 do not.
        assert_eq!(
            split(RequestId::default(), &[0; 104], &[1], 128)
                .unwrap()
                .len(),
            2
        );
        let result = split(RequestId::default(), &[0; 105], &[], 128);
        assert_eq!(result, Err(MidiCiError::MessageTooLarge));
    }

    /// The rows of M2-101-UM table 29, with fewer chunks.
    #[test]
    fn b6_chunk_counts_follow_the_specification_table() {
        let join = |numbers: &[(u16, u16)]| {
            let mut assembly = Assembly::default();
            let mut results = Vec::new();
            for &(total_chunks, this_chunk) in numbers {
                let chunk = PropertyChunk {
                    total_chunks,
                    this_chunk,
                    ..PropertyChunk::single(RequestId::default(), b"")
                };
                results.push(assembly.add(&chunk, 9));
            }
            results
        };
        assert_eq!(
            join(&[(3, 1), (3, 2), (3, 3)]),
            [Ok(false), Ok(false), Ok(true)]
        );
        assert_eq!(join(&[(3, 1), (2, 2)]), [Ok(false), Ok(true)]);
        assert_eq!(join(&[(3, 1), (3, 0)]), [Ok(false), Err(Broken::Unusable)]);
        assert_eq!(
            join(&[(0, 1), (0, 2), (3, 3)]),
            [Ok(false), Ok(false), Ok(true)]
        );
        assert_eq!(join(&[(0, 1), (2, 0)]), [Ok(false), Err(Broken::Unusable)]);
        assert_eq!(
            join(&[(3, 1), (3, 3)]),
            [Ok(false), Err(Broken::OutOfOrder)]
        );
        assert_eq!(
            join(&[(3, 1), (3, 1)]),
            [Ok(false), Err(Broken::OutOfOrder)]
        );
    }

    #[test]
    fn b6_joined_bodies_are_limited() {
        let chunks = split(RequestId::default(), b"{}", &[0; 300], 128).unwrap();
        assert_eq!(joined(&chunks, 299).err(), Some(Broken::TooLarge));
    }
}
