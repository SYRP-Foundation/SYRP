# syrp-format-ogg

## Purpose
Ogg Vorbis files behind the `syrp-format-api` contract: `OggVorbisAudioFormat` (JUCE's
`OggVorbisAudioFormat`). Ogg pages are parsed here from RFC 3533; audio packets are decoded
by `lewton` 0.10 (next increment). Writing through `vorbis_rs` and the Vorbis comment tags come in
later increments of WP-2.2-01. Opus, FLAC in Ogg and the format manager are out of scope.

| Module | What |
|---|---|
| `lib.rs` | `OggVorbisAudioFormat`: name, extensions, writable rates and depths, `can_read` |
| `page.rs` | Page headers, resynchronisation, checksums, packet assembly |
| `error.rs` | `OggError` (`SYRP-FORMAT-0100` to `0109`), converts to `FormatError` |

## Ledger rows
juce_audio_formats/OggVorbisAudioFormat (scenarios arrive with B6).

## Invariants
- Errors are `OggError` values carrying a code in `SYRP-FORMAT-0100..=0149` (or `0001` for I/O);
  converting to `FormatError` keeps the code at the start of the reason text. Never a panic.
- A page is checksum-checked before use; page sequence gaps are `0107`.
- Sizes are checked against the input length before allocating (`try_reserve`).

## Thread affinity
`OggVorbisAudioFormat` is `Send + Sync` and stateless; readers and writers will be `Send`,
used by one background thread at a time, and not RT-safe.

## Stability
experimental

## How to test
```sh
cargo syrp test --crate syrp-format-ogg
```
Test streams come from `vorbis_rs` (dev-dependency) or RFC 3533's page layout.

## Dependencies
None yet beyond the workspace crates; `lewton` (decoding) and `vorbis_rs` (encoding) arrive with
the reader and writer increments.

## Open questions (Syrp's choices, for the parity harness)
- `name()` is `"Ogg-Vorbis file"`; writable rates and bit depths (16, 24, 32) are Syrp's: the
  public `OggVorbisAudioFormat` documentation lists no values.

## Known gaps
- The reader (B2), metadata (B3), writing (B4), property tests (B5) and parity scenarios (B6).
