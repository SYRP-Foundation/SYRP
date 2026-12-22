# syrp-mpe

## Purpose
Layer L3 MIDI Polyphonic Expression (master plan §5.2): the MPE classes of JUCE's
`juce_audio_basics`, without the synthesiser. Follows the public MPE specification (MIDI
Association) for zones and messages, and JUCE's public documentation for class behaviour.

| Path | What |
|---|---|
| `src/value.rs`, `src/note.rs`; `tests/value_note.rs` | `MpeValue`, `MpeNote`, `MpeKeyState` (B1) |
| `src/zone.rs`; `tests/zone.rs` | `MpeZone`, `MpeZoneLayout` and its listener (B2) |
| `src/instrument/`; `tests/instrument.rs`, `tests/instrument_expression.rs`, `tests/instrument_pedals.rs` | `MpeInstrument`, its listener, tracking modes, pedals and lookups (B3) |
| `src/messages.rs`; `tests/messages.rs` | `MpeMessages`, builders for zone messages (B4) |
| `src/channels.rs`; `tests/channels.rs` | `MpeChannelAssigner`, `MpeChannelRemapper` (B5) |
| `src/error.rs`, `errors/mpe.toml` | `MpeError`, `SYRP-MPE-0001` onwards |

## Ledger rows
juce_audio_basics/MPEValue, juce_audio_basics/MPENote, juce_audio_basics/MPEZone,
juce_audio_basics/MPEZoneLayout, juce_audio_basics/MPEInstrument,
juce_audio_basics/MPEMessages, juce_audio_basics/MPEChannelAssigner,
juce_audio_basics/MPEChannelRemapper

## Invariants
- Channels are 1 to 16 in every API, as in `syrp-midi`. Out-of-range integers and NaN are
  errors; finite floats outside a value's range are clamped.
- `MpeValue` is 14-bit with its centre at 8192. Minimum, centre and maximum are exact at
  every resolution, and 7-bit and float round trips lose nothing.
- `MpeNote` has no public fields and is `Copy`. `==` compares all fields; compare `note_id`
  to ask whether two values are the same sounding note.
- A channel belongs to at most one zone: the zone set last takes its channels and the other
  shrinks, down to inactive. An inactive zone always has the default ranges (48 and 2).
- RPN 6 on channel 1 or 16 sets a zone and resets its ranges; RPN 0 sets the master range (on
  the master) or the zone's per-note range (on any member). Data entry LSBs, NRPNs and
  out-of-range values are ignored.
- Listeners hear a layout only when a zone really changed. Clones have no listeners.
- `MpeInstrument` keeps at most one note per channel and key, oldest first, in a table that
  never grows; a note on that does not fit fails with `SYRP-MPE-0003`. Every edit goes through
  `change`, which recomputes the total pitch bend and reports only real differences.
- Channel values are remembered while a channel is idle and start the next note. They reset
  when the channel changes zone or role (`set_zone_layout` resets all of them).
- Pedals and controllers 120 and 123 count on a master channel only; in legacy mode on their
  own channel (Syrp's choice), where RPNs are ignored.
- `MpeMessages::set_zone_layout` always reproduces the layout exactly in an `MpeZoneLayout`
  (proptest); `MpeMessages` never changes local state.
- Channel choice: a free channel with the same last note, then round robin, then the closest
  different note. The remapper moves a source only off a channel another source holds.

## Thread affinity
Values and notes: any thread. `MpeZoneLayout` and `MpeInstrument` belong to one thread at a
time (`&mut self`). All of both except constructors, `add_listener` and `remove_listener` is
allocation-free, and the tests prove the event paths under `syrp_rt::no_alloc`. Listeners run
on the thread that made the change. The assigner and `remap_channel` are allocation-free too;
`MpeMessages` and `remap_midi_channel_if_needed` allocate.

## Stability
experimental

## How to test
```sh
cargo syrp test --crate syrp-mpe
cargo syrp wp check WP-2.1-06
```

## Known gaps
WP-2.1-06 is complete (B1 to B6). The MPE synthesiser is out of scope (compat, over
`VoicePool`). Pitch-bend ranges are whole semitones. No behaviour has been compared with JUCE
by a parity scenario yet.
