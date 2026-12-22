# syrp-mpe

## Purpose
Layer L3 MIDI Polyphonic Expression (master plan §5.2): the MPE classes of JUCE's
`juce_audio_basics`, without the synthesiser. Follows the public MPE specification (MIDI
Association) for zones and messages, and JUCE's public documentation for class behaviour.

| Path | What |
|---|---|
| `src/value.rs`, `src/note.rs`; `tests/value_note.rs` | `MpeValue`, `MpeNote`, `MpeKeyState` (B1) |
| `src/error.rs`, `errors/mpe.toml` | `MpeError`, `SYRP-MPE-0001` onwards |

## Ledger rows
juce_audio_basics/MPEValue, juce_audio_basics/MPENote (done here); MPEZone, MPEZoneLayout,
MPEInstrument, MPEMessages, MPEChannelAssigner and MPEChannelRemapper follow in WP-2.1-06.

## Invariants
- Channels are 1 to 16 in every API, as in `syrp-midi`. Out-of-range integers and NaN are
  errors; finite floats outside a value's range are clamped.
- `MpeValue` is 14-bit with its centre at 8192. Minimum, centre and maximum are exact at
  every resolution, and 7-bit and float round trips lose nothing.
- `MpeNote` has no public fields and is `Copy`. `==` compares all fields; compare `note_id`
  to ask whether two values are the same sounding note.

## Thread affinity
Everything is any-thread and allocation-free.

## Stability
experimental

## How to test
```sh
cargo syrp test --crate syrp-mpe
cargo syrp wp check WP-2.1-06
```

## Known gaps
Zones, the instrument, messages, channel assignment and remapping are the next increments of
WP-2.1-06. The MPE synthesiser is out of scope (compat, over `VoicePool`). No behaviour has
been compared with JUCE by a parity scenario yet.
