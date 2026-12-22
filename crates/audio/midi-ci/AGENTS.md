# syrp-midi-ci

## Purpose
Layer L3 MIDI Capability Inquiry (master plan §4.2), in the role of JUCE's `juce_midi_ci`.
Wire formats follow the public specifications: MIDI-CI 1.2 (M2-101-UM, message format version
2) and the Common Rules for Property Exchange 1.2 (M2-103-UM). JUCE's public documentation
gives the roles of the types. The crate works on whole SysEx payloads and owns no port.

| Path | What |
|---|---|
| `src/encoding.rs`; `tests/encoding.rs` | Number fields, message text, `Encoding` (B2) |
| `src/message/address.rs` | `Muid`, `ChannelInGroup`, `ChannelAddress`, `Header` (B1) |
| `src/message/mod.rs`, `src/message/codec.rs`; `tests/message.rs` | `Message` and its field types; `parse` and `write` (B1) |
| `src/error.rs`, `errors/midici.toml` | `MidiCiError`, `SYRP-MIDICI-0001` onwards |

## Ledger rows
| JUCE | Syrp |
|---|---|
| `midi_ci::MUID` | `Muid` |
| `midi_ci::ChannelAddress` | `ChannelAddress`, with `ChannelInGroup` |
| `midi_ci::Encodings`, `midi_ci::EncodingUtils` | `Encoding` and the functions in `encoding` |
| `midi_ci::Message::Header` | `Header` |
| `midi_ci::Message::Parsed`, `midi_ci::Message::Generic` | `Parsed`, `Message::Generic` |
| `midi_ci::Parser` | `Message::parse` |
| `midi_ci::DeviceFeatures` | `DeviceFeatures` |

## Invariants
- A `Muid` is below 2^28. `generate` never returns a reserved value or the broadcast one.
- `parse(write(m)) == m` for every message of version 2 and later. `write` checks every field
  and leaves its output unchanged on an error.
- Messages of version 1 parse with defaults for the fields version 2 added. Bytes after the
  last known field are ignored. An unknown sub-id is `Message::Generic`, never an error.
- Everything an encoder returns is 7-bit. `Encoding::decode` refuses every input that `encode`
  cannot produce, and never returns more than the caller's limit.

## Thread affinity
Any thread. Nothing here is meant for the audio thread: parsing and encoding allocate.

## Stability
experimental

## How to test
```sh
cargo syrp test --crate syrp-midi-ci
cargo test -p syrp-midi-ci --no-default-features   # without zlib
cargo syrp wp check WP-2.3-01
```

## Open questions
Syrp's choices, where the specifications and JUCE's documentation say nothing:
- Text from an ACK or NAK is read leniently: unknown escapes stay as written.
- A message of format version 0 is refused as an unsupported version.

## Known gaps
In progress: the property exchange and process inquiry messages (generic for now), the device (B3 to B5), property exchange (B6, B7) and the
loopback tests (B8) come in later increments of WP-2.3-01. No behaviour has been compared with
JUCE by a parity scenario.
