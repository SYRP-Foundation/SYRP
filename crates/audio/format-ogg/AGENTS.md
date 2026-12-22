# syrp-format-ogg

## Purpose
Ogg Vorbis files behind the `syrp-format-api` contract: `OggVorbisAudioFormat` (JUCE's
`OggVorbisAudioFormat`). Ogg pages are parsed here from RFC 3533; audio packets are decoded
by `lewton` 0.10. Writing through `vorbis_rs` and the Vorbis comment tags come in later
increments of WP-2.2-01. Opus, FLAC in Ogg and the format manager are out of scope.

| Module | What |
|---|---|
| `lib.rs` | `OggVorbisAudioFormat`: name, extensions, writable rates and depths, `can_read` |
| `page.rs` | Page headers, resynchronisation, checksums, packet assembly |
| `reader.rs` | `OggReader`: headers, length by bisection, granule-aligned decoding |
| `error.rs` | `OggError` (`SYRP-FORMAT-0100` to `0109`), converts to `FormatError` |

## Ledger rows
juce_audio_formats/OggVorbisAudioFormat (scenarios arrive with B6).

## Invariants
- Errors are `OggError` values carrying a code in `SYRP-FORMAT-0100..=0149` (or `0001` for I/O);
  converting to `FormatError` keeps the code at the start of the reason text. Never a panic:
  `lewton` calls are also guarded by `catch_unwind`.
- Positions are granule positions. `lewton` emits a long window's flat stretch before a short
  window early, so its output runs ahead of the granule position by up to
  `(long - short) / 4` frames at a page end; `OggReader::pending` accounts for it exactly.
- A page is checksum-checked before use; page sequence gaps are `0107`.
- Sizes are checked against the input length before allocating; growth uses `try_reserve`.

## Thread affinity
`OggVorbisAudioFormat` is `Send + Sync` and stateless. Readers are `Send`, used by one
background thread at a time, and not RT-safe (I/O and allocation).

## Stability
experimental

## How to test
```sh
cargo syrp test --crate syrp-format-ogg
```
Test streams come from `vorbis_rs` (dev-dependency) or RFC 3533's page layout.

## Dependencies
- `lewton` 0.10.2, MIT OR Apache-2.0 (decoding), default features off.
- `vorbis_rs` 0.5.6 (dev-dependency for test streams; the encoder in B4), BSD-3-Clause.

## Open questions (Syrp's choices, for the parity harness)
- `name()` is `"Ogg-Vorbis file"`; writable rates, bit depths (16, 24, 32) and the quality list
  are Syrp's: the public `OggVorbisAudioFormat` documentation lists no values.
- Samples are reported as 32-bit float (`b2_bits_and_kind_are_float32_syrp_choice`).
- A stream that is a single page long starts at granule 0.
- Chained streams: only the first logical stream is read (`b2_chained_streams_read_the_first_only_syrp_choice`).

## Known gaps
- Metadata (B3), writing (B4), property tests with SNR figures (B5) and parity scenarios (B6).
- A page whose granule position is -1 (a packet spanning the whole page) is not used as a
  seek start; the bisection skips it.
