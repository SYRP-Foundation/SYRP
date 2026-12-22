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
| `src/device/`; `tests/device.rs`, `tests/common/` | `Device`, `DeviceOptions`, `DeviceListener`, `Output`: discovery (B3) and NAK answers (B4) |
| `src/profile.rs` | The states of profiles at an address (start of B5) |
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
| `midi_ci::RequestID` | `RequestId` |
| `midi_ci::Device` | `Device`; time comes in through `tick(now)` |
| `midi_ci::DeviceOptions`, `midi_ci::DeviceListener` | `DeviceOptions`, `DeviceListener` |
| `midi_ci::Profile`, `midi_ci::ProfileAtAddress`, `midi_ci::SupportedAndActive` | `Profile`, `ProfileAtAddress`, `SupportedAndActive` |
| `midi_ci::ChannelProfileStates` | `ChannelProfileStates` |
| `midi_ci::DeviceMessageHandler` | `Output` for sending, `Device::process_message` for receiving |

## Invariants
- A `Muid` is below 2^28. `generate` never returns a reserved value or the broadcast one.
- `parse(write(m)) == m` for every message of version 2 and later. `write` checks every field
  and leaves its output unchanged on an error.
- Messages of version 1 parse with defaults for the fields version 2 added. Bytes after the
  last known field are ignored. An unknown sub-id is `Message::Generic`, never an error.
- Everything an encoder returns is 7-bit. `Encoding::decode` refuses every input that `encode`
  cannot produce, and never returns more than the caller's limit.
- A device never answers a NAK, an ACK, a MUID invalidation, or a message for another device.
- No message is larger than what its receiver accepts or than `max_send_size`, counting the
  `0xF0` and `0xF7`.
- A device knows at most 1024 others.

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
- After four MUID collisions with less than 3 s between them, a device still takes a new MUID
  but sends no new discovery, so a connection that returns its own messages cannot loop.
- A discovery forgets every known device and reports each as removed.
- A reply counts even if it comes more than 3 s after the discovery: the specification asks to
  wait at least that long.
- A device whose discovery arrives is known from then on, before it answers one itself.
- A second identity under one MUID, or more replies than discoveries sent in the last 3 s, is a
  collision of two other devices: their MUID is invalidated.
- A receiver that gives a maximum size below 128 is treated as if it gave 128. An unknown one is
  sent at most 512 bytes.
- A reply that is too large for its receiver, and an endpoint inquiry that the device cannot
  answer, become a NAK with status 0x00.

## Known gaps
A device that sees discoveries from 1024 invented MUIDs has no room for real devices until its
next `send_discovery`.

Process inquiry is only messages: a device refuses it with a NAK.

In progress: profiles (B5), property exchange (B6, B7) and the loopback tests (B8) come in later
increments of WP-2.3-01. No behaviour has been compared with JUCE by a parity scenario.
